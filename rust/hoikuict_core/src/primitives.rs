//! 共通プリミティブ（日付・時刻・年度・端数処理・正規化・ハッシュ）。
//!
//! Python 側の既存実装と等価な純粋関数群。単体テストを同梱し、
//! `tests/rust_equivalence/test_primitives_equivalence.py` で Python 実装と突き合わせる。

// ============================================================================
// R1-06: うるう年 / 月の日数
// ============================================================================

/// うるう年判定（グレゴリオ暦）。
pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// 月の日数（1〜12）。範囲外は Err。
pub fn days_in_month(year: i32, month: u32) -> Result<u32, String> {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Ok(31),
        4 | 6 | 9 | 11 => Ok(30),
        2 => {
            if is_leap_year(year) {
                Ok(29)
            } else {
                Ok(28)
            }
        }
        _ => Err(format!("月は1〜12で指定してください (month={month})")),
    }
}

// ============================================================================
// R1-07: SimpleDate
// ============================================================================

/// 軽量日付構造体（タイムゾーンなし）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub struct SimpleDate {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl SimpleDate {
    /// `"YYYY-MM-DD"` パーサ。桁数（年4桁・月日2桁）と実在日を厳密に検証する。
    pub fn parse_ymd(raw: &str) -> Result<SimpleDate, String> {
        let parts: Vec<&str> = raw.split('-').collect();
        if parts.len() != 3 {
            return Err(format!("日付は YYYY-MM-DD 形式で指定してください: {raw:?}"));
        }
        if parts[0].len() != 4 || parts[1].len() != 2 || parts[2].len() != 2 {
            return Err(format!("日付は YYYY-MM-DD 形式で指定してください: {raw:?}"));
        }
        let year: i32 = parts[0]
            .parse()
            .map_err(|_| format!("年が不正です: {raw:?}"))?;
        let month: u32 = parts[1]
            .parse()
            .map_err(|_| format!("月が不正です: {raw:?}"))?;
        let day: u32 = parts[2]
            .parse()
            .map_err(|_| format!("日が不正です: {raw:?}"))?;
        if !(1..=12).contains(&month) {
            return Err(format!("月は1〜12で指定してください: {raw:?}"));
        }
        let last = days_in_month(year, month)?;
        if !(1..=last).contains(&day) {
            return Err(format!("日が不正です: {raw:?}"));
        }
        Ok(SimpleDate { year, month, day })
    }

    /// `"YYYY-MM-DD"` へフォーマット。
    pub fn to_ymd_string(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// 通算日数（0001-01-01 = 1）へ変換。
    pub fn to_ordinal_days(&self) -> i64 {
        // 1年からの通算日数。Proleptic Gregorian。
        let y = self.year as i64;
        let days_before_year = 365 * (y - 1) + (y - 1) / 4 - (y - 1) / 100 + (y - 1) / 400;
        let mut days = days_before_year;
        for m in 1..self.month {
            days += days_in_month(self.year, m).unwrap_or(0) as i64;
        }
        days + self.day as i64
    }

    /// 通算日数（0001-01-01 = 1）から復元。
    pub fn from_ordinal_days(ordinal: i64) -> Result<SimpleDate, String> {
        if ordinal < 1 {
            return Err(format!("通算日数は1以上: {ordinal}"));
        }
        // 400年周期で粗く見積もる
        let mut year = ((ordinal - 1) / 366 + 1) as i32;
        // 線形探索で詰める（十分速い）
        loop {
            let jan1 = SimpleDate { year, month: 1, day: 1 }.to_ordinal_days();
            let next_jan1 = SimpleDate { year: year + 1, month: 1, day: 1 }.to_ordinal_days();
            if ordinal < next_jan1 {
                if ordinal < jan1 {
                    year -= 1;
                    continue;
                }
                break;
            }
            year += 1;
        }
        // remaining は 0 起算の年内経過日数
        let mut remaining = ordinal - SimpleDate { year, month: 1, day: 1 }.to_ordinal_days();
        let mut month: u32 = 1;
        loop {
            let dim = days_in_month(year, month)? as i64;
            if remaining < dim {
                break;
            }
            remaining -= dim;
            month += 1;
        }
        Ok(SimpleDate {
            year,
            month,
            day: remaining as u32 + 1,
        })
    }

    /// R1-08: 曜日インデックス（月曜=0 … 日曜=6）。Python `date.weekday()` 等価。
    pub fn weekday_mon0(&self) -> u32 {
        // 0001-01-01 は月曜（Python datetime.date(1,1,1).weekday() == 0）
        let ordinal = self.to_ordinal_days();
        (((ordinal - 1) % 7 + 7) % 7) as u32
    }

    /// 検証付きコンストラクタ。
    pub fn new(year: i32, month: u32, day: u32) -> Result<SimpleDate, String> {
        if !(1..=12).contains(&month) {
            return Err(format!("月は1〜12で指定してください (month={month})"));
        }
        let last = days_in_month(year, month)?;
        if !(1..=last).contains(&day) {
            return Err(format!("日が不正です (day={day}, month={month})"));
        }
        Ok(SimpleDate { year, month, day })
    }

    /// 指定日数を加算した新しい日付を返す（負値可）。
    pub fn add_days(&self, days: i32) -> SimpleDate {
        let ordinal = self.to_ordinal_days() as i64 + days as i64;
        SimpleDate::from_ordinal_days(ordinal).unwrap_or_else(|_| *self)
    }

    /// 指定日数を減算した新しい日付を返す。
    pub fn sub_days(&self, days: i32) -> SimpleDate {
        self.add_days(-days)
    }

    /// 指定年月の（1日の曜日, 月末日）を返す。
    pub fn month_range_info(year: i32, month: u32) -> Option<(u32, u32)> {
        let first = SimpleDate { year, month, day: 1 };
        let last_day = days_in_month(year, month).ok()?;
        Some((first.weekday_mon0(), last_day))
    }
}

// ============================================================================
// R1-08: 対象月パーサ
// ============================================================================

/// `"YYYY-MM"` をパースし（月初日, 月末日）を返す。
pub fn parse_year_month(raw: &str) -> Result<(SimpleDate, SimpleDate), String> {
    let parts: Vec<&str> = raw.split('-').collect();
    if parts.len() != 2 {
        return Err(format!("対象月は YYYY-MM 形式で指定してください: {raw:?}"));
    }
    let year: i32 = parts[0]
        .parse()
        .map_err(|_| format!("年が不正です: {raw:?}"))?;
    let month: u32 = parts[1]
        .parse()
        .map_err(|_| format!("月が不正です: {raw:?}"))?;
    if !(1..=12).contains(&month) {
        return Err(format!("月は1〜12で指定してください: {raw:?}"));
    }
    let last_day = days_in_month(year, month)?;
    Ok((
        SimpleDate { year, month, day: 1 },
        SimpleDate {
            year,
            month,
            day: last_day,
        },
    ))
}

// ============================================================================
// R1-09: 時刻文字列の分換算
// ============================================================================

/// `"HH:MM"` / `"HH:MM:SS"` を 0:00 起算の分数へ変換。
pub fn parse_hhmm_to_minutes(raw: &str) -> Result<i32, String> {
    let parts: Vec<&str> = raw.split(':').collect();
    if parts.len() != 2 && parts.len() != 3 {
        return Err(format!("時刻は HH:MM 形式で指定してください: {raw:?}"));
    }
    let hour: i32 = parts[0]
        .trim()
        .parse()
        .map_err(|_| format!("時が不正です: {raw:?}"))?;
    let minute: i32 = parts[1]
        .trim()
        .parse()
        .map_err(|_| format!("分が不正です: {raw:?}"))?;
    if !(0..=48).contains(&hour) {
        return Err(format!("時が不正です: {raw:?}"));
    }
    if !(0..=59).contains(&minute) {
        return Err(format!("分が不正です: {raw:?}"));
    }
    if parts.len() == 3 {
        let second: i32 = parts[2]
            .trim()
            .parse()
            .map_err(|_| format!("秒が不正です: {raw:?}"))?;
        if !(0..=59).contains(&second) {
            return Err(format!("秒が不正です: {raw:?}"));
        }
        // 秒は切り捨て（分単位集計と同一契約）
    }
    Ok(hour * 60 + minute)
}

/// 分数を `"HH:MM"` へフォーマット。負数はゼロ扱い（集計上の契約）。
pub fn format_minutes_to_hhmm(minutes: i32) -> String {
    let m = if minutes < 0 { 0 } else { minutes };
    format!("{:02}:{:02}", m / 60, m % 60)
}

// ============================================================================
// R1-10: 期間重複判定
// ============================================================================

/// 期間 [start_a, end_a] と [start_b, end_b] の重複判定。
/// `None` の終了日は無期限（+∞）扱い。開始日・終了日が一致する場合も重複とみなす。
pub fn periods_overlap(
    start_a: SimpleDate,
    end_a: Option<SimpleDate>,
    start_b: SimpleDate,
    end_b: Option<SimpleDate>,
) -> bool {
    let a_end = end_a.unwrap_or(SimpleDate {
        year: 9999,
        month: 12,
        day: 31,
    });
    let b_end = end_b.unwrap_or(SimpleDate {
        year: 9999,
        month: 12,
        day: 31,
    });
    // 開始 <= 相手終了 かつ 相手開始 <= 終了
    start_a <= b_end && start_b <= a_end
}

// ============================================================================
// R1-11: 保育年度・年度年齢
// ============================================================================

/// 日本の保育年度（4月1日始まり）。4〜12月はその年、1〜3月は前年。
pub fn fiscal_year_for_date(date: SimpleDate) -> i32 {
    if date.month >= 4 {
        date.year
    } else {
        date.year - 1
    }
}

/// 4月1日基準の年度年齢（Python `ninka_transfer_service._fiscal_age` 等価）。
/// 計算結果は 0〜5 にクランプする。
pub fn fiscal_age_on(birth_date: SimpleDate, fiscal_year: i32) -> Result<i32, String> {
    let fiscal_start = SimpleDate {
        year: fiscal_year,
        month: 4,
        day: 1,
    };
    if birth_date > fiscal_start {
        return Err(format!(
            "生年月日が年度開始日より後です: birth={} fiscal_start={}",
            birth_date.to_ymd_string(),
            fiscal_start.to_ymd_string()
        ));
    }
    let age = fiscal_start.year
        - birth_date.year
        - i32::from((fiscal_start.month, fiscal_start.day) < (birth_date.month, birth_date.day));
    Ok(age.clamp(0, 5))
}

// ============================================================================
// R1-12: 整数分数の端数処理
// ============================================================================

/// `numerator / denominator` に対しモード別の端数処理を行い i64 で返す。
/// - `"round"`: 四捨五入（ROUND_HALF_UP・負数は絶対値基準）
/// - `"floor"`: 切り捨て（-∞ 方向、ROUND_FLOOR 等価）
/// - `"ceil"`: 切り上げ（+∞ 方向、ROUND_CEILING 等価）
pub fn apply_proration_rounding_ratio(
    numerator: i128,
    denominator: i128,
    mode: &str,
) -> Result<i64, String> {
    if denominator == 0 {
        return Err("分母が0です".to_string());
    }
    // i128 のまま欧州除法で計算し、最後に i64 へ収まるか検証
    // Rust の整数除算は 0 方向へ切り捨て（trunc）。q と r から各モードへ補正する。
    let q = numerator / denominator;
    let r = numerator % denominator;
    let value: i128 = match mode {
        "round" => {
            // ROUND_HALF_UP: 絶対値ベースで 0.5 以上は 0 から離れる方向へ
            let twice_r = (r * 2).abs();
            let denom = denominator.abs();
            let bump = twice_r >= denom;
            if (numerator < 0) == (denominator < 0) {
                q + i128::from(bump)
            } else {
                q - i128::from(bump)
            }
        }
        "floor" => {
            // -∞ 方向: 商と剰余の符号が逆（r != 0）のとき 1 引く
            let mut v = q;
            if r != 0 && (r < 0) != (denominator < 0) {
                v -= 1;
            }
            v
        }
        "ceil" => {
            // +∞ 方向: 商と剰余の符号が同じ（r != 0）のとき 1 足す
            let mut v = q;
            if r != 0 && (r < 0) == (denominator < 0) {
                v += 1;
            }
            v
        }
        other => {
            return Err(format!(
                "rounding は round/floor/ceil のいずれか: {other:?}"
            ))
        }
    };
    i64::try_from(value).map_err(|_| format!("計算結果が i64 の範囲外です: {value}"))
}

// ============================================================================
// R1-13: 全角空白・氏名正規化
// ============================================================================

/// 全角スペース（U+3000）・タブ等の空白類を半角スペース1個へ置換しトリムする。
pub fn normalize_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch == ' ' || ch == '\u{3000}' || ch == '\t' {
            pending_space = !out.is_empty();
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(ch);
        }
    }
    out
}

/// 氏名比較用正規化: 全角/半角スペース・タブを完全除去しトリム。
/// Python `pims_service.normalize_name` 等価（`[\s\u3000]+` を削除）。
pub fn normalize_person_name(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_whitespace() && *c != '\u{3000}')
        .collect()
}

// ============================================================================
// R1-14: CSV セル無害化
// ============================================================================

/// CSV セルインジェクション防止（Python `common.csv_utils.sanitize_csv_cell`
/// の Rust 版）。文字列入力を想定し、数式トリガーで始まる非数値に `'` を前置、
/// 改行（CR/LF）を除去する。
pub fn sanitize_csv_label(raw: &str) -> String {
    // 改行を除去（CR / LF）
    let no_newlines: String = raw.chars().filter(|c| *c != '\n' && *c != '\r').collect();
    let trimmed = no_newlines.as_str();
    if trimmed.is_empty() {
        return String::new();
    }
    // 先頭の空白類に続く数式トリガー
    let first_nonspace = trimmed.chars().find(|c| !c.is_whitespace());
    let trigger = matches!(
        first_nonspace,
        Some('=') | Some('+') | Some('-') | Some('@') | Some('\t') | Some('\r')
    );
    if !trigger {
        return trimmed.to_string();
    }
    // 数値リテラル（例: "-100", "+5.2"）は安全なのでそのまま通す
    let cleaned = trimmed.replace(',', "").trim().to_string();
    let is_numeric = cleaned
        .parse::<f64>()
        .map(|_| true)
        .unwrap_or(false);
    if is_numeric {
        return trimmed.to_string();
    }
    format!("'{trimmed}")
}

// ============================================================================
// R1-15: SHA-256 決定論的リビジョンハッシュ
// ============================================================================

/// canonical JSON 文字列の SHA-256 ハッシュを16進数64文字で返す。
pub fn sha256_hex_str(canonical_json: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(canonical_json.as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    // --- R1-06 ---
    #[test]
    fn test_is_leap_year() {
        assert!(is_leap_year(2024));
        assert!(is_leap_year(2000));
        assert!(!is_leap_year(1900));
        assert!(!is_leap_year(2023));
        assert!(is_leap_year(2400));
    }

    #[test]
    fn test_days_in_month() {
        assert_eq!(days_in_month(2024, 2), Ok(29));
        assert_eq!(days_in_month(2023, 2), Ok(28));
        assert_eq!(days_in_month(2024, 1), Ok(31));
        assert_eq!(days_in_month(2024, 4), Ok(30));
        assert_eq!(days_in_month(2024, 12), Ok(31));
        assert!(days_in_month(2024, 0).is_err());
        assert!(days_in_month(2024, 13).is_err());
    }

    // --- R1-07 ---
    #[test]
    fn test_parse_ymd_ok() {
        let d = SimpleDate::parse_ymd("2026-02-28").unwrap();
        assert_eq!(d, SimpleDate { year: 2026, month: 2, day: 28 });
        assert_eq!(d.to_ymd_string(), "2026-02-28");
    }

    #[test]
    fn test_parse_ymd_rejects_nonexistent() {
        assert!(SimpleDate::parse_ymd("2026-02-29").is_err());
        assert!(SimpleDate::parse_ymd("2026-13-01").is_err());
        assert!(SimpleDate::parse_ymd("2026-00-10").is_err());
        assert!(SimpleDate::parse_ymd("2026-04-31").is_err());
        assert!(SimpleDate::parse_ymd("2026/04/01").is_err());
        assert!(SimpleDate::parse_ymd("2026-4-1").is_err());
    }

    #[test]
    fn test_ordinal_roundtrip() {
        for &(y, m, d) in &[
            (1, 1, 1),
            (2000, 2, 29),
            (2026, 4, 1),
            (2026, 12, 31),
            (1999, 6, 15),
        ] {
            let date = SimpleDate { year: y, month: m, day: d };
            let ord = date.to_ordinal_days();
            assert_eq!(SimpleDate::from_ordinal_days(ord).unwrap(), date);
        }
        // Python datetime.date(1,1,1).toordinal() == 1
        assert_eq!(SimpleDate { year: 1, month: 1, day: 1 }.to_ordinal_days(), 1);
        // Python datetime.date(2026,1,1).toordinal() == 739,617
        assert_eq!(SimpleDate { year: 2026, month: 1, day: 1 }.to_ordinal_days(), 739_617);
    }

    #[test]
    fn test_from_ordinal_days_rejects_zero() {
        assert!(SimpleDate::from_ordinal_days(0).is_err());
    }

    // --- R1-08 ---
    #[test]
    fn test_parse_year_month() {
        let (first, last) = parse_year_month("2026-02").unwrap();
        assert_eq!(first, SimpleDate { year: 2026, month: 2, day: 1 });
        assert_eq!(last, SimpleDate { year: 2026, month: 2, day: 28 });

        let (_first, last) = parse_year_month("2024-02").unwrap();
        assert_eq!(last.day, 29);

        let (first, last) = parse_year_month("2026-12").unwrap();
        assert_eq!(first.day, 1);
        assert_eq!(last.day, 31);
    }

    #[test]
    fn test_parse_year_month_errors() {
        assert!(parse_year_month("2026/02").is_err());
        assert!(parse_year_month("2026").is_err());
        assert!(parse_year_month("2026-13").is_err());
        assert!(parse_year_month("2026-00").is_err());
    }

    #[test]
    fn test_weekday_mon0() {
        // 2026-04-01 は水曜（weekday=2）
        let d = SimpleDate::parse_ymd("2026-04-01").unwrap();
        assert_eq!(d.weekday_mon0(), 2);
        // 2026-04-06 は月曜
        let d = SimpleDate::parse_ymd("2026-04-06").unwrap();
        assert_eq!(d.weekday_mon0(), 0);
        // 2026-04-05 は日曜
        let d = SimpleDate::parse_ymd("2026-04-05").unwrap();
        assert_eq!(d.weekday_mon0(), 6);
        // 0001-01-01 は月曜
        assert_eq!(SimpleDate { year: 1, month: 1, day: 1 }.weekday_mon0(), 0);
    }

    // --- R1-09 ---
    #[test]
    fn test_parse_hhmm() {
        assert_eq!(parse_hhmm_to_minutes("08:30"), Ok(510));
        assert_eq!(parse_hhmm_to_minutes("00:00"), Ok(0));
        assert_eq!(parse_hhmm_to_minutes("18:45"), Ok(1125));
        assert_eq!(parse_hhmm_to_minutes("08:30:15"), Ok(510));
    }

    #[test]
    fn test_parse_hhmm_errors() {
        assert!(parse_hhmm_to_minutes("08:60").is_err());
        assert!(parse_hhmm_to_minutes("ab:cd").is_err());
        assert!(parse_hhmm_to_minutes("").is_err());
        assert!(parse_hhmm_to_minutes("08").is_err());
        assert!(parse_hhmm_to_minutes("08:30:60").is_err());
    }

    #[test]
    fn test_format_minutes() {
        assert_eq!(format_minutes_to_hhmm(510), "08:30");
        assert_eq!(format_minutes_to_hhmm(0), "00:00");
        assert_eq!(format_minutes_to_hhmm(-5), "00:00");
        assert_eq!(format_minutes_to_hhmm(1125), "18:45");
    }

    // --- R1-10 ---
    fn d(y: i32, m: u32, day: u32) -> SimpleDate {
        SimpleDate { year: y, month: m, day }
    }

    #[test]
    fn test_periods_overlap() {
        // 完全重複
        assert!(periods_overlap(d(2026, 1, 1), Some(d(2026, 12, 31)), d(2026, 6, 1), Some(d(2026, 6, 30))));
        // 接触（片方の終了 = 他方の開始）も重複扱い
        assert!(periods_overlap(d(2026, 1, 1), Some(d(2026, 3, 31)), d(2026, 3, 31), Some(d(2026, 6, 30))));
        // 離れている
        assert!(!periods_overlap(d(2026, 1, 1), Some(d(2026, 3, 30)), d(2026, 3, 31), Some(d(2026, 6, 30))));
        // None は無期限
        assert!(periods_overlap(d(2026, 1, 1), None, d(2050, 1, 1), Some(d(2050, 12, 31))));
        assert!(periods_overlap(d(2026, 1, 1), Some(d(2026, 2, 1)), d(2020, 1, 1), None));
        // 両方 None
        assert!(periods_overlap(d(2000, 1, 1), None, d(2020, 1, 1), None));
    }

    // --- R1-11 ---
    #[test]
    fn test_fiscal_year_for_date() {
        assert_eq!(fiscal_year_for_date(SimpleDate::parse_ymd("2026-04-01").unwrap()), 2026);
        assert_eq!(fiscal_year_for_date(SimpleDate::parse_ymd("2026-12-31").unwrap()), 2026);
        assert_eq!(fiscal_year_for_date(SimpleDate::parse_ymd("2026-03-31").unwrap()), 2025);
        assert_eq!(fiscal_year_for_date(SimpleDate::parse_ymd("2026-01-01").unwrap()), 2025);
    }

    #[test]
    fn test_fiscal_age_on() {
        // 2020-04-01 生まれ → 2026 年度は 6 歳 → クランプで 5
        assert_eq!(fiscal_age_on(SimpleDate::parse_ymd("2020-04-01").unwrap(), 2026).unwrap(), 5);
        // 2021-04-02 生まれ → 2026/4/1 時点でまだ誕生日前 → 4
        assert_eq!(fiscal_age_on(SimpleDate::parse_ymd("2021-04-02").unwrap(), 2026).unwrap(), 4);
        // 2021-04-01 生まれ → 2026/4/1 で 5
        assert_eq!(fiscal_age_on(SimpleDate::parse_ymd("2021-04-01").unwrap(), 2026).unwrap(), 5);
        // 未来の生年月日はエラー
        assert!(fiscal_age_on(SimpleDate::parse_ymd("2027-01-01").unwrap(), 2026).is_err());
        // クランプ: 2019-03-31 生まれ → 2026 年度は 7 → 5
        assert_eq!(fiscal_age_on(SimpleDate::parse_ymd("2019-03-31").unwrap(), 2026).unwrap(), 5);
    }

    // --- R1-12 ---
    #[test]
    fn test_apply_proration_rounding_ratio_round() {
        assert_eq!(apply_proration_rounding_ratio(1, 2, "round").unwrap(), 1); // 0.5 → 1 (HALF_UP)
        assert_eq!(apply_proration_rounding_ratio(3, 2, "round").unwrap(), 2); // 1.5 → 2
        assert_eq!(apply_proration_rounding_ratio(7, 3, "round").unwrap(), 2); // 2.333 → 2
        assert_eq!(apply_proration_rounding_ratio(8, 3, "round").unwrap(), 3); // 2.666 → 3
        assert_eq!(apply_proration_rounding_ratio(-1, 2, "round").unwrap(), -1); // -0.5 → -1 (HALF_UP は 0 から離れる)
        assert_eq!(apply_proration_rounding_ratio(-3, 2, "round").unwrap(), -2); // -1.5 → -2
        assert_eq!(apply_proration_rounding_ratio(0, 3, "round").unwrap(), 0);
    }

    #[test]
    fn test_apply_proration_rounding_ratio_floor_ceil() {
        assert_eq!(apply_proration_rounding_ratio(7, 3, "floor").unwrap(), 2);
        assert_eq!(apply_proration_rounding_ratio(-7, 3, "floor").unwrap(), -3); // -2.333 → -3
        assert_eq!(apply_proration_rounding_ratio(7, 3, "ceil").unwrap(), 3);
        assert_eq!(apply_proration_rounding_ratio(-7, 3, "ceil").unwrap(), -2); // -2.333 → -2
        assert_eq!(apply_proration_rounding_ratio(6, 3, "floor").unwrap(), 2);
        assert_eq!(apply_proration_rounding_ratio(6, 3, "ceil").unwrap(), 2);
    }

    #[test]
    fn test_apply_proration_rounding_ratio_errors() {
        assert!(apply_proration_rounding_ratio(1, 0, "round").is_err());
        assert!(apply_proration_rounding_ratio(1, 3, "unknown").is_err());
    }

    // --- R1-13 ---
    #[test]
    fn test_normalize_whitespace() {
        assert_eq!(normalize_whitespace("田中　太郎"), "田中 太郎");
        assert_eq!(normalize_whitespace("田中 太郎"), "田中 太郎");
        assert_eq!(normalize_whitespace("  田中　太郎  "), "田中 太郎");
        assert_eq!(normalize_whitespace("田中\t太郎"), "田中 太郎");
        assert_eq!(normalize_whitespace("　　"), "");
    }

    #[test]
    fn test_normalize_person_name() {
        assert_eq!(normalize_person_name("田中　太郎"), "田中太郎");
        assert_eq!(normalize_person_name("田中 太郎 "), "田中太郎");
        assert_eq!(normalize_person_name("　"), "");
        assert_eq!(normalize_person_name(""), "");
    }

    // --- R1-14 ---
    #[test]
    fn test_sanitize_csv_label() {
        assert_eq!(sanitize_csv_label("normal"), "normal");
        assert_eq!(sanitize_csv_label("田中 太郎"), "田中 太郎");
        assert_eq!(sanitize_csv_label("=1+1"), "'=1+1");
        assert_eq!(sanitize_csv_label("+cmd|'calc'!A0"), "'+cmd|'calc'!A0");
        assert_eq!(sanitize_csv_label("@SUM(A1)"), "'@SUM(A1)");
        assert_eq!(sanitize_csv_label("-100"), "-100"); // 数値は通す
        assert_eq!(sanitize_csv_label("+42"), "+42");
        assert_eq!(sanitize_csv_label(" -3 "), " -3 ");
        assert_eq!(sanitize_csv_label("\t=SUM(A1)"), "'\t=SUM(A1)");
        assert_eq!(sanitize_csv_label("line1\nline2"), "line1line2"); // 改行除去
        assert_eq!(sanitize_csv_label(""), "");
    }

    // --- R1-15 ---
    #[test]
    fn test_sha256_hex_str() {
        // Python: hashlib.sha256(b"").hexdigest()
        assert_eq!(
            sha256_hex_str(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        // Python: hashlib.sha256(b"hello").hexdigest()
        assert_eq!(
            sha256_hex_str("hello"),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        // 長さ 64
        assert_eq!(sha256_hex_str("abc").len(), 64);
        // 英小文字 hex のみ
        let h = sha256_hex_str("テスト");
        assert!(h.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
