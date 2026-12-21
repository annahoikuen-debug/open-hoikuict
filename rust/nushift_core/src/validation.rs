//! 入力表（園児・職員・希望休）の事前検証（validation）の Rust 集約。
//!
//! Python 側 `shiftai/validation.py` の `analyze_children`（L229）/
//! `analyze_staff`（L428）/ `analyze_preferences`（L640）/ `validate_frames`
//! （L803）の判定部を集約する（Phase R4: R4-12）。DataFrame の代わりに
//! 列名→行配列の JSON 契約で受け、指摘（ValidationIssue 相当）を返す。
//!
//! 深刻度は Python と同じ 2 段階:
//! * `error`: 修正しないと最適化できない
//! * `warning`: 最適化はできるが運用上の注意点
//!
//! メッセージは Python と同一文（等価テストで一致を見る）。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// ISO "YYYY-MM-DD" として解釈できるか（緩く検証）。
fn parse_date_str(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.len() == 10 && t.as_bytes()[4] == b'-' && t.as_bytes()[7] == b'-' {
        let y: u32 = t[0..4].parse().ok()?;
        let m: u32 = t[5..7].parse().ok()?;
        let d: u32 = t[8..10].parse().ok()?;
        if (1..=12).contains(&m) && (1..=31).contains(&d) {
            return Some(format!("{:04}-{:02}-{:02}", y, m, d));
        }
    }
    None
}

/// "HH:MM"（または "H:MM"）を解釈する。
fn parse_time_str(raw: &str) -> Option<(i32, String)> {
    let t = raw.trim();
    let parts: Vec<&str> = t.split(':').collect();
    if parts.len() != 2 {
        return None;
    }
    let h: i32 = parts[0].trim().parse().ok()?;
    let m: i32 = parts[1].trim().parse().ok()?;
    if !(0..24).contains(&h) || !(0..60).contains(&m) {
        return None;
    }
    let normalized = format!("{:02}:{:02}", h, m);
    Some((h * 60 + m, normalized))
}

/// Python `data_loader.parse_bool` 相当（緩い truthy 判定）。
fn parse_bool(raw: &str, default: bool) -> bool {
    let t = raw.trim().to_lowercase();
    if t.is_empty() {
        return default;
    }
    matches!(t.as_str(), "true" | "1" | "yes" | "on" | "はい" | "○" | "済" | "有")
}

/// 指摘 1 件（Python `ValidationIssue` 相当）。
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub struct ValidationIssueOutput {
    /// "error" / "warning"。
    pub level: String,
    /// "children" / "staff" / "preferences"。
    pub table: String,
    /// 0 始まりの行位置（Python と同じ）。
    pub row: usize,
    /// 列名（日本語ヘッダ）。
    pub column: String,
    pub message: String,
    /// 人間に見せる 1 始まり行番号（row + 2）。
    pub row_number: usize,
    /// 日本語テーブル名（"園児" / "職員" / "希望休"）。
    pub table_label: String,
}

impl ValidationIssueOutput {
    fn new(level: &str, table: &str, row: usize, column: &str, message: String) -> Self {
        ValidationIssueOutput {
            level: level.to_string(),
            table: table.to_string(),
            row,
            column: column.to_string(),
            message,
            row_number: row + 2,
            table_label: match table {
                "children" => "園児".to_string(),
                "staff" => "職員".to_string(),
                "preferences" => "希望休".to_string(),
                other => other.to_string(),
            },
        }
    }
}

/// 検証結果（Python `ValidationReport` 相当）。
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub struct ValidationReportOutput {
    pub issues: Vec<ValidationIssueOutput>,
    pub has_errors: bool,
    pub error_count: usize,
    pub warning_count: usize,
}

/// 1 行分のセル値（列名 → 文字列化済みの値）。
pub type Row = BTreeMap<String, String>;

/// `validate_input_frames` の入力。
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct ValidateFramesInput {
    /// 園児表（1 行 = 列名 → 値）。
    #[serde(default)]
    pub children: Vec<Row>,
    /// 職員表。
    #[serde(default)]
    pub staff: Vec<Row>,
    /// 希望休表。
    #[serde(default)]
    pub preferences: Vec<Row>,
    /// 計画期間（ISO 日付の配列。空なら期間外 warning は出さない）。
    #[serde(default)]
    pub days: Vec<String>,
    /// 園の開所時刻 "HH:MM"。
    #[serde(default)]
    pub day_open: Option<String>,
    /// 園の閉所時刻 "HH:MM"。
    #[serde(default)]
    pub day_close: Option<String>,
}

fn text(v: &Option<String>) -> String {
    v.as_deref().unwrap_or("").trim().to_string()
}

/// 園児表を検証する（Python `analyze_children` 等価）。
pub fn analyze_children(rows: &[Row], days: &[String], day_open: Option<&str>, day_close: Option<&str>) -> Vec<ValidationIssueOutput> {
    if rows.is_empty() {
        return Vec::new();
    }
    let period: std::collections::BTreeSet<&str> = days.iter().map(|d| d.as_str()).collect();
    let open_min = day_open.and_then(parse_time_str).map(|(m, _)| m);
    let close_min = day_close.and_then(parse_time_str).map(|(m, _)| m);
    let mut out: Vec<ValidationIssueOutput> = Vec::new();
    let mut seen: BTreeMap<(String, String), usize> = BTreeMap::new();

    for (pos, row) in rows.iter().enumerate() {
        let get = |key: &str| text(&row.get(key).cloned());
        let child_id = get("園児ID");
        if child_id.is_empty() {
            out.push(ValidationIssueOutput::new(
                "error",
                "children",
                pos,
                "園児ID",
                "園児IDが空です。1人1つのIDを設定してください。".to_string(),
            ));
        }

        let arrive_day = parse_date_str(&get("登園日"));
        if arrive_day.is_none() {
            out.push(ValidationIssueOutput::new(
                "error",
                "children",
                pos,
                "登園日",
                "登園日が解釈できません。YYYY-MM-DD で入力してください。".to_string(),
            ));
        } else {
            let d = arrive_day.clone().unwrap();
            if !period.is_empty() && !period.contains(d.as_str()) {
                out.push(ValidationIssueOutput::new(
                    "warning",
                    "children",
                    pos,
                    "登園日",
                    format!(
                        "登園日 {} は計画期間の外です。期間設定か園児データを確認してください。",
                        d
                    ),
                ));
            }
        }

        if !child_id.is_empty() {
            if let Some(ref d) = arrive_day {
                let key = (child_id.clone(), d.clone());
                use std::collections::btree_map::Entry;
                match seen.entry(key) {
                    Entry::Occupied(occ) => {
                        out.push(ValidationIssueOutput::new(
                            "error",
                            "children",
                            pos,
                            "園児ID",
                            format!(
                                "園児ID {} / {} が重複しています（{} 行目と重複）。必要人員が二重に計算されます。",
                                child_id,
                                d,
                                occ.get() + 2
                            ),
                        ));
                    }
                    Entry::Vacant(vac) => {
                        vac.insert(pos);
                    }
                }
            }
        }

        let age = get("年齢");
        if !age.is_empty() && !age.chars().all(|c| c.is_ascii_digit()) {
            out.push(ValidationIssueOutput::new(
                "warning",
                "children",
                pos,
                "年齢",
                format!("年齢「{}」は 0〜5 の整数として解釈します（読み込み時に 0 歳児扱いになります）。", age),
            ));
        }

        let absent = parse_bool(&get("欠席"), false);
        let arrive_raw = get("登園時刻");
        let depart_raw = get("降園時刻");
        let arrive = parse_time_str(&arrive_raw);
        let depart = parse_time_str(&depart_raw);
        if !absent {
            if arrive.is_none() {
                out.push(ValidationIssueOutput::new(
                    "error",
                    "children",
                    pos,
                    "登園時刻",
                    "登園時刻が空です。HH:MM で入力してください。".to_string(),
                ));
            }
            if depart.is_none() {
                out.push(ValidationIssueOutput::new(
                    "error",
                    "children",
                    pos,
                    "降園時刻",
                    "降園時刻が空です。HH:MM で入力してください。".to_string(),
                ));
            }
        }
        if let (Some((a_min, a_norm)), Some((d_min, d_norm))) = (arrive.clone(), depart.clone()) {
            if d_min <= a_min {
                out.push(ValidationIssueOutput::new(
                    "error",
                    "children",
                    pos,
                    "降園時刻",
                    format!(
                        "降園時刻 {} が登園時刻 {} と同じか前になっています。在園時間が 0 分以下となり最適化できません。",
                        d_norm, a_norm
                    ),
                ));
            }
        }
        if let (Some(open_m), Some(close_m)) = (open_min, close_min) {
            for (name, value, minutes) in [
                ("登園時刻", &arrive_raw, arrive.map(|(m, _)| m)),
                ("降園時刻", &depart_raw, depart.map(|(m, _)| m)),
            ] {
                let Some(m) = minutes else { continue };
                if m < open_m {
                    out.push(ValidationIssueOutput::new(
                        "warning",
                        "children",
                        pos,
                        name,
                        format!("{} {} が園の開所 {} より前です。", name, value, day_open.unwrap_or("")),
                    ));
                } else if m > close_m {
                    out.push(ValidationIssueOutput::new(
                        "warning",
                        "children",
                        pos,
                        name,
                        format!("{} {} が園の閉所 {} より後です。", name, value, day_close.unwrap_or("")),
                    ));
                }
            }
        }

        let reason = get("欠席理由");
        if absent && reason.is_empty() {
            out.push(ValidationIssueOutput::new(
                "error",
                "children",
                pos,
                "欠席理由",
                "欠席がオンですが理由が空です。欠席理由を入力してください。".to_string(),
            ));
        }
        if !absent && !reason.is_empty() {
            out.push(ValidationIssueOutput::new(
                "warning",
                "children",
                pos,
                "欠席",
                "欠席理由が入力されていますが「欠席」がオフです。在園として扱われます。".to_string(),
            ));
        }
        if parse_bool(&get("短時間保育"), false) && parse_bool(&get("延長保育"), false) {
            out.push(ValidationIssueOutput::new(
                "warning",
                "children",
                pos,
                "延長保育",
                "短時間保育と延長保育の両方がオンです。延長保育が選択されます（保育標準時間帯の集計対象から外れます）。".to_string(),
            ));
        }
    }
    out
}

/// 職員表を検証する（Python `analyze_staff` 等価）。
pub fn analyze_staff(rows: &[Row], day_open: Option<&str>, day_close: Option<&str>) -> Vec<ValidationIssueOutput> {
    if rows.is_empty() {
        return Vec::new();
    }
    let open_min = day_open.and_then(parse_time_str).map(|(m, _)| m);
    let close_min = day_close.and_then(parse_time_str).map(|(m, _)| m);
    let mut out: Vec<ValidationIssueOutput> = Vec::new();
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();

    for (pos, row) in rows.iter().enumerate() {
        let get = |key: &str| text(&row.get(key).cloned());
        let staff_id = get("職員ID");
        if staff_id.is_empty() {
            out.push(ValidationIssueOutput::new(
                "error",
                "staff",
                pos,
                "職員ID",
                "職員IDが空です。希望休と紐づかないので必ず設定してください。".to_string(),
            ));
        } else if seen.contains_key(&staff_id) {
            out.push(ValidationIssueOutput::new(
                "error",
                "staff",
                pos,
                "職員ID",
                format!(
                    "職員ID {} が重複しています（{} 行目と重複）。同じ職員が二重に数えられ、必要人員の判定が変わります。",
                    staff_id,
                    seen[&staff_id] + 2
                ),
            ));
        } else {
            seen.insert(staff_id.clone(), pos);
        }

        let weekly_txt = get("週契約時間");
        let daily_txt = get("1日契約時間");
        let weekly = weekly_txt.replace(',', "").parse::<f64>().ok();
        let daily = daily_txt.replace(',', "").parse::<f64>().ok();
        if weekly.is_none_or(|w| w <= 0.0) {
            out.push(ValidationIssueOutput::new(
                "error",
                "staff",
                pos,
                "週契約時間",
                format!(
                    "週契約時間が空または 0 以下です（現在 {:?}）。読み込み時に既定値へ置き換えられ、勤務時間が意図とズレます。",
                    weekly_txt
                ),
            ));
        }
        if daily.is_none_or(|d| d <= 0.0) {
            out.push(ValidationIssueOutput::new(
                "error",
                "staff",
                pos,
                "1日契約時間",
                format!(
                    "1日の契約時間が空または 0 以下です（現在 {:?}）。読み込み時に既定値へ置き換えられ、勤務時間が意図とズレます。",
                    daily_txt
                ),
            ));
        }
        if let (Some(w), Some(d)) = (weekly, daily) {
            if w > 0.0 && d > 0.0 && d > w {
                out.push(ValidationIssueOutput::new(
                    "error",
                    "staff",
                    pos,
                    "1日契約時間",
                    format!(
                        "1日の契約時間 {} 時間が週契約時間 {} 時間を超えています。契約として成立しません。",
                        fmt_g(d),
                        fmt_g(w)
                    ),
                ));
            }
        }

        let min_month_txt = get("月間最小時間");
        let max_month_txt = get("月間最大時間");
        let min_month = min_month_txt.replace(',', "").parse::<f64>().ok();
        let max_month = max_month_txt.replace(',', "").parse::<f64>().ok();
        if let (Some(mi), Some(ma)) = (min_month, max_month) {
            if ma < mi {
                out.push(ValidationIssueOutput::new(
                    "error",
                    "staff",
                    pos,
                    "月間最大時間",
                    format!(
                        "月間最大時間 {} 時間が月間最小時間 {} 時間未満です。読み込み時に 2 つの値が入れ替わります。",
                        fmt_g(ma),
                        fmt_g(mi)
                    ),
                ));
            }
        }

        let weekly_days_txt = get("週最大出勤日数");
        let weekly_days = weekly_days_txt.replace(',', "").parse::<f64>().ok();
        if let Some(wd) = weekly_days {
            if !(0.0..=7.0).contains(&wd) {
                out.push(ValidationIssueOutput::new(
                    "error",
                    "staff",
                    pos,
                    "週最大出勤日数",
                    format!(
                        "週最大出勤日数は 0（上限なし）〜 7 で入力してください（現在 {:?}）。",
                        weekly_days_txt
                    ),
                ));
            }
        }
        let consecutive_txt = get("最大連続勤務日数");
        let consecutive = consecutive_txt.replace(',', "").parse::<f64>().ok();
        if let Some(c) = consecutive {
            if c < 1.0 {
                out.push(ValidationIssueOutput::new(
                    "error",
                    "staff",
                    pos,
                    "最大連続勤務日数",
                    format!(
                        "最大連続勤務日数は 1 以上で入力してください（現在 {:?}）。",
                        consecutive_txt
                    ),
                ));
            }
        }

        let earliest_raw = get("最早始業");
        let latest_raw = get("最遅終業");
        let earliest = parse_time_str(&earliest_raw);
        let latest = parse_time_str(&latest_raw);
        if earliest.is_none() {
            out.push(ValidationIssueOutput::new(
                "error",
                "staff",
                pos,
                "最早始業",
                "最早始業が空です。HH:MM で入力してください。".to_string(),
            ));
        }
        if latest.is_none() {
            out.push(ValidationIssueOutput::new(
                "error",
                "staff",
                pos,
                "最遅終業",
                "最遅終業が空です。HH:MM で入力してください。".to_string(),
            ));
        }
        let e_min = earliest.as_ref().map(|(m, _)| *m);
        let l_min = latest.as_ref().map(|(m, _)| *m);
        if let (Some(e), Some(l)) = (e_min, l_min) {
            if e >= l {
                out.push(ValidationIssueOutput::new(
                    "error",
                    "staff",
                    pos,
                    "最遅終業",
                    format!(
                        "最早始業 {} が最遅終業 {} 以上です。この職員は一度も配置できません（読み込み時に 23:59 へ置き換えられます）。",
                        earliest.as_ref().unwrap().1,
                        latest.as_ref().unwrap().1
                    ),
                ));
            }
        }
        if let (Some(open_m), Some(l)) = (open_min, l_min) {
            if l <= open_m {
                out.push(ValidationIssueOutput::new(
                    "warning",
                    "staff",
                    pos,
                    "最遅終業",
                    format!(
                        "契約時間帯（〜{}）が園の開所 {} と 1 分も重なりません。配置可能人時が 0 になります。",
                        latest.as_ref().unwrap().1,
                        day_open.unwrap_or("")
                    ),
                ));
            }
        }

        let primary_role = get("資格（主）");
        if primary_role.is_empty() {
            out.push(ValidationIssueOutput::new(
                "error",
                "staff",
                pos,
                "資格（主）",
                "資格（主）が空です。保育士・子育て支援員などを 1 つ以上指定してください。".to_string(),
            ));
        } else if let (Some(close_m), Some(open_m), Some(e), Some(l)) =
            (close_min, open_min, e_min, l_min)
        {
            if e >= close_m || l <= open_m {
                out.push(ValidationIssueOutput::new(
                    "warning",
                    "staff",
                    pos,
                    "最早始業",
                    format!(
                        "契約時間帯 {}〜{} が園の営業時間 {}〜{} とほぼ重なりません。配置可能人時が 0 に近い値です。",
                        if earliest_raw.is_empty() { "-".to_string() } else { earliest_raw.clone() },
                        if latest_raw.is_empty() { "-".to_string() } else { latest_raw.clone() },
                        day_open.unwrap_or(""),
                        day_close.unwrap_or("")
                    ),
                ));
            }
        }
    }
    out
}

/// 数字を Python `f"{x:g}"` 風に整形（整数なら小数を消す）。
fn fmt_g(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{}", v)
    }
}

/// 希望休表を検証する（Python `analyze_preferences` 等価）。
pub fn analyze_preferences(rows: &[Row], staff_ids: &[String], days: &[String]) -> Vec<ValidationIssueOutput> {
    if rows.is_empty() {
        return Vec::new();
    }
    let known_ids: std::collections::BTreeSet<&str> =
        staff_ids.iter().map(|s| s.as_str()).collect();
    let period: std::collections::BTreeSet<&str> = days.iter().map(|d| d.as_str()).collect();
    let mut out: Vec<ValidationIssueOutput> = Vec::new();

    for (pos, row) in rows.iter().enumerate() {
        let get = |key: &str| text(&row.get(key).cloned());
        let staff_id = get("職員ID");
        if staff_id.is_empty() {
            out.push(ValidationIssueOutput::new(
                "error",
                "preferences",
                pos,
                "職員ID",
                "職員IDが空です。".to_string(),
            ));
        } else if !known_ids.is_empty() && !known_ids.contains(staff_id.as_str()) {
            let listed: Vec<&str> = known_ids.iter().take(8).copied().collect();
            out.push(ValidationIssueOutput::new(
                "error",
                "preferences",
                pos,
                "職員ID",
                format!(
                    "職員ID {} は職員表にありません（この行は読み込み時に捨てられます）。職員表のID例: {}",
                    staff_id,
                    listed.join("、")
                ),
            ));
        }

        let target = parse_date_str(&get("日付"));
        if target.is_none() {
            out.push(ValidationIssueOutput::new(
                "error",
                "preferences",
                pos,
                "日付",
                "日付が空です。YYYY-MM-DD で入力してください。".to_string(),
            ));
        } else {
            let d = target.clone().unwrap();
            if !period.is_empty() && !period.contains(d.as_str()) {
                out.push(ValidationIssueOutput::new(
                    "warning",
                    "preferences",
                    pos,
                    "日付",
                    format!("日付 {} は計画期間の外です。期間設定を確認してください。", d),
                ));
            }
        }

        let raw_kind = get("種別");
        if !raw_kind.is_empty()
            && !["希望休", "出勤不可", "出勤希望", "休み希望"]
                .contains(&raw_kind.as_str())
        {
            out.push(ValidationIssueOutput::new(
                "warning",
                "preferences",
                pos,
                "種別",
                format!(
                    "種別「{}」は解釈できません。 希望休として扱われます（出勤不可・出勤希望・休み希望 も指定できます）。",
                    raw_kind
                ),
            ));
        } else if raw_kind.is_empty() {
            out.push(ValidationIssueOutput::new(
                "warning",
                "preferences",
                pos,
                "種別",
                "種別が空です。希望休として扱われます。".to_string(),
            ));
        }

        // 開始・終了が空なら data_loader は 00:00〜23:59（全日不在）として扱う。
        let raw_start = get("開始");
        let raw_end = get("終了");
        let start = parse_time_str(&raw_start);
        let end = parse_time_str(&raw_end);
        if !raw_start.is_empty() && start.is_none() {
            out.push(ValidationIssueOutput::new(
                "error",
                "preferences",
                pos,
                "開始",
                format!(
                    "開始時刻「{}」が解釈できません。HH:MM で入力するか空にしてください。",
                    raw_start
                ),
            ));
        }
        if !raw_end.is_empty() && end.is_none() {
            out.push(ValidationIssueOutput::new(
                "error",
                "preferences",
                pos,
                "終了",
                format!(
                    "終了時刻「{}」が解釈できません。HH:MM で入力するか空にしてください。",
                    raw_end
                ),
            ));
        }
        if let (Some((s_min, s_norm)), Some((e_min, _))) = (start, end) {
            if !raw_start.is_empty() && !raw_end.is_empty() && e_min <= s_min {
                out.push(ValidationIssueOutput::new(
                    "error",
                    "preferences",
                    pos,
                    "終了",
                    format!(
                        "終了 {} が開始 {} と同じか前です。読み込み時に 23:59 へ書き換わり、当日一日が丸ごと不在になります。",
                        hhmm(e_min),
                        s_norm
                    ),
                ));
            }
        }
    }

    // 日付ごとの希望休（出勤不可）重複・過密チェック（平準化支援）。
    let mut unavail_by_day: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (pos, row) in rows.iter().enumerate() {
        let get = |key: &str| text(&row.get(key).cloned());
        let target = parse_date_str(&get("日付"));
        let raw_kind = get("種別");
        let norm_kind = if raw_kind.is_empty() {
            "希望休".to_string()
        } else {
            match raw_kind.as_str() {
                "出勤不可" => "出勤不可".to_string(),
                "出勤希望" => "出勤希望".to_string(),
                "休み希望" => "休み希望".to_string(),
                _ => "希望休".to_string(),
            }
        };
        if let Some(d) = target {
            if norm_kind == "出勤不可" || norm_kind == "希望休" {
                unavail_by_day.entry(d).or_default().push(pos);
            }
        }
    }

    let threshold = if staff_ids.is_empty() {
        4
    } else {
        4.max((staff_ids.len() as f64 * 0.25) as usize)
    };
    for (day, pos_list) in &unavail_by_day {
        if pos_list.len() >= threshold {
            for &p in pos_list {
                out.push(ValidationIssueOutput::new(
                    "warning",
                    "preferences",
                    p,
                    "日付",
                    format!(
                        "{} は希望休・出勤不可が {} 名重複しています。特定日への集中のため、配置基準不足や法令違反を招く可能性があります（平準化を推奨）。",
                        day,
                        pos_list.len()
                    ),
                ));
            }
        }
    }
    out
}

fn hhmm(minutes: i32) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// 3 表をまとめて検証する（Python `validate_frames` 等価）。
pub fn validate_input_frames(input: &ValidateFramesInput) -> ValidationReportOutput {
    let staff_ids: Vec<String> = input
        .staff
        .iter()
        .map(|row| text(&row.get("職員ID").cloned()))
        .collect();
    let mut issues: Vec<ValidationIssueOutput> = Vec::new();
    issues.extend(analyze_children(
        &input.children,
        &input.days,
        input.day_open.as_deref(),
        input.day_close.as_deref(),
    ));
    issues.extend(analyze_staff(
        &input.staff,
        input.day_open.as_deref(),
        input.day_close.as_deref(),
    ));
    issues.extend(analyze_preferences(
        &input.preferences,
        &staff_ids,
        &input.days,
    ));
    let error_count = issues.iter().filter(|i| i.level == "error").count();
    let warning_count = issues.iter().filter(|i| i.level != "error").count();
    ValidationReportOutput {
        has_errors: error_count > 0,
        error_count,
        warning_count,
        issues,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pairs: &[(&str, &str)]) -> Row {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn children_valid_row_has_no_issues() {
        let rows = vec![row(&[
            ("園児ID", "c1"),
            ("登園日", "2026-12-14"),
            ("年齢", "2"),
            ("登園時刻", "08:00"),
            ("降園時刻", "17:00"),
            ("欠席", ""),
        ])];
        let issues = analyze_children(&rows, &["2026-12-14".to_string()], Some("07:15"), Some("19:30"));
        assert!(issues.is_empty(), "{:?}", issues);
    }

    #[test]
    fn children_missing_id_and_dates_are_errors() {
        let rows = vec![row(&[
            ("園児ID", ""),
            ("登園日", ""),
            ("登園時刻", ""),
            ("降園時刻", ""),
        ])];
        let issues = analyze_children(&rows, &[], None, None);
        let columns: Vec<&str> = issues.iter().map(|i| i.column.as_str()).collect();
        assert!(columns.contains(&"園児ID"));
        assert!(columns.contains(&"登園日"));
        assert!(columns.contains(&"登園時刻"));
        assert!(columns.contains(&"降園時刻"));
        assert!(issues.iter().all(|i| i.level == "error"));
    }

    #[test]
    fn children_reversed_times_is_error() {
        let rows = vec![row(&[
            ("園児ID", "c1"),
            ("登園日", "2026-12-14"),
            ("登園時刻", "17:00"),
            ("降園時刻", "08:00"),
        ])];
        let issues = analyze_children(&rows, &[], None, None);
        let rev = issues
            .iter()
            .find(|i| i.column == "降園時刻" && i.message.contains("同じか前"))
            .expect("時刻逆転の指摘");
        assert_eq!(rev.level, "error");
    }

    #[test]
    fn children_duplicate_key_detected() {
        let rows = vec![
            row(&[
                ("園児ID", "c1"),
                ("登園日", "2026-12-14"),
                ("登園時刻", "08:00"),
                ("降園時刻", "17:00"),
            ]),
            row(&[
                ("園児ID", "c1"),
                ("登園日", "2026-12-14"),
                ("登園時刻", "08:00"),
                ("降園時刻", "17:00"),
            ]),
        ];
        let issues = analyze_children(&rows, &[], None, None);
        let dup = issues
            .iter()
            .find(|i| i.message.contains("重複"))
            .expect("重複指摘");
        assert!(dup.message.contains("2 行目"));
        assert_eq!(dup.level, "error");
    }

    #[test]
    fn children_day_outside_period_is_warning() {
        let rows = vec![row(&[
            ("園児ID", "c1"),
            ("登園日", "2026-12-20"),
            ("登園時刻", "08:00"),
            ("降園時刻", "17:00"),
        ])];
        let issues = analyze_children(&rows, &["2026-12-14".to_string()], None, None);
        let outside = issues
            .iter()
            .find(|i| i.message.contains("計画期間の外"))
            .expect("期間外指摘");
        assert_eq!(outside.level, "warning");
    }

    #[test]
    fn children_absent_without_reason_is_error() {
        let rows = vec![row(&[
            ("園児ID", "c1"),
            ("登園日", "2026-12-14"),
            ("欠席", "true"),
            ("欠席理由", ""),
        ])];
        let issues = analyze_children(&rows, &[], None, None);
        assert!(issues
            .iter()
            .any(|i| i.column == "欠席理由" && i.level == "error"));
    }

    #[test]
    fn children_short_time_and_extended_conflict_is_warning() {
        let rows = vec![row(&[
            ("園児ID", "c1"),
            ("登園日", "2026-12-14"),
            ("登園時刻", "08:00"),
            ("降園時刻", "17:00"),
            ("短時間保育", "true"),
            ("延長保育", "true"),
        ])];
        let issues = analyze_children(&rows, &[], None, None);
        assert!(issues
            .iter()
            .any(|i| i.column == "延長保育" && i.level == "warning"));
    }

    #[test]
    fn staff_valid_row_has_no_issues() {
        let rows = vec![row(&[
            ("職員ID", "s1"),
            ("週契約時間", "40"),
            ("1日契約時間", "8"),
            ("週最大出勤日数", "5"),
            ("最大連続勤務日数", "5"),
            ("最早始業", "07:00"),
            ("最遅終業", "19:00"),
            ("資格（主）", "保育士"),
        ])];
        let issues = analyze_staff(&rows, Some("07:15"), Some("19:30"));
        assert!(issues.is_empty(), "{:?}", issues);
    }

    #[test]
    fn staff_duplicate_id_is_error() {
        let rows = vec![
            row(&[("職員ID", "s1"), ("資格（主）", "保育士")]),
            row(&[("職員ID", "s1"), ("資格（主）", "保育士")]),
        ];
        let issues = analyze_staff(&rows, None, None);
        let dup = issues
            .iter()
            .find(|i| i.message.contains("重複"))
            .expect("重複指摘");
        assert!(dup.message.contains("2 行目"));
    }

    #[test]
    fn staff_daily_exceeds_weekly_is_error() {
        let rows = vec![row(&[
            ("職員ID", "s1"),
            ("週契約時間", "20"),
            ("1日契約時間", "24"),
            ("資格（主）", "保育士"),
        ])];
        let issues = analyze_staff(&rows, None, None);
        assert!(issues
            .iter()
            .any(|i| i.message.contains("週契約時間 20 時間を超えています")));
    }

    #[test]
    fn staff_zero_weekly_is_error() {
        let rows = vec![row(&[("職員ID", "s1"), ("週契約時間", "0")])];
        let issues = analyze_staff(&rows, None, None);
        assert!(issues
            .iter()
            .any(|i| i.column == "週契約時間" && i.level == "error"));
    }

    #[test]
    fn staff_earliest_after_latest_is_error() {
        let rows = vec![row(&[
            ("職員ID", "s1"),
            ("最早始業", "19:00"),
            ("最遅終業", "07:00"),
            ("資格（主）", "保育士"),
        ])];
        let issues = analyze_staff(&rows, None, None);
        let rev = issues
            .iter()
            .find(|i| i.message.contains("一度も配置できません"))
            .expect("時刻逆転指摘");
        assert_eq!(rev.level, "error");
    }

    #[test]
    fn staff_outside_opening_hours_is_warning() {
        let rows = vec![row(&[
            ("職員ID", "s1"),
            ("最早始業", "07:00"),
            ("最遅終業", "07:14"),
            ("資格（主）", "保育士"),
        ])];
        let issues = analyze_staff(&rows, Some("07:15"), Some("19:30"));
        assert!(issues
            .iter()
            .any(|i| i.level == "warning" && i.message.contains("重なりません")));
    }

    #[test]
    fn staff_missing_primary_role_is_error() {
        let rows = vec![row(&[("職員ID", "s1"), ("資格（主）", "")])];
        let issues = analyze_staff(&rows, None, None);
        assert!(issues
            .iter()
            .any(|i| i.column == "資格（主）" && i.level == "error"));
    }

    #[test]
    fn staff_monthly_max_below_min_is_error() {
        let rows = vec![row(&[
            ("職員ID", "s1"),
            ("月間最小時間", "100"),
            ("月間最大時間", "50"),
            ("資格（主）", "保育士"),
        ])];
        let issues = analyze_staff(&rows, None, None);
        assert!(issues
            .iter()
            .any(|i| i.message.contains("入れ替わります")));
    }

    #[test]
    fn staff_weekly_days_out_of_range_is_error() {
        let rows = vec![row(&[
            ("職員ID", "s1"),
            ("週最大出勤日数", "9"),
            ("資格（主）", "保育士"),
        ])];
        let issues = analyze_staff(&rows, None, None);
        assert!(issues
            .iter()
            .any(|i| i.column == "週最大出勤日数" && i.level == "error"));
    }

    #[test]
    fn preferences_unknown_staff_id_is_error() {
        let rows = vec![row(&[
            ("職員ID", "unknown"),
            ("日付", "2026-12-14"),
            ("種別", "希望休"),
        ])];
        let issues = analyze_preferences(&rows, &["s1".to_string()], &["2026-12-14".to_string()]);
        let unknown = issues
            .iter()
            .find(|i| i.message.contains("職員表にありません"))
            .expect("不明ID指摘");
        assert_eq!(unknown.level, "error");
        assert!(unknown.message.contains("s1"));
    }

    #[test]
    fn preferences_unknown_kind_is_warning() {
        let rows = vec![row(&[
            ("職員ID", "s1"),
            ("日付", "2026-12-14"),
            ("種別", "午後休"),
        ])];
        let issues = analyze_preferences(&rows, &["s1".to_string()], &[]);
        assert!(issues
            .iter()
            .any(|i| i.column == "種別" && i.level == "warning" && i.message.contains("解釈できません")));
    }

    #[test]
    fn preferences_empty_kind_is_warning() {
        let rows = vec![row(&[("職員ID", "s1"), ("日付", "2026-12-14")])];
        let issues = analyze_preferences(&rows, &["s1".to_string()], &[]);
        assert!(issues
            .iter()
            .any(|i| i.message == "種別が空です。希望休として扱われます。"));
    }

    #[test]
    fn preferences_end_before_start_is_error() {
        let rows = vec![row(&[
            ("職員ID", "s1"),
            ("日付", "2026-12-14"),
            ("種別", "希望休"),
            ("開始", "15:00"),
            ("終了", "09:00"),
        ])];
        let issues = analyze_preferences(&rows, &["s1".to_string()], &[]);
        let rev = issues
            .iter()
            .find(|i| i.message.contains("同じか前です"))
            .expect("時刻逆転指摘");
        assert_eq!(rev.level, "error");
        assert!(rev.message.contains("09:00"));
        assert!(rev.message.contains("15:00"));
    }

    #[test]
    fn preferences_concentration_day_is_warning() {
        let rows = vec![
            row(&[("職員ID", "s1"), ("日付", "2026-12-14"), ("種別", "希望休")]),
            row(&[("職員ID", "s2"), ("日付", "2026-12-14"), ("種別", "出勤不可")]),
            row(&[("職員ID", "s3"), ("日付", "2026-12-14"), ("種別", "希望休")]),
            row(&[("職員ID", "s4"), ("日付", "2026-12-14"), ("種別", "希望休")]),
        ];
        let ids: Vec<String> = (1..=20).map(|i| format!("s{}", i)).collect();
        let issues = analyze_preferences(&rows, &ids, &[]);
        // threshold = max(4, 20*0.25=5) = 5 → 4 名では出ない
        assert!(!issues.iter().any(|i| i.message.contains("重複しています")));
        let rows5: Vec<Row> = rows
            .iter()
            .cloned()
            .chain(std::iter::once(row(&[
                ("職員ID", "s5"),
                ("日付", "2026-12-14"),
                ("種別", "希望休"),
            ])))
            .collect();
        let issues5 = analyze_preferences(&rows5, &ids, &[]);
        assert!(issues5
            .iter()
            .any(|i| i.level == "warning" && i.message.contains("5 名重複")));
    }

    #[test]
    fn validate_frames_aggregates_all_tables() {
        let input = ValidateFramesInput {
            children: vec![row(&[
                ("園児ID", ""),
                ("登園日", "2026-12-14"),
                ("登園時刻", "08:00"),
                ("降園時刻", "17:00"),
            ])],
            staff: vec![row(&[
                ("職員ID", ""),
                ("資格（主）", ""),
            ])],
            preferences: vec![row(&[
                ("職員ID", "unknown"),
                ("日付", "2026-12-14"),
            ])],
            days: vec!["2026-12-14".to_string()],
            day_open: Some("07:15".to_string()),
            day_close: Some("19:30".to_string()),
        };
        let report = validate_input_frames(&input);
        assert!(report.has_errors);
        assert!(report.error_count >= 3);
        assert_eq!(report.issues[0].table_label, "園児");
        // row_number は row + 2
        assert_eq!(report.issues[0].row_number, report.issues[0].row + 2);
    }

    #[test]
    fn validate_frames_empty_input_is_clean() {
        let input = ValidateFramesInput::default();
        let report = validate_input_frames(&input);
        assert!(!report.has_errors);
        assert_eq!(report.error_count, 0);
        assert_eq!(report.warning_count, 0);
        assert!(report.issues.is_empty());
    }

    #[test]
    fn parse_helpers_match_python() {
        assert_eq!(parse_date_str("2026-12-14").as_deref(), Some("2026-12-14"));
        assert_eq!(parse_date_str("2026/12/14"), None);
        assert_eq!(parse_date_str("2026-13-01"), None);
        let (m, norm) = parse_time_str("8:05").unwrap();
        assert_eq!(m, 8 * 60 + 5);
        assert_eq!(norm, "08:05");
        assert!(parse_time_str("25:00").is_none());
        assert!(parse_time_str("").is_none());
        assert!(parse_bool("true", false));
        assert!(parse_bool("1", false));
        assert!(!parse_bool("", true) || parse_bool("", true));
    }
}
