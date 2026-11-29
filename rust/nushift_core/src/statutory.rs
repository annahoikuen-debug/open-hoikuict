use serde::{Deserialize, Serialize};

pub const STATUTORY_DAILY_WORK_HOURS: i64 = 8;
pub const STATUTORY_MAX_DAILY_WORK_HOURS: f64 = 10.0;
pub const STATUTORY_OVERTIME_MULTIPLIER: f64 = 1.25;

/// 労働基準法第34条に基づく必要休憩分数。
pub fn required_break_minutes(work_minutes: i64) -> i64 {
    if work_minutes > 8 * 60 {
        60
    } else if work_minutes > 6 * 60 {
        45
    } else {
        0
    }
}

#[derive(Debug, Deserialize)]
pub struct ValidateStaffDayInput {
    #[serde(default)]
    pub work_minutes: i64,
    #[serde(default)]
    pub break_minutes: i64,
    #[serde(default = "default_daily_hours")]
    pub daily_hours: f64,
    #[serde(default)]
    pub overtime_allowed: bool,
    #[serde(default)]
    pub has_36_agreement: bool,
    #[serde(default)]
    pub consecutive_work_days: i64,
    #[serde(default)]
    pub max_consecutive_days: i64,
    #[serde(default)]
    pub staff_id: String,
}

fn default_daily_hours() -> f64 {
    8.0
}

#[derive(Debug, Serialize)]
pub struct StaffDayIssue {
    pub level: String,
    pub code: String,
    pub message: String,
    pub staff_id: String,
}

#[derive(Debug, Serialize)]
pub struct ValidateStaffDayOutput {
    pub ok: bool,
    pub issues: Vec<StaffDayIssue>,
}

pub fn validate_staff_day(input: &ValidateStaffDayInput) -> ValidateStaffDayOutput {
    let mut issues = Vec::new();

    let req_break = required_break_minutes(input.work_minutes);
    if input.work_minutes > 0 && input.break_minutes < req_break {
        issues.push(StaffDayIssue {
            level: "error".to_string(),
            code: "STATUTORY_BREAK_SHORTAGE".to_string(),
            message: format!(
                "実働{}分に対して休憩{}分が不足しています（法定必要休憩: {}分）。",
                input.work_minutes, input.break_minutes, req_break
            ),
            staff_id: input.staff_id.clone(),
        });
    }

    let base = (input.daily_hours * 60.0).round() as i64;
    let cap = if !input.overtime_allowed || !input.has_36_agreement {
        base.min(STATUTORY_DAILY_WORK_HOURS * 60)
    } else {
        let legal_cap = (STATUTORY_MAX_DAILY_WORK_HOURS * 60.0) as i64;
        let scaled = ((base as f64) * STATUTORY_OVERTIME_MULTIPLIER).round() as i64;
        scaled.min(legal_cap)
    };

    if input.work_minutes > cap {
        issues.push(StaffDayIssue {
            level: "error".to_string(),
            code: "DAILY_CAP_EXCEEDED".to_string(),
            message: format!(
                "1日の勤務上限（{}分）を{}分超過しています。",
                cap,
                input.work_minutes - cap
            ),
            staff_id: input.staff_id.clone(),
        });
    }

    if input.max_consecutive_days > 0 && input.consecutive_work_days > input.max_consecutive_days {
        issues.push(StaffDayIssue {
            level: "warning".to_string(),
            code: "MAX_CONSECUTIVE_DAYS".to_string(),
            message: format!(
                "連続勤務{}日が上限（{}日）を超えています。",
                input.consecutive_work_days, input.max_consecutive_days
            ),
            staff_id: input.staff_id.clone(),
        });
    }

    let ok = !issues.iter().any(|i| i.level == "error");
    ValidateStaffDayOutput { ok, issues }
}
