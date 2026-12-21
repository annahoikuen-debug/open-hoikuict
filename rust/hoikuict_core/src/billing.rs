//! 請求計算プリミティブ（billing_calculation_service.py と等価な純粋計算）。
//!
//! Python 側 `billing_calculation_service.py` の純粋計算部を Rust に集約する。
//! 日付はすべて "YYYY-MM-DD" 文字列で受け取る（パース失敗時は Err）。

use crate::primitives::SimpleDate;
use serde::Deserialize;

/// `billing_calculation_service.count_enrolled_days` と等価。
///
/// * `enrollment_date`: 入園日（必須）
/// * `withdrawal_date`: 退園日（None 許可）
/// * `period_start` / `period_end`: 請求対象期間（両端含む）
///
/// Python 側は `max(enrollment_date, period_start)` を起点とし、
/// `withdrawal_date` がある場合は `min(period_end, withdrawal_date)` を終点とする。
/// 終点 < 起点なら 0、それ以外は日数差 + 1 を返す。
pub fn count_enrolled_days(
    enrollment_date: &str,
    withdrawal_date: Option<&str>,
    period_start: &str,
    period_end: &str,
) -> Result<i64, String> {
    let enrollment = SimpleDate::parse_ymd(enrollment_date)?;
    let period_start = SimpleDate::parse_ymd(period_start)?;
    let period_end = SimpleDate::parse_ymd(period_end)?;

    let start = if enrollment > period_start {
        enrollment
    } else {
        period_start
    };

    let mut end = period_end;
    if let Some(wd) = withdrawal_date {
        let withdrawal = SimpleDate::parse_ymd(wd)?;
        if withdrawal < end {
            end = withdrawal;
        }
    }

    if end < start {
        return Ok(0);
    }
    Ok((end.to_ordinal_days() - start.to_ordinal_days()) as i64 + 1)
}

/// 給食費日割り方針（MealFeeProrationPolicy に対応）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MealFeeProrationPolicy {
    None,
    ManualAdjustment,
    DailyByEnrolledDays,
}

/// 四捨五入方針（ProrationRounding に対応）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProrationRoundingKind {
    Round,
    Floor,
    Ceil,
}

/// `calculate_monthly_fixed_meal_fee` の入力。
#[derive(Debug, Deserialize)]
pub struct MealFeeCalcInput {
    pub enrollment_date: String,
    #[serde(default)]
    pub withdrawal_date: Option<String>,
    pub period_start: String,
    pub period_end: String,
    pub monthly_amount: i64,
    pub proration_policy: MealFeeProrationPolicy,
    pub proration_rounding: ProrationRoundingKind,
}

/// ROUND_HALF_UP（0.5 は絶対値が大きい方、つまり 0 から遠い方向へ丸める）を
/// 整数除算ベースで実装する。Python `Decimal.quantize(ROUND_HALF_UP)` と等価。
fn round_half_up_ratio(numerator: i128, denominator: i128) -> Result<i64, String> {
    if denominator == 0 {
        return Err("VALIDATION:分母が0です".to_string());
    }
    let neg = (numerator < 0) != (denominator < 0);
    let n = numerator.unsigned_abs();
    let d = denominator.unsigned_abs();
    // floor(n / d + 0.5) == (2n + d) / (2d)
    let value = ((n * 2 + d) / (d * 2)) as i64;
    Ok(if neg { -value } else { value })
}

/// 按分割り（Python `billing_calculation_service.apply_proration_rounding` と等価）。
fn apply_proration_rounding(numerator: i128, denominator: i128, mode: ProrationRoundingKind) -> Result<i64, String> {
    if denominator == 0 {
        return Err("VALIDATION:分母が0です".to_string());
    }
    match mode {
        ProrationRoundingKind::Round => round_half_up_ratio(numerator, denominator),
        _ => crate::primitives::apply_proration_rounding_ratio(numerator, denominator, mode_str(mode)),
    }
}

fn mode_str(mode: ProrationRoundingKind) -> &'static str {
    match mode {
        ProrationRoundingKind::Round => "round",
        ProrationRoundingKind::Floor => "floor",
        ProrationRoundingKind::Ceil => "ceil",
    }
}

/// `billing_calculation_service.calculate_monthly_fixed_meal_fee` と等価。
pub fn calculate_monthly_fixed_meal_fee(input: &MealFeeCalcInput) -> Result<i64, String> {
    if input.monthly_amount < 0 {
        return Err("VALIDATION:月額固定給食費には monthly_amount が必要です".to_string());
    }
    match input.proration_policy {
        MealFeeProrationPolicy::None => {
            let days = count_enrolled_days(
                &input.enrollment_date,
                input.withdrawal_date.as_deref(),
                &input.period_start,
                &input.period_end,
            )?;
            Ok(if days > 0 { input.monthly_amount } else { 0 })
        }
        MealFeeProrationPolicy::ManualAdjustment => Ok(input.monthly_amount),
        MealFeeProrationPolicy::DailyByEnrolledDays => {
            let period_start = SimpleDate::parse_ymd(&input.period_start)?;
            let period_end = SimpleDate::parse_ymd(&input.period_end)?;
            let total_days = (period_end.to_ordinal_days() - period_start.to_ordinal_days()) + 1;
            if total_days <= 0 {
                return Err("VALIDATION:請求対象期間が不正です".to_string());
            }
            let enrolled_days = count_enrolled_days(
                &input.enrollment_date,
                input.withdrawal_date.as_deref(),
                &input.period_start,
                &input.period_end,
            )?;
            apply_proration_rounding(
                input.monthly_amount as i128 * enrolled_days as i128,
                total_days as i128,
                input.proration_rounding,
            )
        }
    }
}

/// 明細の元種別（BillingChargeSourceType に対応）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChargeSourceType {
    ExtensionAuto,
    MealAuto,
    Manual,
    Adjustment,
    Carryover,
}

impl ChargeSourceType {
    fn allows_negative(&self) -> bool {
        matches!(self, ChargeSourceType::Adjustment | ChargeSourceType::Manual)
    }
}

/// `billing_calculation_service.validate_charge_amount` と等価な検証。
///
/// エラーは Python 側と同一文言（"VALIDATION:" プレフィックス付きで返す）。
pub fn validate_charge_amount(
    source_type: ChargeSourceType,
    amount: i64,
    allow_zero_note: bool,
) -> Result<(), String> {
    if amount == 0 && !allow_zero_note {
        return Err("VALIDATION:0円明細は施設設定で許可された場合のみ登録できます".to_string());
    }
    if amount < 0 && !source_type.allows_negative() {
        return Err("VALIDATION:自動計算明細と繰越明細では負の金額を登録できません".to_string());
    }
    Ok(())
}

/// `billing_calculation_service.recalculate_claim_total` の純粋計算部。
pub fn recalculate_claim_total(line_amounts: &[i64]) -> i64 {
    line_amounts.iter().sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_enrolled_days_full_period() {
        let days = count_enrolled_days("2026-04-01", None, "2026-04-01", "2026-04-30").unwrap();
        assert_eq!(days, 30);
    }

    #[test]
    fn count_enrolled_days_mid_month_enrollment() {
        let days = count_enrolled_days("2026-04-11", None, "2026-04-01", "2026-04-30").unwrap();
        assert_eq!(days, 20);
    }

    #[test]
    fn count_enrolled_days_withdrawal_truncates() {
        let days = count_enrolled_days("2026-04-01", Some("2026-04-10"), "2026-04-01", "2026-04-30").unwrap();
        assert_eq!(days, 10);
    }

    #[test]
    fn count_enrolled_days_withdrawal_outside_period_ignored() {
        // 退園日が期間後なら期間末まで在園
        let days = count_enrolled_days("2026-04-01", Some("2026-05-10"), "2026-04-01", "2026-04-30").unwrap();
        assert_eq!(days, 30);
    }

    #[test]
    fn count_enrolled_days_enrollment_after_period_end() {
        let days = count_enrolled_days("2026-05-01", None, "2026-04-01", "2026-04-30").unwrap();
        assert_eq!(days, 0);
    }

    #[test]
    fn count_enrolled_days_zero_length_period() {
        let days = count_enrolled_days("2026-04-01", None, "2026-04-15", "2026-04-15").unwrap();
        assert_eq!(days, 1);
    }

    #[test]
    fn count_enrolled_days_invalid_date() {
        assert!(count_enrolled_days("bad", None, "2026-04-01", "2026-04-30").is_err());
        assert!(count_enrolled_days("2026-04-01", None, "2026-4-1", "2026-04-30").is_err());
    }

    fn input(policy: MealFeeProrationPolicy, rounding: ProrationRoundingKind, monthly: i64) -> MealFeeCalcInput {
        MealFeeCalcInput {
            enrollment_date: "2026-04-01".to_string(),
            withdrawal_date: None,
            period_start: "2026-04-01".to_string(),
            period_end: "2026-04-30".to_string(),
            monthly_amount: monthly,
            proration_policy: policy,
            proration_rounding: rounding,
        }
    }

    #[test]
    fn meal_fee_none_policy_full_month() {
        let result = calculate_monthly_fixed_meal_fee(&input(MealFeeProrationPolicy::None, ProrationRoundingKind::Round, 5500)).unwrap();
        assert_eq!(result, 5500);
    }

    #[test]
    fn meal_fee_none_policy_not_enrolled() {
        let mut i = input(MealFeeProrationPolicy::None, ProrationRoundingKind::Round, 5500);
        i.enrollment_date = "2026-05-01".to_string();
        assert_eq!(calculate_monthly_fixed_meal_fee(&i).unwrap(), 0);
    }

    #[test]
    fn meal_fee_manual_adjustment() {
        let result = calculate_monthly_fixed_meal_fee(&input(MealFeeProrationPolicy::ManualAdjustment, ProrationRoundingKind::Round, 5500)).unwrap();
        assert_eq!(result, 5500);
    }

    #[test]
    fn meal_fee_daily_round_half_up() {
        // 5500 * 15 / 30 = 2750
        let mut i = input(MealFeeProrationPolicy::DailyByEnrolledDays, ProrationRoundingKind::Round, 5500);
        i.enrollment_date = "2026-04-16".to_string();
        assert_eq!(calculate_monthly_fixed_meal_fee(&i).unwrap(), 2750);
    }

    #[test]
    fn meal_fee_daily_rounds_half_up_not_bankers() {
        // 5500 * 5 / 30 = 916.66... -> floor 916 / round 917
        let mut i = input(MealFeeProrationPolicy::DailyByEnrolledDays, ProrationRoundingKind::Round, 5500);
        i.enrollment_date = "2026-04-26".to_string();
        assert_eq!(calculate_monthly_fixed_meal_fee(&i).unwrap(), 917);

        let mut f = input(MealFeeProrationPolicy::DailyByEnrolledDays, ProrationRoundingKind::Floor, 5500);
        f.enrollment_date = "2026-04-26".to_string();
        assert_eq!(calculate_monthly_fixed_meal_fee(&f).unwrap(), 916);

        let mut c = input(MealFeeProrationPolicy::DailyByEnrolledDays, ProrationRoundingKind::Ceil, 5500);
        c.enrollment_date = "2026-04-26".to_string();
        assert_eq!(calculate_monthly_fixed_meal_fee(&c).unwrap(), 917);
    }

    #[test]
    fn meal_fee_daily_exact_half_rounds_away() {
        // 在園1日 / 総8日: 500 * 1 / 8 = 62.5 -> ROUND_HALF_UP では 63
        let mut i = input(MealFeeProrationPolicy::DailyByEnrolledDays, ProrationRoundingKind::Round, 500);
        i.enrollment_date = "2026-04-08".to_string();
        i.period_start = "2026-04-01".to_string();
        i.period_end = "2026-04-08".to_string();
        assert_eq!(calculate_monthly_fixed_meal_fee(&i).unwrap(), 63);
    }

    #[test]
    fn meal_fee_invalid_period_errors() {
        let mut i = input(MealFeeProrationPolicy::DailyByEnrolledDays, ProrationRoundingKind::Round, 5500);
        i.period_start = "2026-04-30".to_string();
        i.period_end = "2026-04-01".to_string();
        let err = calculate_monthly_fixed_meal_fee(&i).unwrap_err();
        assert!(err.contains("請求対象期間が不正です"));
    }

    #[test]
    fn validate_charge_amount_ok() {
        assert!(validate_charge_amount(ChargeSourceType::ExtensionAuto, 1000, false).is_ok());
        assert!(validate_charge_amount(ChargeSourceType::MealAuto, 500, false).is_ok());
        assert!(validate_charge_amount(ChargeSourceType::Carryover, 300, false).is_ok());
        assert!(validate_charge_amount(ChargeSourceType::Adjustment, -500, false).is_ok());
        assert!(validate_charge_amount(ChargeSourceType::Manual, -500, false).is_ok());
        assert!(validate_charge_amount(ChargeSourceType::ExtensionAuto, 0, true).is_ok());
    }

    #[test]
    fn validate_charge_amount_zero_rejected() {
        let err = validate_charge_amount(ChargeSourceType::ExtensionAuto, 0, false).unwrap_err();
        assert!(err.contains("0円明細"));
    }

    #[test]
    fn validate_charge_amount_negative_rejected_for_automatic() {
        let err = validate_charge_amount(ChargeSourceType::ExtensionAuto, -100, false).unwrap_err();
        assert!(err.contains("負の金額"));
        let err = validate_charge_amount(ChargeSourceType::Carryover, -100, false).unwrap_err();
        assert!(err.contains("負の金額"));
        let err = validate_charge_amount(ChargeSourceType::MealAuto, -100, false).unwrap_err();
        assert!(err.contains("負の金額"));
    }

    #[test]
    fn recalc_total() {
        assert_eq!(recalculate_claim_total(&[1000, 2000, -300]), 2700);
        assert_eq!(recalculate_claim_total(&[]), 0);
    }
}
