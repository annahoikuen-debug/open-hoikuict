use crate::primitives::SimpleDate;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use serde::{Deserialize, Serialize};

// ============================================================================
// 登降園・月次出席・登園可否（発熱/感染症）・午睡・健康判定の Rust 集約
// Phase R3: R3-01 on_roll / fee_locked / R3-02 evaluate_monthly_attendance_rows
// ============================================================================

/// 曜日ラベル（月曜=0 … 日曜=6）。Python 側 `"月火水木金土日"[day.weekday()]` と等価。
const WEEKDAY_LABELS_JA: [&str; 7] = ["月", "火", "水", "木", "金", "土", "日"];

/// "YYYY-MM-DD" 形式の日付文字列が妥当かを簡易検証し、(year, month, day) を返す。
fn parse_ymd_simple(raw: &str) -> Option<(i32, u32, u32)> {
    let parts: Vec<&str> = raw.split('-').collect();
    if parts.len() != 3 {
        return None;
    }
    let y = parts[0].parse::<i32>().ok()?;
    let m = parts[1].parse::<u32>().ok()?;
    let d = parts[2].parse::<u32>().ok()?;
    if m < 1 || m > 12 || d < 1 || d > 31 {
        return None;
    }
    Some((y, m, d))
}

/// 2 つの "YYYY-MM-DD" 日付文字列を比較 (a <= b)。
fn date_le(a: &str, b: &str) -> Option<bool> {
    let (ay, am, ad) = parse_ymd_simple(a)?;
    let (by, bm, bd) = parse_ymd_simple(b)?;
    Some((ay, am, ad) <= (by, bm, bd))
}

/// 2 つの "YYYY-MM-DD" 日付文字列を比較 (a < b)。
fn date_lt(a: &str, b: &str) -> Option<bool> {
    let (ay, am, ad) = parse_ymd_simple(a)?;
    let (by, bm, bd) = parse_ymd_simple(b)?;
    Some((ay, am, ad) < (by, bm, bd))
}

/// on_roll: 子どもが指定日に在籍しているかを判定
/// Python 側 attendance_monthly_service.on_roll と等価
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct OnRollInput {
    pub enrollment_date: Option<String>,
    pub withdrawal_date: Option<String>,
    pub status: String,
    pub day: String,
}

#[derive(Serialize)]
pub struct OnRollOutput {
    pub on_roll: bool,
}

/// fee_locked: 延長保育料金がロック済みかを判定
/// Python 側 attendance_monthly_service.fee_locked と等価
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct FeeLockedInput {
    pub billing_charge_line_id: Option<i64>,
    pub status: String,
}

#[derive(Serialize)]
pub struct FeeLockedOutput {
    pub fee_locked: bool,
}

pub fn on_roll(input: &OnRollInput) -> OnRollOutput {
    // day の妥当性チェック
    if date_lt(&input.day, "0001-01-01").is_none() {
        return OnRollOutput { on_roll: false };
    }

    // enrollment_date 以前は在籍なし
    if let Some(ed) = &input.enrollment_date {
        if let Some(lt) = date_lt(&input.day, ed) {
            if lt {
                return OnRollOutput { on_roll: false };
            }
        } else {
            return OnRollOutput { on_roll: false };
        }
    }

    // withdrawal_date がある場合、その日まで在籍
    if let Some(wd) = &input.withdrawal_date {
        if let Some(le) = date_le(&input.day, wd) {
            return OnRollOutput { on_roll: le };
        } else {
            return OnRollOutput { on_roll: false };
        }
    }

    // それ以外は status == "enrolled" で在籍
    OnRollOutput {
        on_roll: input.status == "enrolled",
    }
}

pub fn fee_locked(input: &FeeLockedInput) -> FeeLockedOutput {
    let locked = input.billing_charge_line_id.is_some() || input.status != "draft";
    FeeLockedOutput { fee_locked: locked }
}

// ============================================================================
// R3-02: evaluate_monthly_attendance_rows
// 日次ステータス (present/absent/missing/unknown/locked/allowed) の一括評価
// ============================================================================

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct DailyAttendanceInput {
    pub date: String,
    pub enrollment_date: Option<String>,
    pub withdrawal_date: Option<String>,
    pub status: String,
    pub verification_status: Option<String>, // "present" | absent 系 | None
    pub contact_is_absent: bool,
    pub arrival: Option<String>, // "HH:MM" または None
    pub departure: Option<String>, // "HH:MM" または None
    pub billing_charge_line_id: Option<i64>,
    pub charge_status: String, // "draft" | "confirmed" | ...
    pub today: String,
}

#[derive(Serialize)]
pub struct DailyAttendanceOutput {
    pub date: String,
    pub weekday: String,
    pub on_roll: bool,
    pub present: bool,
    pub absent: bool,
    pub missing: bool,
    pub unknown: bool,
    pub locked: bool,
    pub allowed: bool,
    pub future: bool,
}

pub fn evaluate_daily_attendance(input: &DailyAttendanceInput) -> DailyAttendanceOutput {
    let day = input.date.clone();
    let today = input.today.clone();

    // on_roll 判定
    let on_roll_input = OnRollInput {
        enrollment_date: input.enrollment_date.clone(),
        withdrawal_date: input.withdrawal_date.clone(),
        status: input.status.clone(),
        day: day.clone(),
    };
    let on_roll_result = on_roll(&on_roll_input);
    let on_roll = on_roll_result.on_roll;

    // future: 今日より未来
    let future = date_lt(&today, &day).unwrap_or(false);

    // present: verification が present
    let present = input.verification_status.as_deref() == Some("present");

    // absent: verification が欠席系（private_absent / sick_absent）または contact が absent_contact
    // Python 側 AttendanceVerificationStatus.is_absent と等価
    let absent = matches!(
        input.verification_status.as_deref(),
        Some("private_absent") | Some("sick_absent")
    ) || input.contact_is_absent;

    // missing: (present or arrival or departure) and (not arrival or not departure)
    let has_arrival = input.arrival.is_some();
    let has_departure = input.departure.is_some();
    let missing = (present || has_arrival || has_departure) && (!has_arrival || !has_departure);

    // unknown: not (arrival or departure or present or absent) and on_roll
    let unknown = !(has_arrival || has_departure || present || absent) && on_roll;

    // locked: fee_locked
    let locked_input = FeeLockedInput {
        billing_charge_line_id: input.billing_charge_line_id,
        status: input.charge_status.clone(),
    };
    let locked = fee_locked(&locked_input).fee_locked;

    // allowed: on_roll and day <= today
    let allowed = on_roll && !future;

    // 曜日: SimpleDate::parse_ymd で厳密に検証してから weekday_mon0()
    // （Python date.weekday() 等価）で算出する。不正な日付文字列でも
    // 未検証スライスでパニックせず "?" を返す。
    let weekday = match SimpleDate::parse_ymd(&day) {
        Ok(parsed) => WEEKDAY_LABELS_JA[parsed.weekday_mon0() as usize].to_string(),
        Err(_) => "?".to_string(),
    };

    DailyAttendanceOutput {
        date: day,
        weekday,
        on_roll,
        present,
        absent,
        missing,
        unknown,
        locked,
        allowed,
        future,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct MonthlyAttendanceInput {
    pub rows: Vec<DailyAttendanceInput>,
}

#[derive(Serialize)]
pub struct MonthlyAttendanceRowOutput {
    pub date: String,
    pub weekday: String,
    pub on_roll: bool,
    pub present: bool,
    pub absent: bool,
    pub missing: bool,
    pub unknown: bool,
    pub locked: bool,
    pub allowed: bool,
    pub future: bool,
}

#[derive(Serialize)]
pub struct MonthlyAttendanceOutput {
    pub rows: Vec<MonthlyAttendanceRowOutput>,
}

pub fn evaluate_monthly_attendance_rows(input: &MonthlyAttendanceInput) -> MonthlyAttendanceOutput {
    let rows: Vec<MonthlyAttendanceRowOutput> = input
        .rows
        .iter()
        .map(|r| {
            let daily = evaluate_daily_attendance(r);
            MonthlyAttendanceRowOutput {
                date: daily.date,
                weekday: daily.weekday,
                on_roll: daily.on_roll,
                present: daily.present,
                absent: daily.absent,
                missing: daily.missing,
                unknown: daily.unknown,
                locked: daily.locked,
                allowed: daily.allowed,
                future: daily.future,
            }
        })
        .collect();
    MonthlyAttendanceOutput { rows }
}

// ============================================================================
// PyO3 公開関数
// ============================================================================

#[pyfunction]
pub fn attendance_on_roll_json(payload_json: &str) -> PyResult<String> {
    let input: OnRollInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(format!("invalid on_roll payload: {}", e)))?;
    let output = on_roll(&input);
    serde_json::to_string(&output)
        .map_err(|e| PyValueError::new_err(format!("serialize on_roll output: {}", e)))
}

#[pyfunction]
pub fn attendance_fee_locked_json(payload_json: &str) -> PyResult<String> {
    let input: FeeLockedInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(format!("invalid fee_locked payload: {}", e)))?;
    let output = fee_locked(&input);
    serde_json::to_string(&output)
        .map_err(|e| PyValueError::new_err(format!("serialize fee_locked output: {}", e)))
}

#[pyfunction]
pub fn attendance_evaluate_monthly_rows_json(payload_json: &str) -> PyResult<String> {
    let input: MonthlyAttendanceInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(format!("invalid monthly attendance payload: {}", e)))?;
    let output = evaluate_monthly_attendance_rows(&input);
    serde_json::to_string(&output)
        .map_err(|e| PyValueError::new_err(format!("serialize monthly attendance output: {}", e)))
}

// ============================================================================
// アラーム理由抽出（build_alarm_reasons 対応）
// ============================================================================

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AlarmReasonsInput {
    pub record_check_in_at: Option<String>,
    pub entry_contact_type: Option<String>,
    pub verification_status: Option<String>,
    pub confirmation_action: Option<String>,
    pub confirmation_status: Option<String>,
}

#[derive(Serialize)]
pub struct AlarmReasonsOutput {
    pub reasons: Vec<String>,
}

pub fn build_alarm_reasons(input: &AlarmReasonsInput) -> AlarmReasonsOutput {
    let verification_status = match &input.verification_status {
        Some(s) => s.clone(),
        None => return AlarmReasonsOutput { reasons: vec![] },
    };

    if verification_status == "unknown" {
        return AlarmReasonsOutput { reasons: vec![] };
    }

    let visually_present = verification_status == "present";
    let visually_absent = matches!(verification_status.as_str(), "private_absent" | "sick_absent");

    let mut reasons: Vec<String> = Vec::new();

    // punched_but_not_present: 打刻があり欠席扱い
    if input.record_check_in_at.is_some() && visually_absent {
        reasons.push("punched_but_not_present".to_string());
    }

    // has_absence_contact: 欠席連絡あり
    let has_absence_contact = if let Some(contact_type) = &input.entry_contact_type {
        matches!(contact_type.as_str(), "absent_private" | "absent_sick")
    } else {
        input.confirmation_action.as_deref() == Some("received")
    };

    if has_absence_contact && visually_present {
        reasons.push("absence_contact_but_present".to_string());
    }

    // contact_received: 連絡受理済みでステータス一致
    let contact_received = input.confirmation_action.as_deref() == Some("received")
        && input.confirmation_status.as_deref() == Some(&verification_status);

    // no_contact_and_not_present: 連絡なし・欠席扱い・未受理
    if input.entry_contact_type.is_none() && visually_absent && !contact_received {
        reasons.push("no_contact_and_not_present".to_string());
    }

    AlarmReasonsOutput { reasons }
}

#[pyfunction]
pub fn attendance_build_alarm_reasons_json(payload_json: &str) -> PyResult<String> {
    let input: AlarmReasonsInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(format!("invalid alarm reasons payload: {}", e)))?;
    let output = build_alarm_reasons(&input);
    serde_json::to_string(&output)
        .map_err(|e| PyValueError::new_err(format!("serialize alarm reasons output: {}", e)))
}

// ============================================================================
// R3-25: validate_qr_punch_eligibility
// QR打刻資格判定（保護者QRによる登降園打刻の可否）
// Python 側 guardian_qr_service.execute_sibling_qr_punch の前提チェックと等価
// ============================================================================

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ValidateQRPunchEligibilityInput {
    pub action: String, // "check_in" | "check_out"
    pub enrollment_date: Option<String>,
    pub withdrawal_date: Option<String>,
    pub status: String,
    pub target_date: String,
    pub today: String,
    pub check_in_at: Option<String>,
    pub check_out_at: Option<String>,
}

#[derive(Serialize)]
pub struct ValidateQRPunchEligibilityOutput {
    pub eligible: bool,
    pub reason: Option<String>,
}

pub fn validate_qr_punch_eligibility(input: &ValidateQRPunchEligibilityInput) -> ValidateQRPunchEligibilityOutput {
    // アクションの妥当性
    if input.action != "check_in" && input.action != "check_out" {
        return ValidateQRPunchEligibilityOutput {
            eligible: false,
            reason: Some(format!("invalid action: {}", input.action)),
        };
    }

    // 対象日の妥当性
    if parse_ymd_simple(&input.target_date).is_none() {
        return ValidateQRPunchEligibilityOutput {
            eligible: false,
            reason: Some("invalid target_date".to_string()),
        };
    }

    // 今日より未来は打刻不可
    if let Some(lt) = date_lt(&input.today, &input.target_date) {
        if lt {
            return ValidateQRPunchEligibilityOutput {
                eligible: false,
                reason: Some("future date is not allowed".to_string()),
            };
        }
    } else {
        return ValidateQRPunchEligibilityOutput {
            eligible: false,
            reason: Some("invalid today date".to_string()),
        };
    }

    // 在籍判定（on_roll と同等ロジック）
    if let Some(ed) = &input.enrollment_date {
        if let Some(lt) = date_lt(&input.target_date, ed) {
            if lt {
                return ValidateQRPunchEligibilityOutput {
                    eligible: false,
                    reason: Some("before enrollment date".to_string()),
                };
            }
        } else {
            return ValidateQRPunchEligibilityOutput {
                eligible: false,
                reason: Some("invalid enrollment date".to_string()),
            };
        }
    }

    if let Some(wd) = &input.withdrawal_date {
        if let Some(le) = date_le(&input.target_date, wd) {
            if !le {
                return ValidateQRPunchEligibilityOutput {
                    eligible: false,
                    reason: Some("after withdrawal date".to_string()),
                };
            }
        } else {
            return ValidateQRPunchEligibilityOutput {
                eligible: false,
                reason: Some("invalid withdrawal date".to_string()),
            };
        }
    }

    if input.status != "enrolled" {
        return ValidateQRPunchEligibilityOutput {
            eligible: false,
            reason: Some(format!("not enrolled: status={}", input.status)),
        };
    }

    // アクション別の打刻状態チェック
    match input.action.as_str() {
        "check_in" => {
            if input.check_in_at.is_some() {
                return ValidateQRPunchEligibilityOutput {
                    eligible: false,
                    reason: Some("already checked in".to_string()),
                };
            }
        }
        "check_out" => {
            if input.check_in_at.is_none() {
                return ValidateQRPunchEligibilityOutput {
                    eligible: false,
                    reason: Some("not checked in yet".to_string()),
                };
            }
            if input.check_out_at.is_some() {
                return ValidateQRPunchEligibilityOutput {
                    eligible: false,
                    reason: Some("already checked out".to_string()),
                };
            }
        }
        _ => {}
    }

    ValidateQRPunchEligibilityOutput {
        eligible: true,
        reason: None,
    }
}

#[pyfunction]
pub fn attendance_validate_qr_punch_eligibility_json(payload_json: &str) -> PyResult<String> {
    let input: ValidateQRPunchEligibilityInput = serde_json::from_str(payload_json)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: invalid JSON: {}", e)))?;
    let output = validate_qr_punch_eligibility(&input);
    serde_json::to_string(&output).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: serialize error: {}", e))
    })
}

// ============================================================================
// 単体テスト
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_on_roll_input() -> OnRollInput {
        OnRollInput {
            enrollment_date: Some("2024-04-01".to_string()),
            withdrawal_date: None,
            status: "enrolled".to_string(),
            day: "2024-06-15".to_string(),
        }
    }

    #[test]
    fn on_roll_enrolled_within_period() {
        let input = valid_on_roll_input();
        let output = on_roll(&input);
        assert!(output.on_roll);
    }

    #[test]
    fn on_roll_before_enrollment() {
        let mut input = valid_on_roll_input();
        input.day = "2024-03-31".to_string();
        let output = on_roll(&input);
        assert!(!output.on_roll);
    }

    #[test]
    fn on_roll_withdrawn_before_withdrawal_date() {
        let mut input = valid_on_roll_input();
        input.withdrawal_date = Some("2024-07-31".to_string());
        input.day = "2024-06-15".to_string();
        let output = on_roll(&input);
        assert!(output.on_roll);
    }

    #[test]
    fn on_roll_withdrawn_after_withdrawal_date() {
        let mut input = valid_on_roll_input();
        input.withdrawal_date = Some("2024-06-15".to_string());
        input.day = "2024-06-16".to_string();
        let output = on_roll(&input);
        assert!(!output.on_roll);
    }

    #[test]
    fn on_roll_withdrawn_on_withdrawal_date() {
        let mut input = valid_on_roll_input();
        input.withdrawal_date = Some("2024-06-15".to_string());
        input.day = "2024-06-15".to_string();
        let output = on_roll(&input);
        assert!(output.on_roll);
    }

    #[test]
    fn on_roll_not_enrolled_status() {
        let mut input = valid_on_roll_input();
        input.status = "withdrawn".to_string();
        let output = on_roll(&input);
        assert!(!output.on_roll);
    }

    #[test]
    fn on_roll_invalid_date() {
        let mut input = valid_on_roll_input();
        input.day = "not-a-date".to_string();
        let output = on_roll(&input);
        assert!(!output.on_roll);
    }

    fn valid_fee_locked_input() -> FeeLockedInput {
        FeeLockedInput {
            billing_charge_line_id: None,
            status: "draft".to_string(),
        }
    }

    #[test]
    fn fee_locked_draft_no_line_id() {
        let input = valid_fee_locked_input();
        let output = fee_locked(&input);
        assert!(!output.fee_locked);
    }

    #[test]
    fn fee_locked_has_line_id() {
        let mut input = valid_fee_locked_input();
        input.billing_charge_line_id = Some(123);
        let output = fee_locked(&input);
        assert!(output.fee_locked);
    }

    #[test]
    fn fee_locked_non_draft_status() {
        let mut input = valid_fee_locked_input();
        input.status = "confirmed".to_string();
        let output = fee_locked(&input);
        assert!(output.fee_locked);
    }

    // --- evaluate_daily_attendance / evaluate_monthly_attendance_rows テスト ---

    fn daily_input(
        date: &str,
        enrollment_date: Option<&str>,
        withdrawal_date: Option<&str>,
        status: &str,
        verification_status: Option<&str>,
        contact_is_absent: bool,
        arrival: Option<&str>,
        departure: Option<&str>,
        billing_charge_line_id: Option<i64>,
        charge_status: &str,
        today: &str,
    ) -> DailyAttendanceInput {
        DailyAttendanceInput {
            date: date.to_string(),
            enrollment_date: enrollment_date.map(|s| s.to_string()),
            withdrawal_date: withdrawal_date.map(|s| s.to_string()),
            status: status.to_string(),
            verification_status: verification_status.map(|s| s.to_string()),
            contact_is_absent,
            arrival: arrival.map(|s| s.to_string()),
            departure: departure.map(|s| s.to_string()),
            billing_charge_line_id,
            charge_status: charge_status.to_string(),
            today: today.to_string(),
        }
    }

    #[test]
    fn daily_present_when_verification_present() {
        let input = daily_input(
            "2024-06-15",
            Some("2024-04-01"),
            None,
            "enrolled",
            Some("present"),
            false,
            Some("09:00"),
            Some("17:00"),
            None,
            "draft",
            "2024-06-15",
        );
        let output = evaluate_daily_attendance(&input);
        assert!(output.present);
        assert!(output.on_roll);
        assert!(!output.absent);
        assert!(!output.missing);
        assert!(!output.unknown);
        assert!(!output.locked);
        assert!(output.allowed);
        assert!(!output.future);
    }

    #[test]
    fn daily_weekday_matches_python_weekday() {
        // 2026-04-01 は水曜（Python date(2026,4,1).weekday() == 2）
        let input = daily_input(
            "2026-04-01",
            Some("2024-04-01"),
            None,
            "enrolled",
            Some("present"),
            false,
            Some("09:00"),
            Some("17:00"),
            None,
            "draft",
            "2026-04-01",
        );
        let output = evaluate_daily_attendance(&input);
        assert_eq!(output.weekday, "水");
        // 2026-04-05 は日曜（weekday_mon0() == 6）
        let input_sun = daily_input(
            "2026-04-05",
            Some("2024-04-01"),
            None,
            "enrolled",
            None,
            false,
            None,
            None,
            None,
            "draft",
            "2026-04-05",
        );
        let output_sun = evaluate_daily_attendance(&input_sun);
        assert_eq!(output_sun.weekday, "日");
        // 2026-04-06 は月曜（weekday_mon0() == 0）
        let input_mon = daily_input(
            "2026-04-06",
            Some("2024-04-01"),
            None,
            "enrolled",
            None,
            false,
            None,
            None,
            None,
            "draft",
            "2026-04-06",
        );
        let output_mon = evaluate_daily_attendance(&input_mon);
        assert_eq!(output_mon.weekday, "月");
    }

    #[test]
    fn daily_invalid_date_yields_question_weekday_no_panic() {
        // 未検証スライスだった頃にパニックしていたケース（短い日付文字列）
        for bad in ["", "2024", "2024-06", "not-a-date", "2024-06-31"] {
            let input = daily_input(
                bad,
                None,
                None,
                "enrolled",
                None,
                false,
                None,
                None,
                None,
                "draft",
                "2024-06-15",
            );
            let output = evaluate_daily_attendance(&input);
            assert_eq!(output.weekday, "?", "date={bad}");
        }
    }

    #[test]
    fn daily_absent_status_names_match_python_enum() {
        // Python 側 AttendanceVerificationStatus.is_absent と同一の値のみ欠席扱い
        for status in ["private_absent", "sick_absent"] {
            let input = daily_input(
                "2024-06-15",
                Some("2024-04-01"),
                None,
                "enrolled",
                Some(status),
                false,
                None,
                None,
                None,
                "draft",
                "2024-06-15",
            );
            let output = evaluate_daily_attendance(&input);
            assert!(output.absent, "status={status} should be absent");
        }
        // 存在しない旧ステータス名は欠席扱いにしない
        for status in ["absent", "sick", "bereavement", "other"] {
            let input = daily_input(
                "2024-06-15",
                Some("2024-04-01"),
                None,
                "enrolled",
                Some(status),
                false,
                None,
                None,
                None,
                "draft",
                "2024-06-15",
            );
            let output = evaluate_daily_attendance(&input);
            assert!(!output.absent, "status={status} must not be absent");
        }
    }

    #[test]
    fn daily_absent_when_contact_absent() {
        let input = daily_input(
            "2024-06-15",
            Some("2024-04-01"),
            None,
            "enrolled",
            None,
            true,
            None,
            None,
            None,
            "draft",
            "2024-06-15",
        );
        let output = evaluate_daily_attendance(&input);
        assert!(output.absent);
        assert!(output.on_roll);
        assert!(!output.present);
    }

    #[test]
    fn daily_missing_when_arrival_only() {
        let input = daily_input(
            "2024-06-15",
            Some("2024-04-01"),
            None,
            "enrolled",
            None,
            false,
            Some("09:00"),
            None,
            None,
            "draft",
            "2024-06-15",
        );
        let output = evaluate_daily_attendance(&input);
        assert!(output.missing);
        assert!(!output.unknown);
    }

    #[test]
    fn daily_unknown_when_no_records_and_on_roll() {
        let input = daily_input(
            "2024-06-15",
            Some("2024-04-01"),
            None,
            "enrolled",
            None,
            false,
            None,
            None,
            None,
            "draft",
            "2024-06-15",
        );
        let output = evaluate_daily_attendance(&input);
        assert!(output.unknown);
        assert!(!output.absent);
        assert!(!output.present);
    }

    #[test]
    fn daily_future_when_day_after_today() {
        let input = daily_input(
            "2024-06-30",
            Some("2024-04-01"),
            None,
            "enrolled",
            None,
            false,
            None,
            None,
            None,
            "draft",
            "2024-06-15",
        );
        let output = evaluate_daily_attendance(&input);
        assert!(output.future);
        assert!(!output.allowed);
    }

    #[test]
    fn daily_locked_when_confirmed_charge() {
        let input = daily_input(
            "2024-06-15",
            Some("2024-04-01"),
            None,
            "enrolled",
            None,
            false,
            None,
            None,
            None,
            "confirmed",
            "2024-06-15",
        );
        let output = evaluate_daily_attendance(&input);
        assert!(output.locked);
    }

    #[test]
    fn monthly_rows_multiple_days() {
        let input = MonthlyAttendanceInput {
            rows: vec![
                daily_input(
                    "2024-06-15", Some("2024-04-01"), None, "enrolled",
                    Some("present"), false, Some("09:00"), Some("17:00"),
                    None, "draft", "2024-06-15",
                ),
                daily_input(
                    "2024-06-16", Some("2024-04-01"), None, "enrolled",
                    None, true, None, None, None, "draft", "2024-06-15",
                ),
            ],
        };
        let output = evaluate_monthly_attendance_rows(&input);
        assert_eq!(output.rows.len(), 2);
        assert!(output.rows[0].present);
        assert!(output.rows[1].absent);
    }

    #[test]
    fn alarm_unknown_verification_returns_empty() {
        let input = AlarmReasonsInput {
            record_check_in_at: Some("09:00".to_string()),
            entry_contact_type: None,
            verification_status: Some("unknown".to_string()),
            confirmation_action: None,
            confirmation_status: None,
        };
        let output = build_alarm_reasons(&input);
        assert!(output.reasons.is_empty());
    }

    #[test]
    fn alarm_no_verification_returns_empty() {
        let input = AlarmReasonsInput {
            record_check_in_at: None,
            entry_contact_type: None,
            verification_status: None,
            confirmation_action: None,
            confirmation_status: None,
        };
        let output = build_alarm_reasons(&input);
        assert!(output.reasons.is_empty());
    }

    #[test]
    fn alarm_punched_but_not_present() {
        let input = AlarmReasonsInput {
            record_check_in_at: Some("09:00".to_string()),
            entry_contact_type: None,
            verification_status: Some("sick_absent".to_string()),
            confirmation_action: None,
            confirmation_status: None,
        };
        let output = build_alarm_reasons(&input);
        // entry_contact_type=None → entry=None とみなし、contact_received も false なので
        // no_contact_and_not_present も追加される（Python 側と同等）
        assert_eq!(
            output.reasons,
            vec!["punched_but_not_present", "no_contact_and_not_present"]
        );
    }

    #[test]
    fn alarm_absence_contact_but_present() {
        let input = AlarmReasonsInput {
            record_check_in_at: None,
            entry_contact_type: Some("absent_private".to_string()),
            verification_status: Some("present".to_string()),
            confirmation_action: None,
            confirmation_status: None,
        };
        let output = build_alarm_reasons(&input);
        assert_eq!(output.reasons, vec!["absence_contact_but_present"]);
    }

    #[test]
    fn alarm_no_contact_and_not_present() {
        let input = AlarmReasonsInput {
            record_check_in_at: None,
            entry_contact_type: None,
            verification_status: Some("private_absent".to_string()),
            confirmation_action: Some("received".to_string()),
            confirmation_status: Some("present".to_string()),
        };
        let output = build_alarm_reasons(&input);
        assert_eq!(output.reasons, vec!["no_contact_and_not_present"]);
    }

    #[test]
    fn alarm_contact_received_no_reasons() {
        let input = AlarmReasonsInput {
            record_check_in_at: None,
            entry_contact_type: Some("absent_private".to_string()),
            verification_status: Some("present".to_string()),
            confirmation_action: Some("received".to_string()),
            confirmation_status: Some("present".to_string()),
        };
        let output = build_alarm_reasons(&input);
        // entry_contact_type があるため has_absence_contact=true で、
        // confirmation が受理済みかつステータス一致 → contact_received=true
        // absence_contact_but_present は発生する（Python 側と同等）
        assert_eq!(output.reasons, vec!["absence_contact_but_present"]);
    }

    // --- validate_qr_punch_eligibility テスト ---

    fn qr_input(
        action: &str,
        enrollment_date: Option<&str>,
        withdrawal_date: Option<&str>,
        status: &str,
        target_date: &str,
        today: &str,
        check_in_at: Option<&str>,
        check_out_at: Option<&str>,
    ) -> ValidateQRPunchEligibilityInput {
        ValidateQRPunchEligibilityInput {
            action: action.to_string(),
            enrollment_date: enrollment_date.map(|s| s.to_string()),
            withdrawal_date: withdrawal_date.map(|s| s.to_string()),
            status: status.to_string(),
            target_date: target_date.to_string(),
            today: today.to_string(),
            check_in_at: check_in_at.map(|s| s.to_string()),
            check_out_at: check_out_at.map(|s| s.to_string()),
        }
    }

    #[test]
    fn qr_check_in_eligible() {
        let input = qr_input(
            "check_in", Some("2024-04-01"), None, "enrolled", "2024-06-15", "2024-06-15",
            None, None,
        );
        let out = validate_qr_punch_eligibility(&input);
        assert!(out.eligible, "check_in should be eligible: {:?}", out.reason);
        assert!(out.reason.is_none());
    }

    #[test]
    fn qr_check_in_already_checked_in() {
        let input = qr_input(
            "check_in", Some("2024-04-01"), None, "enrolled", "2024-06-15", "2024-06-15",
            Some("09:00"), None,
        );
        let out = validate_qr_punch_eligibility(&input);
        assert!(!out.eligible);
        assert_eq!(out.reason, Some("already checked in".to_string()));
    }

    #[test]
    fn qr_check_out_eligible() {
        let input = qr_input(
            "check_out", Some("2024-04-01"), None, "enrolled", "2024-06-15", "2024-06-15",
            Some("09:00"), None,
        );
        let out = validate_qr_punch_eligibility(&input);
        assert!(out.eligible, "check_out should be eligible: {:?}", out.reason);
        assert!(out.reason.is_none());
    }

    #[test]
    fn qr_check_out_not_checked_in() {
        let input = qr_input(
            "check_out", Some("2024-04-01"), None, "enrolled", "2024-06-15", "2024-06-15",
            None, None,
        );
        let out = validate_qr_punch_eligibility(&input);
        assert!(!out.eligible);
        assert_eq!(out.reason, Some("not checked in yet".to_string()));
    }

    #[test]
    fn qr_check_out_already_checked_out() {
        let input = qr_input(
            "check_out", Some("2024-04-01"), None, "enrolled", "2024-06-15", "2024-06-15",
            Some("09:00"), Some("17:00"),
        );
        let out = validate_qr_punch_eligibility(&input);
        assert!(!out.eligible);
        assert_eq!(out.reason, Some("already checked out".to_string()));
    }

    #[test]
    fn qr_future_date_not_eligible() {
        let input = qr_input(
            "check_in", Some("2024-04-01"), None, "enrolled", "2024-06-30", "2024-06-15",
            None, None,
        );
        let out = validate_qr_punch_eligibility(&input);
        assert!(!out.eligible);
        assert_eq!(out.reason, Some("future date is not allowed".to_string()));
    }

    #[test]
    fn qr_before_enrollment_not_eligible() {
        let input = qr_input(
            "check_in", Some("2024-04-01"), None, "enrolled", "2024-03-31", "2024-04-01",
            None, None,
        );
        let out = validate_qr_punch_eligibility(&input);
        assert!(!out.eligible);
        assert_eq!(out.reason, Some("before enrollment date".to_string()));
    }

    #[test]
    fn qr_after_withdrawal_not_eligible() {
        let input = qr_input(
            "check_in", Some("2024-04-01"), Some("2024-06-15"), "enrolled", "2024-06-16", "2024-06-16",
            None, None,
        );
        let out = validate_qr_punch_eligibility(&input);
        assert!(!out.eligible);
        assert_eq!(out.reason, Some("after withdrawal date".to_string()));
    }

    #[test]
    fn qr_not_enrolled_not_eligible() {
        let input = qr_input(
            "check_in", Some("2024-04-01"), None, "withdrawn", "2024-06-15", "2024-06-15",
            None, None,
        );
        let out = validate_qr_punch_eligibility(&input);
        assert!(!out.eligible);
        assert!(out.reason.is_some());
    }

    #[test]
    fn qr_invalid_action() {
        let input = qr_input(
            "invalid", Some("2024-04-01"), None, "enrolled", "2024-06-15", "2024-06-15",
            None, None,
        );
        let out = validate_qr_punch_eligibility(&input);
        assert!(!out.eligible);
        assert!(out.reason.is_some());
    }
}
