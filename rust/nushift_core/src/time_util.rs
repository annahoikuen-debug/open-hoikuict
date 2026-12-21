//! 軽量な時刻ユーティリティ（`"HH:MM"` ⇄ 分数）。
//!
//! `E:\nushift\nushift\crates\nushift-core\src\time_util.rs` と同期配置した
//! 共通モジュール。シフト計算・配置基準計算で使う共通変換。浮動小数点を使わず
//! 整数のみで処理するため決定論的。

/// `"HH:MM"`（または `"HH:MM:SS"`、秒は切り捨て）を 0:00 起算の分数へ変換する。
///
/// # Errors
/// - `:` 区切りの 2〜3 要素でない
/// - 時・分・秒が数値でない、または範囲外（時 0..=47、分/秒 0..=59）
pub fn hhmm_to_minutes(raw: &str) -> Result<i32, String> {
    let parts: Vec<&str> = raw.trim().split(':').collect();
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
    if !(0..=47).contains(&hour) {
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
        // 秒は切り捨て（分単位集計の契約）
    }
    Ok(hour * 60 + minute)
}

/// 分数を `"HH:MM"` へフォーマットする。負数は 0 扱い、24 時を超えても
/// `25:30` のようにそのまま表記する（日跨ぎ勤務の集計契約）。
#[allow(dead_code)]
#[must_use]
pub fn minutes_to_hhmm(minutes: i32) -> String {
    let m = if minutes < 0 { 0 } else { minutes };
    format!("{:02}:{:02}", m / 60, m % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hhmm_to_minutes_basic() {
        assert_eq!(hhmm_to_minutes("08:30"), Ok(510));
        assert_eq!(hhmm_to_minutes("00:00"), Ok(0));
        assert_eq!(hhmm_to_minutes("18:45"), Ok(1125));
        assert_eq!(hhmm_to_minutes("24:00"), Ok(1440));
        assert_eq!(hhmm_to_minutes("08:30:15"), Ok(510)); // 秒切り捨て
    }

    #[test]
    fn test_hhmm_to_minutes_errors() {
        assert!(hhmm_to_minutes("08:60").is_err());
        assert!(hhmm_to_minutes("48:00").is_err()); // 時は 0..=47
        assert!(hhmm_to_minutes("ab:cd").is_err());
        assert!(hhmm_to_minutes("").is_err());
        assert!(hhmm_to_minutes("08").is_err());
        assert!(hhmm_to_minutes("08:30:60").is_err());
    }

    #[test]
    fn test_minutes_to_hhmm_basic() {
        assert_eq!(minutes_to_hhmm(510), "08:30");
        assert_eq!(minutes_to_hhmm(0), "00:00");
        assert_eq!(minutes_to_hhmm(1125), "18:45");
        assert_eq!(minutes_to_hhmm(1530), "25:30"); // 日跨ぎ
        assert_eq!(minutes_to_hhmm(-5), "00:00"); // 負数は 0 扱い
    }

    #[test]
    fn test_roundtrip() {
        for raw in ["00:00", "08:30", "18:45", "23:59"] {
            let minutes = hhmm_to_minutes(raw).unwrap();
            assert_eq!(minutes_to_hhmm(minutes), raw);
        }
    }
}
