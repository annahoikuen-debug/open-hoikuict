//! カレンダー日付計算（Phase R6: R6-01〜R6-03）。
//!
//! 対応元: `calendar_service.py` の `start_of_week` / `shift_anchor_date` /
//! `view_window_dates` / `add_months` / `clamp_month_day` / `monthly_weekday_date` /
//! `generate_series_instances`（繰り返し展開は R6-03）。

use crate::primitives::{days_in_month, SimpleDate};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use serde::{Deserialize, Serialize};

// ============================================================================
// R6-01: start_of_week / shift_anchor_date / view_window_dates
// ============================================================================

/// 週の開始日（月曜日）を返す（Python `date.weekday()` 月曜日=0 と同等）。
pub fn start_of_week(value: &SimpleDate) -> SimpleDate {
    let weekday = value.weekday_mon0() as i32;
    value.add_days(-weekday)
}

/// アンカー日付をモードに応じて移動する（Python `shift_anchor_date` 等価）。
/// mode: "day" / "week" / "month"
pub fn shift_anchor_date(mode: &str, anchor: &SimpleDate, direction: i32) -> SimpleDate {
    match mode {
        "day" => anchor.add_days(direction),
        "week" => anchor.add_days(7 * direction),
        "month" => {
            let mut year = anchor.year;
            let mut month = (anchor.month as i32) + direction;
            while month < 1 {
                month += 12;
                year -= 1;
            }
            while month > 12 {
                month -= 12;
                year += 1;
            }
            let last_day = days_in_month(year, month as u32).unwrap_or(28).min(anchor.day);
            SimpleDate { year, month: month as u32, day: last_day as u32 }
        }
        _ => anchor.clone(),
    }
}

/// 表示期間の開始日と終了日（未含む）を返す（Python `view_window_dates` 等価）。
/// mode: "day" / "week" / "month"
pub fn view_window_dates(mode: &str, anchor: &SimpleDate) -> (SimpleDate, SimpleDate) {
    match mode {
        "day" => (anchor.clone(), anchor.add_days(1)),
        "week" => {
            let start = start_of_week(anchor);
            (start, start.add_days(7))
        }
        "month" => {
            let month_start = SimpleDate { year: anchor.year, month: anchor.month, day: 1 };
            let grid_start = start_of_week(&month_start);
            (grid_start, grid_start.add_days(42))
        }
        _ => (anchor.clone(), anchor.add_days(1)),
    }
}

// ============================================================================
// R6-02: add_months / clamp_month_day / monthly_weekday_date
// ============================================================================

/// 年月を delta ヶ月分加算する（Python `add_months` 等価）。
pub fn add_months(year: i32, month: u32, delta: i32) -> (i32, u32) {
    let month_index = (year * 12 + (month as i32 - 1)) + delta;
    let (new_year, new_month_index) = euclidean_divmod(month_index, 12);
    (new_year, (new_month_index + 1) as u32)
}

/// 指定年月の末日をクランプした日付を返す（Python `clamp_month_day` 等価）。
pub fn clamp_month_day(year: i32, month: u32, day_value: i32) -> Option<SimpleDate> {
    if day_value < 1 {
        return None;
    }
    let last_day = days_in_month(year, month).ok()? as i32;
    if day_value > last_day {
        return None;
    }
    Some(SimpleDate { year, month, day: day_value as u32 })
}

/// 第N週の曜日を解決する（Python `monthly_weekday_date` 等価）。
/// expression: ordinal "1"〜"5"/"-1" + 曜日2文字。例 "3TU", "-1FR"。
pub fn monthly_weekday_date(year: i32, month: u32, expression: &str) -> Option<SimpleDate> {
    let char_len = expression.chars().count();
    if char_len < 3 {
        return None;
    }
    let split_idx = expression.char_indices().nth(char_len - 2)?.0;
    let (ordinal_str, weekday_str) = expression.split_at(split_idx);
    let weekday_names = [
        ("MO", 0),
        ("TU", 1),
        ("WE", 2),
        ("TH", 3),
        ("FR", 4),
        ("SA", 5),
        ("SU", 6),
    ];
    let weekday = weekday_names
        .iter()
        .find(|(name, _)| *name == weekday_str)
        .map(|(_, w)| *w)?;
    if !matches!(ordinal_str, "1" | "2" | "3" | "4" | "5" | "-1") {
        return None;
    }
    let (first_weekday, last_day) = month_range_info(year, month)?;
    let day = if ordinal_str == "-1" {
        let last_weekday = SimpleDate { year, month, day: last_day }.weekday_mon0() as i32;
        (last_day as i32 - ((last_weekday - weekday) % 7 + 7) % 7) as u32
    } else {
        let n: i32 = ordinal_str.parse().unwrap_or(1);
        (1 + (weekday - first_weekday as i32 + 7) % 7 + 7 * (n - 1)) as u32
    };
    clamp_month_day(year, month, day as i32)
}

/// 0除算を避ける Euclidean divmod（Python の divmod と同等）。
fn euclidean_divmod(n: i32, d: i32) -> (i32, i32) {
    let q = n.div_euclid(d);
    let r = n.rem_euclid(d);
    (q, r)
}

/// 指定年月の（1日の曜日, 月末日）を返す。
fn month_range_info(year: i32, month: u32) -> Option<(u32, u32)> {
    let first_weekday = SimpleDate { year, month, day: 1 }.weekday_mon0();
    let last_day = days_in_month(year, month).ok()?;
    Some((first_weekday, last_day))
}

// ============================================================================
// R6-03: generate_series_instances（繰り返し展開）
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecurrenceSpecInput {
    pub freq: String, // "daily" / "weekly" / "monthly" / "yearly"
    #[serde(default = "default_interval")]
    pub interval: i32,
    #[serde(default)]
    pub by_weekday: Option<String>,
    #[serde(default)]
    pub by_month_day: Option<String>,
    #[serde(default)]
    pub until_at: Option<String>, // UTC ISO 日時 ("YYYY-MM-DDTHH:MM:SS" / "+00:00" / "Z")
    #[serde(default)]
    pub count: Option<i32>,
    #[serde(default)]
    pub event_start_utc: String,
    #[serde(default)]
    pub event_end_utc: String,
    #[serde(default)]
    pub range_start_utc: String,
    #[serde(default)]
    pub range_end_utc: String,
    #[serde(default)]
    pub tz_offset_seconds: i64,
}

fn default_interval() -> i32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OccurrenceSlotOutput {
    pub original_start_iso: String,
    pub generated_start_iso: String,
    pub generated_end_iso: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NaiveDateTimeParts {
    date: SimpleDate,
    hour: u32,
    minute: u32,
    second: u32,
}

impl NaiveDateTimeParts {
    /// "YYYY-MM-DD" または "YYYY-MM-DDTHH:MM[:SS][...]" を UTC/ローカル時刻としてパースする。
    fn parse_iso(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let (date_part, time_part) = if let Some((d, t)) = trimmed.split_once('T') {
            (d, Some(t))
        } else if let Some((d, t)) = trimmed.split_once(' ') {
            (d, Some(t))
        } else {
            (trimmed, None)
        };
        let date = SimpleDate::parse_ymd(date_part).ok()?;
        let (hour, minute, second) = if let Some(tp) = time_part {
            let core_time = tp
                .split(['Z', '+', '-'])
                .next()
                .unwrap_or(tp)
                .split('.')
                .next()
                .unwrap_or(tp);
            let mut it = core_time.split(':');
            let h: u32 = it.next()?.parse().ok()?;
            let m: u32 = it.next()?.parse().ok()?;
            let s: u32 = it.next().unwrap_or("0").parse().ok()?;
            if h >= 24 || m >= 60 || s >= 60 {
                return None;
            }
            (h, m, s)
        } else {
            (0, 0, 0)
        };
        Some(Self { date, hour, minute, second })
    }

    fn to_epoch_seconds(self) -> i64 {
        let unix_epoch_ord = SimpleDate { year: 1970, month: 1, day: 1 }.to_ordinal_days();
        let days = self.date.to_ordinal_days() - unix_epoch_ord;
        days * 86_400
            + (self.hour as i64) * 3_600
            + (self.minute as i64) * 60
            + (self.second as i64)
    }

    fn from_epoch_seconds(epoch: i64) -> Option<Self> {
        let unix_epoch_ord = SimpleDate { year: 1970, month: 1, day: 1 }.to_ordinal_days();
        let days = epoch.div_euclid(86_400);
        let rem = epoch.rem_euclid(86_400);
        let date = SimpleDate::from_ordinal_days(unix_epoch_ord + days).ok()?;
        let hour = (rem / 3_600) as u32;
        let minute = ((rem % 3_600) / 60) as u32;
        let second = (rem % 60) as u32;
        Some(Self { date, hour, minute, second })
    }

    fn to_utc_iso(self) -> String {
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}+00:00",
            self.date.year, self.date.month, self.date.day, self.hour, self.minute, self.second
        )
    }
}

fn split_csv_weekdays_rs(raw: Option<&str>) -> Vec<i32> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    let map = [
        ("MO", 0),
        ("TU", 1),
        ("WE", 2),
        ("TH", 3),
        ("FR", 4),
        ("SA", 5),
        ("SU", 6),
    ];
    let mut out = Vec::new();
    for token in raw.split(',') {
        let key = token.trim().to_uppercase();
        if let Some((_, w)) = map.iter().find(|(k, _)| *k == key) {
            if !out.contains(w) {
                out.push(*w);
            }
        }
    }
    out.sort_unstable();
    out
}

fn split_csv_numbers_rs(raw: Option<&str>) -> Vec<i32> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for token in raw.split(',') {
        let trimmed = token.trim();
        if let Ok(v) = trimmed.parse::<i32>() {
            out.push(v);
        }
    }
    out
}

/// 繰り返し予定を展開する（Python `generate_series_instances` 等価）。
pub fn generate_series_instances(spec: &RecurrenceSpecInput) -> Vec<OccurrenceSlotOutput> {
    let Some(event_start) = NaiveDateTimeParts::parse_iso(&spec.event_start_utc) else {
        return Vec::new();
    };
    let Some(event_end) = NaiveDateTimeParts::parse_iso(&spec.event_end_utc) else {
        return Vec::new();
    };
    let Some(range_start) = NaiveDateTimeParts::parse_iso(&spec.range_start_utc) else {
        return Vec::new();
    };
    let Some(range_end) = NaiveDateTimeParts::parse_iso(&spec.range_end_utc) else {
        return Vec::new();
    };

    let anchor_start_utc = event_start.to_epoch_seconds();
    let duration_secs = event_end.to_epoch_seconds() - anchor_start_utc;
    let range_start_utc = range_start.to_epoch_seconds();
    let range_end_utc = range_end.to_epoch_seconds();
    let until_utc = spec
        .until_at
        .as_deref()
        .and_then(NaiveDateTimeParts::parse_iso)
        .map(NaiveDateTimeParts::to_epoch_seconds);

    let offset = spec.tz_offset_seconds;
    let Some(local_start) = NaiveDateTimeParts::from_epoch_seconds(anchor_start_utc + offset) else {
        return Vec::new();
    };
    let Some(range_end_local) = NaiveDateTimeParts::from_epoch_seconds(range_end_utc + offset) else {
        return Vec::new();
    };
    let until_local = until_utc.and_then(|u| NaiveDateTimeParts::from_epoch_seconds(u + offset));

    let interval = spec.interval.max(1);
    let mut results: Vec<OccurrenceSlotOutput> = Vec::new();
    let mut count_seen: i32 = 0;

    let mut maybe_add = |candidate_local: NaiveDateTimeParts,
                         results: &mut Vec<OccurrenceSlotOutput>|
     -> bool {
        let candidate_utc = candidate_local.to_epoch_seconds() - offset;
        if candidate_utc < anchor_start_utc {
            return false;
        }
        if let Some(u) = until_utc {
            if candidate_utc > u {
                return false;
            }
        }
        if let Some(max_count) = spec.count {
            if count_seen >= max_count {
                return false;
            }
        }
        count_seen += 1;
        let candidate_end_utc = candidate_utc + duration_secs;
        if candidate_utc < range_end_utc && candidate_end_utc > range_start_utc {
            if let (Some(start_dt), Some(end_dt)) = (
                NaiveDateTimeParts::from_epoch_seconds(candidate_utc),
                NaiveDateTimeParts::from_epoch_seconds(candidate_end_utc),
            ) {
                let start_iso = start_dt.to_utc_iso();
                results.push(OccurrenceSlotOutput {
                    original_start_iso: start_iso.clone(),
                    generated_start_iso: start_iso,
                    generated_end_iso: end_dt.to_utc_iso(),
                });
            }
        }
        true
    };

    match spec.freq.as_str() {
        "daily" => {
            let mut current_local = local_start;
            let mut step: i32 = 0;
            loop {
                let candidate_utc = current_local.to_epoch_seconds() - offset;
                if candidate_utc >= range_end_utc || step > 7300 {
                    break;
                }
                if !maybe_add(current_local, &mut results) {
                    break;
                }
                current_local.date = current_local.date.add_days(interval);
                step += 1;
            }
        }
        "weekly" => {
            let mut weekdays = split_csv_weekdays_rs(spec.by_weekday.as_deref());
            if weekdays.is_empty() {
                weekdays.push(local_start.date.weekday_mon0() as i32);
            }
            let week_start = start_of_week(&local_start.date);
            let mut week_index: i32 = 0;
            loop {
                let current_week = week_start.add_days(week_index * interval * 7);
                let mut done = false;
                for &weekday in &weekdays {
                    let current_day = current_week.add_days(weekday);
                    let candidate_local = NaiveDateTimeParts {
                        date: current_day,
                        hour: local_start.hour,
                        minute: local_start.minute,
                        second: local_start.second,
                    };
                    let candidate_utc = candidate_local.to_epoch_seconds() - offset;
                    if candidate_utc < anchor_start_utc {
                        continue;
                    }
                    if candidate_utc >= range_end_utc
                        && until_utc.map_or(true, |u| candidate_utc > u)
                    {
                        done = true;
                        continue;
                    }
                    if !maybe_add(candidate_local, &mut results) {
                        return results;
                    }
                }
                if done && current_week > range_end_local.date {
                    break;
                }
                week_index += 1;
                if week_index > 1040 {
                    break;
                }
            }
        }
        "monthly" => {
            let mut month_days = split_csv_numbers_rs(spec.by_month_day.as_deref());
            if month_days.is_empty() {
                month_days.push(local_start.date.day as i32);
            }
            month_days.sort_unstable();
            month_days.dedup();

            let mut step: i32 = 0;
            loop {
                let (year_value, month_value) =
                    add_months(local_start.date.year, local_start.date.month, step * interval);
                let mut generated = false;
                let candidates: Vec<Option<SimpleDate>> = match spec.by_weekday.as_deref() {
                    Some(expr) if expr.chars().count() >= 3 => {
                        let char_len = expr.chars().count();
                        let split_idx = expr.char_indices().nth(char_len - 2).map(|(i, _)| i).unwrap_or(0);
                        let ord = &expr[..split_idx];
                        if matches!(ord, "1" | "2" | "3" | "4" | "5" | "-1") {
                            vec![monthly_weekday_date(year_value, month_value, expr)]
                        } else {
                            month_days
                                .iter()
                                .map(|&d| clamp_month_day(year_value, month_value, d))
                                .collect()
                        }
                    }
                    _ => month_days
                        .iter()
                        .map(|&d| clamp_month_day(year_value, month_value, d))
                        .collect(),
                };
                for current_day in candidates.into_iter().flatten() {
                    let candidate_local = NaiveDateTimeParts {
                        date: current_day,
                        hour: local_start.hour,
                        minute: local_start.minute,
                        second: local_start.second,
                    };
                    let candidate_utc = candidate_local.to_epoch_seconds() - offset;
                    if candidate_utc >= range_end_utc
                        && until_utc.map_or(true, |u| candidate_utc > u)
                    {
                        continue;
                    }
                    if candidate_utc < anchor_start_utc {
                        continue;
                    }
                    generated = true;
                    if !maybe_add(candidate_local, &mut results) {
                        return results;
                    }
                }
                if !generated
                    && step > 0
                    && until_local.map_or(false, |u| {
                        SimpleDate { year: year_value, month: month_value, day: 1 } > u.date
                    })
                {
                    break;
                }
                step += 1;
                if step > 240 {
                    break;
                }
            }
        }
        _ => {
            // "yearly"
            let mut day_values = split_csv_numbers_rs(spec.by_month_day.as_deref());
            if day_values.is_empty() {
                day_values.push(local_start.date.day as i32);
            }
            day_values.sort_unstable();
            day_values.dedup();
            let mut step: i32 = 0;
            loop {
                let year_value = local_start.date.year + step * interval;
                let mut generated = false;
                for &day_value in &day_values {
                    let Some(current_day) =
                        clamp_month_day(year_value, local_start.date.month, day_value)
                    else {
                        continue;
                    };
                    let candidate_local = NaiveDateTimeParts {
                        date: current_day,
                        hour: local_start.hour,
                        minute: local_start.minute,
                        second: local_start.second,
                    };
                    let candidate_utc = candidate_local.to_epoch_seconds() - offset;
                    if candidate_utc >= range_end_utc
                        && until_utc.map_or(true, |u| candidate_utc > u)
                    {
                        continue;
                    }
                    if candidate_utc < anchor_start_utc {
                        continue;
                    }
                    generated = true;
                    if !maybe_add(candidate_local, &mut results) {
                        return results;
                    }
                }
                if !generated
                    && step > 0
                    && until_local.map_or(false, |u| year_value > u.date.year)
                {
                    break;
                }
                step += 1;
                if step > 100 {
                    break;
                }
            }
        }
    }

    results
}

// ============================================================================
// PyO3 公開関数（R6-04）
// ============================================================================

#[pyfunction]
pub fn calendar_start_of_week_json(date_iso: &str) -> PyResult<String> {
    let d = SimpleDate::parse_ymd(date_iso)
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:{e}")))?;
    let start = start_of_week(&d);
    Ok(serde_json::to_string(&start).map_err(|e| PyValueError::new_err(e.to_string()))?)
}

#[pyfunction]
pub fn calendar_shift_anchor_date_json(
    mode: &str,
    anchor_iso: &str,
    direction: i32,
) -> PyResult<String> {
    let anchor = SimpleDate::parse_ymd(anchor_iso)
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:{e}")))?;
    let moved = shift_anchor_date(mode, &anchor, direction);
    Ok(serde_json::to_string(&moved).map_err(|e| PyValueError::new_err(e.to_string()))?)
}

#[pyfunction]
pub fn calendar_view_window_dates_json(mode: &str, anchor_iso: &str) -> PyResult<String> {
    let anchor = SimpleDate::parse_ymd(anchor_iso)
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:{e}")))?;
    let (start, end) = view_window_dates(mode, &anchor);
    let payload = serde_json::json!({
        "start": start.to_ymd_string(),
        "end": end.to_ymd_string(),
    });
    Ok(serde_json::to_string(&payload).map_err(|e| PyValueError::new_err(e.to_string()))?)
}

#[pyfunction]
pub fn calendar_add_months_json(year: i32, month: u32, delta: i32) -> PyResult<String> {
    let (y, m) = add_months(year, month, delta);
    let payload = serde_json::json!({ "year": y, "month": m });
    Ok(serde_json::to_string(&payload).map_err(|e| PyValueError::new_err(e.to_string()))?)
}

#[pyfunction]
pub fn calendar_clamp_month_day_json(year: i32, month: u32, day_value: i32) -> PyResult<String> {
    match clamp_month_day(year, month, day_value) {
        Some(d) => {
            let payload = serde_json::json!({ "year": d.year, "month": d.month, "day": d.day });
            Ok(serde_json::to_string(&payload).map_err(|e| PyValueError::new_err(e.to_string()))?)
        }
        None => Ok("null".to_string()),
    }
}

#[pyfunction]
pub fn calendar_monthly_weekday_date_json(year: i32, month: u32, expression: &str) -> PyResult<String> {
    match monthly_weekday_date(year, month, expression) {
        Some(d) => {
            let payload = serde_json::json!({ "year": d.year, "month": d.month, "day": d.day });
            Ok(serde_json::to_string(&payload).map_err(|e| PyValueError::new_err(e.to_string()))?)
        }
        None => Ok("null".to_string()),
    }
}

#[pyfunction]
pub fn calendar_generate_series_instances_json(spec_json: &str) -> PyResult<String> {
    let spec: RecurrenceSpecInput = serde_json::from_str(spec_json)
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:{e}")))?;
    let slots = generate_series_instances(&spec);
    Ok(serde_json::to_string(&slots).map_err(|e| PyValueError::new_err(e.to_string()))?)
}

// ============================================================================
// 単体テスト
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_start_of_week_monday() {
        // 2026-12-19 は土曜日
        let d = SimpleDate { year: 2026, month: 12, day: 19 };
        let start = start_of_week(&d);
        assert_eq!(start, SimpleDate { year: 2026, month: 12, day: 14 });
    }

    #[test]
    fn test_start_of_week_sunday() {
        // 2026-12-20 は日曜日
        let d = SimpleDate { year: 2026, month: 12, day: 20 };
        let start = start_of_week(&d);
        assert_eq!(start, SimpleDate { year: 2026, month: 12, day: 14 });
    }

    #[test]
    fn test_shift_anchor_date_day() {
        let d = SimpleDate { year: 2026, month: 12, day: 19 };
        assert_eq!(
            shift_anchor_date("day", &d, 1),
            SimpleDate { year: 2026, month: 12, day: 20 }
        );
        assert_eq!(
            shift_anchor_date("day", &d, -1),
            SimpleDate { year: 2026, month: 12, day: 18 }
        );
    }

    #[test]
    fn test_shift_anchor_date_week() {
        let d = SimpleDate { year: 2026, month: 12, day: 19 };
        assert_eq!(
            shift_anchor_date("week", &d, 1),
            SimpleDate { year: 2026, month: 12, day: 26 }
        );
    }

    #[test]
    fn test_shift_anchor_date_month() {
        let d = SimpleDate { year: 2026, month: 12, day: 31 };
        // 1ヶ月後は 2027-01-31
        assert_eq!(
            shift_anchor_date("month", &d, 1),
            SimpleDate { year: 2027, month: 1, day: 31 }
        );
        // 1ヶ月前は 2026-11-30（11月は30日なのでクランプ）
        assert_eq!(
            shift_anchor_date("month", &d, -1),
            SimpleDate { year: 2026, month: 11, day: 30 }
        );
    }

    #[test]
    fn test_view_window_dates_day() {
        let d = SimpleDate { year: 2026, month: 12, day: 19 };
        let (start, end) = view_window_dates("day", &d);
        assert_eq!(start, SimpleDate { year: 2026, month: 12, day: 19 });
        assert_eq!(end, SimpleDate { year: 2026, month: 12, day: 20 });
    }

    #[test]
    fn test_view_window_dates_week() {
        let d = SimpleDate { year: 2026, month: 12, day: 19 }; // 土曜日
        let (start, end) = view_window_dates("week", &d);
        assert_eq!(start, SimpleDate { year: 2026, month: 12, day: 14 }); // 月曜日
        assert_eq!(end, SimpleDate { year: 2026, month: 12, day: 21 }); // +7日
    }

    #[test]
    fn test_view_window_dates_month() {
        let d = SimpleDate { year: 2026, month: 12, day: 19 };
        let (start, end) = view_window_dates("month", &d);
        // 2026-12-01 は火曜日、その週の月曜日は 2026-11-30
        assert_eq!(start, SimpleDate { year: 2026, month: 11, day: 30 });
        assert_eq!(end, SimpleDate { year: 2027, month: 1, day: 11 }); // +42日
    }

    #[test]
    fn test_add_months() {
        assert_eq!(add_months(2026, 12, 1), (2027, 1));
        assert_eq!(add_months(2026, 1, -1), (2025, 12));
        assert_eq!(add_months(2026, 3, 12), (2027, 3));
    }

    #[test]
    fn test_clamp_month_day() {
        assert!(clamp_month_day(2026, 2, 30).is_none()); // 2月30日は無効
        assert_eq!(
            clamp_month_day(2026, 2, 28),
            Some(SimpleDate { year: 2026, month: 2, day: 28 })
        );
        assert_eq!(
            clamp_month_day(2026, 2, 1),
            Some(SimpleDate { year: 2026, month: 2, day: 1 })
        );
    }

    #[test]
    fn test_monthly_weekday_date() {
        // 2026-12 の第3火曜日（2026-12-15）
        assert_eq!(
            monthly_weekday_date(2026, 12, "3TU"),
            Some(SimpleDate { year: 2026, month: 12, day: 15 })
        );
        // 2026-12 の最終金曜日（-1FR）= 2026-12-25
        assert_eq!(
            monthly_weekday_date(2026, 12, "-1FR"),
            Some(SimpleDate { year: 2026, month: 12, day: 25 })
        );
        // 第5週が存在しない月（例：2026-02 は第5月曜日なし）
        assert_eq!(monthly_weekday_date(2026, 2, "5MO"), None);
        // 不正フォーマット・短すぎる・マルチバイト境界安全
        assert_eq!(monthly_weekday_date(2026, 12, "3:TU"), None);
        assert_eq!(monthly_weekday_date(2026, 12, ""), None);
        assert_eq!(monthly_weekday_date(2026, 12, "あ"), None);
    }

    #[test]
    fn test_generate_series_instances_daily_and_monthly() {
        let spec = RecurrenceSpecInput {
            freq: "daily".to_string(),
            interval: 1,
            by_weekday: None,
            by_month_day: None,
            until_at: None,
            count: Some(3),
            event_start_utc: "2026-12-19T01:00:00+00:00".to_string(),
            event_end_utc: "2026-12-19T02:00:00+00:00".to_string(),
            range_start_utc: "2026-12-19T00:00:00+00:00".to_string(),
            range_end_utc: "2026-12-25T00:00:00+00:00".to_string(),
            tz_offset_seconds: 9 * 3600,
        };
        let slots = generate_series_instances(&spec);
        assert_eq!(slots.len(), 3);
        assert_eq!(slots[0].generated_start_iso, "2026-12-19T01:00:00+00:00");
        assert_eq!(slots[2].generated_start_iso, "2026-12-21T01:00:00+00:00");

        // 閏年2月末 (2024-02-29) 毎年
        let leap_spec = RecurrenceSpecInput {
            freq: "yearly".to_string(),
            interval: 1,
            by_weekday: None,
            by_month_day: Some("29".to_string()),
            until_at: None,
            count: Some(2),
            event_start_utc: "2024-02-29T00:00:00+00:00".to_string(),
            event_end_utc: "2024-02-29T01:00:00+00:00".to_string(),
            range_start_utc: "2024-01-01T00:00:00+00:00".to_string(),
            range_end_utc: "2029-01-01T00:00:00+00:00".to_string(),
            tz_offset_seconds: 9 * 3600,
        };
        let leap_slots = generate_series_instances(&leap_spec);
        assert_eq!(leap_slots.len(), 2);
        assert_eq!(leap_slots[0].generated_start_iso, "2024-02-29T00:00:00+00:00");
        assert_eq!(leap_slots[1].generated_start_iso, "2028-02-29T00:00:00+00:00");
    }
}
