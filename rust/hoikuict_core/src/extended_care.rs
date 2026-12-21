use crate::primitives::SimpleDate;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BandItem {
    pub id: String,
    pub start: String,
    pub end: String,
    pub mode: String,
    pub unit: String,
    pub price: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedPlan {
    pub name: String,
    pub from: String,
    pub to: String,
    pub normal_start: String,
    pub normal_end: String,
    pub cap: String,
    pub active: bool,
    pub morning_enabled: bool,
    pub morning_grace: String,
    pub morning_bands: Vec<BandItem>,
    pub evening_enabled: bool,
    pub evening_grace: String,
    pub evening_bands: Vec<BandItem>,
}

pub fn parse_minutes(value: &str) -> Result<i32, String> {
    let bytes = value.as_bytes();
    if bytes.len() != 5 || bytes[2] != b':' {
        return Err("時刻は HH:MM 形式で入力してください。".to_string());
    }
    let h: i32 = value[0..2]
        .parse()
        .map_err(|_| "時刻は HH:MM 形式で入力してください。".to_string())?;
    let m: i32 = value[3..5]
        .parse()
        .map_err(|_| "時刻は HH:MM 形式で入力してください。".to_string())?;
    if !(0..=23).contains(&h) || !(0..=59).contains(&m) {
        return Err("時刻は HH:MM 形式で入力してください。".to_string());
    }
    Ok(h * 60 + m)
}

pub fn parse_integer_val(val: Option<&Value>, label: &str, min: i64, max: i64) -> Result<i64, String> {
    let s = match val {
        Some(Value::Bool(_)) | None => return Err(format!("{label}は整数で入力してください。")),
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else {
                return Err(format!("{label}は整数で入力してください。"));
            }
        }
        Some(Value::String(s)) => s.clone(),
        _ => return Err(format!("{label}は整数で入力してください。")),
    };
    if s.is_empty() || !s.chars().all(|c| c.is_ascii_digit()) {
        return Err(format!("{label}は整数で入力してください。"));
    }
    let result: i64 = s
        .parse()
        .map_err(|_| format!("{label}は整数で入力してください。"))?;
    if result < min || result > max {
        return Err(format!("{label}は{min}〜{max}で入力してください。"));
    }
    Ok(result)
}

pub fn validate_iso_date(value: &str, label: &str) -> Result<(i32, u32, u32), String> {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return Err(format!("{label}を正しく入力してください。"));
    }
    let y: i32 = value[0..4]
        .parse()
        .map_err(|_| format!("{label}を正しく入力してください。"))?;
    let m: u32 = value[5..7]
        .parse()
        .map_err(|_| format!("{label}を正しく入力してください。"))?;
    let d: u32 = value[8..10]
        .parse()
        .map_err(|_| format!("{label}を正しく入力してください。"))?;
    if !(1..=12).contains(&m) {
        return Err(format!("{label}を正しく入力してください。"));
    }
    let max_d = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0) {
                29
            } else {
                28
            }
        }
        _ => 0,
    };
    if d < 1 || d > max_d {
        return Err(format!("{label}を正しく入力してください。"));
    }
    Ok((y, m, d))
}

fn get_str_field(obj: &serde_json::Map<String, Value>, key: &str) -> Result<String, String> {
    match obj.get(key) {
        None => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.clone()),
        _ => Err("設定の形式が正しくありません。".to_string()),
    }
}

pub fn normalize_plan(raw: &Value) -> Result<NormalizedPlan, String> {
    let obj = raw
        .as_object()
        .ok_or_else(|| "設定の形式が正しくありません。".to_string())?;

    let name = get_str_field(obj, "name")?.trim().to_string();
    let name_chars = name.chars().count();
    if !(1..=100).contains(&name_chars) {
        return Err("ルール名は1〜100文字で入力してください。".to_string());
    }

    let from_str = get_str_field(obj, "from")?;
    let to_str = get_str_field(obj, "to")?;
    let start_day = validate_iso_date(&from_str, "適用開始日")?;
    if !to_str.is_empty() {
        let end_day = validate_iso_date(&to_str, "適用終了日")?;
        if end_day < start_day {
            return Err("適用終了日は適用開始日以降にしてください。".to_string());
        }
    }

    let normal_start = get_str_field(obj, "normalStart")?;
    let normal_end = get_str_field(obj, "normalEnd")?;
    let start_min = parse_minutes(&normal_start)?;
    let end_min = parse_minutes(&normal_end)?;
    if start_min >= end_min {
        return Err("通常保育の終了は開始より後にしてください。".to_string());
    }

    let mut cap_str = get_str_field(obj, "cap")?;
    if !cap_str.is_empty() {
        let cap_val = parse_integer_val(Some(&Value::String(cap_str)), "日別上限額", 0, 10_000_000)?;
        cap_str = cap_val.to_string();
    }

    let active = match obj.get("active") {
        Some(Value::Bool(b)) => *b,
        _ => return Err("有効・無効を指定してください。".to_string()),
    };

    let process_side = |side: &str, label: &str| -> Result<(bool, String, Vec<BandItem>), String> {
        let enabled = match obj.get(&format!("{side}Enabled")) {
            Some(Value::Bool(b)) => *b,
            _ => return Err(format!("{label}を使用するか選択してください。")),
        };
        let grace_val = obj
            .get(&format!("{side}Grace"))
            .cloned()
            .unwrap_or_else(|| Value::String("0".to_string()));
        let grace = match parse_integer_val(Some(&grace_val), &format!("{label}の猶予"), 0, 120) {
            Ok(g) => g,
            Err(e) => {
                if enabled {
                    return Err(e);
                }
                0
            }
        };

        let rows = match obj.get(&format!("{side}Bands")) {
            None => Vec::new(),
            Some(Value::Array(arr)) => arr.clone(),
            _ => return Err(format!("{label}の時間帯を1〜24件で設定してください。")),
        };
        if rows.len() > 24 || (enabled && rows.is_empty()) {
            return Err(format!("{label}の時間帯を1〜24件で設定してください。"));
        }

        let mut clean = Vec::with_capacity(rows.len());
        for (i, row_val) in rows.iter().enumerate() {
            let row_obj = row_val
                .as_object()
                .ok_or_else(|| format!("{label}の時間帯が不正です。"))?;
            let val_to_str = |k: &str| -> String {
                match row_obj.get(k) {
                    None => String::new(),
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Number(n)) => n.to_string(),
                    Some(Value::Bool(b)) => if *b { "True".to_string() } else { "False".to_string() },
                    Some(Value::Null) => "None".to_string(),
                    Some(other) => other.to_string(),
                }
            };
            let mut item = BandItem {
                id: format!("{side}{}", i + 1),
                start: val_to_str("start"),
                end: val_to_str("end"),
                mode: val_to_str("mode"),
                unit: val_to_str("unit"),
                price: val_to_str("price"),
            };
            if item.id.chars().count() > 32
                || item.start.chars().count() > 32
                || item.end.chars().count() > 32
                || item.mode.chars().count() > 32
                || item.unit.chars().count() > 32
                || item.price.chars().count() > 32
            {
                return Err(format!("{label}の入力が長すぎます。"));
            }
            if enabled {
                let a = parse_minutes(&item.start)?;
                let b = parse_minutes(&item.end)?;
                if a >= b || (side == "morning" && b > start_min) || (side == "evening" && a < end_min) {
                    return Err(format!("{label}の開始・終了を通常保育時間の外に設定してください。"));
                }
                if item.mode != "unit" && item.mode != "flat" {
                    return Err(format!("{label}の料金方式を選択してください。"));
                }
                if item.mode == "unit" {
                    let u = parse_integer_val(
                        Some(&Value::String(item.unit.clone())),
                        &format!("{label}の課金単位"),
                        1,
                        120,
                    )?;
                    item.unit = u.to_string();
                } else {
                    item.unit = "1".to_string();
                }
                let p = parse_integer_val(
                    Some(&Value::String(item.price.clone())),
                    &format!("{label}の料金"),
                    0,
                    10_000_000,
                )?;
                item.price = p.to_string();
            }
            clean.push(item);
        }

        if enabled {
            clean.sort_by(|a, b| a.start.cmp(&b.start));
            for pair in clean.windows(2) {
                if pair[0].end != pair[1].start {
                    return Err(format!(
                        "{label}の時間帯に重複または空白があります。無料の時間は0円で設定してください。"
                    ));
                }
            }
            if (side == "morning" && clean.last().unwrap().end != normal_start)
                || (side == "evening" && clean.first().unwrap().start != normal_end)
            {
                return Err(format!("{label}を通常保育時間の境界につなげてください。"));
            }
        }

        Ok((enabled, grace.to_string(), clean))
    };

    let (m_en, m_grace, m_bands) = process_side("morning", "前延長")?;
    let (e_en, e_grace, e_bands) = process_side("evening", "あと延長")?;

    Ok(NormalizedPlan {
        name,
        from: from_str,
        to: to_str,
        normal_start,
        normal_end,
        cap: cap_str,
        active,
        morning_enabled: m_en,
        morning_grace: m_grace,
        morning_bands: m_bands,
        evening_enabled: e_en,
        evening_grace: e_grace,
        evening_bands: e_bands,
    })
}

fn fmt_clock(n: i32) -> String {
    format!("{:02}:{:02}", n / 60, n % 60)
}

pub fn evaluate_plan(
    raw_plan: &Value,
    target_date: &str,
    arrival: &str,
    departure: &str,
) -> Result<Value, String> {
    let p = normalize_plan(raw_plan)?;
    if !p.active || target_date < p.from.as_str() || (!p.to.is_empty() && target_date > p.to.as_str()) {
        return Err("利用日に有効な料金ルールではありません。".to_string());
    }
    validate_iso_date(target_date, "利用日")?;
    let a = parse_minutes(arrival)?;
    let b = parse_minutes(departure)?;
    if a >= b {
        return Err("同じ日の登園より後の降園時刻で確認してください。日付をまたぐ利用は要確認です。".to_string());
    }
    let start = parse_minutes(&p.normal_start)?;
    let end = parse_minutes(&p.normal_end)?;

    let mut lines = Vec::new();
    let mut warnings = Vec::new();
    let mut subtotal: i64 = 0;

    let sides = [
        ("morning", "前延長", p.morning_enabled, &p.morning_grace, &p.morning_bands),
        ("evening", "あと延長", p.evening_enabled, &p.evening_grace, &p.evening_bands),
    ];

    for (side, label, enabled, grace_str, bands) in sides {
        let grace: i32 = if enabled { grace_str.parse().unwrap_or(0) } else { 0 };
        let (lo, hi) = if side == "morning" {
            (a, b.min(start - grace))
        } else {
            (a.max(end + grace), b)
        };
        let duration = (hi - lo).max(0);
        if duration == 0 {
            continue;
        }
        if !enabled {
            warnings.push(format!(
                "{label}を使用しない設定ですが、通常保育の外に{duration}分の利用があります。"
            ));
            continue;
        }
        let mut covered = 0;
        for (i, band) in bands.iter().enumerate() {
            let bs = parse_minutes(&band.start)?;
            let be = parse_minutes(&band.end)?;
            let left = lo.max(bs);
            let right = hi.min(be);
            let used = (right - left).max(0);
            if used == 0 {
                continue;
            }
            let unit: i64 = band.unit.parse().unwrap_or(1);
            let price: i64 = band.price.parse().unwrap_or(0);
            let used_i64 = used as i64;
            let units = if band.mode == "flat" {
                1
            } else {
                (used_i64 + unit - 1) / unit
            };
            covered += used;
            let amount = units * price;
            subtotal += amount;
            let billable_minutes = if band.mode == "flat" { used_i64 } else { units * unit };
            let method = if band.mode == "flat" {
                "時間帯ごと定額".to_string()
            } else {
                format!("{unit}分ごと（切り上げ）")
            };
            lines.push(json!({
                "side": side,
                "label": format!("{label}{}", i + 1),
                "range": format!("{}〜{}", band.start, band.end),
                "usedRange": format!("{}〜{}", fmt_clock(left), fmt_clock(right)),
                "used": used,
                "units": units,
                "billableMinutes": billable_minutes,
                "method": method,
                "price": price,
                "amount": amount,
            }));
        }
        if covered < duration {
            warnings.push(format!(
                "{label}の設定時間帯の外に{}分の利用があります。扱いを確認してください。",
                duration - covered
            ));
        }
    }

    let cap: Option<i64> = if p.cap.is_empty() {
        None
    } else {
        p.cap.parse().ok()
    };
    let total: Option<i64> = if !warnings.is_empty() {
        None
    } else if let Some(c) = cap {
        Some(subtotal.min(c))
    } else {
        Some(subtotal)
    };
    let capped = total.map(|t| t < subtotal).unwrap_or(false);

    Ok(json!({
        "errors": [],
        "warnings": warnings,
        "lines": lines,
        "subtotal": subtotal,
        "cap": cap,
        "total": total,
        "capped": capped,
    }))
}

// ============================================================================
// R2-10: 延長保育料ルール検証 (validate_fee_rule の Rust 等価)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeeRuleValidationInput {
    pub name: String,
    pub effective_from: String,
    pub effective_to: Option<String>,
    pub start_time: String,
    pub grace_minutes: i64,
    pub rounding_minutes: i64,
    pub unit_price: i64,
    pub daily_cap_amount: Option<i64>,
    pub is_active: bool,
    pub care_time_category: Option<String>,
    pub normal_start_time: Option<String>,
    pub normal_end_time: Option<String>,
    pub morning_enabled: bool,
    pub morning_grace_minutes: i64,
    pub morning_rounding_minutes: i64,
    pub morning_unit_price: i64,
    pub evening_enabled: bool,
    pub evening_grace_minutes: Option<i64>,
    pub evening_rounding_minutes: Option<i64>,
    pub evening_unit_price: Option<i64>,
    pub fee_bands_json: Option<String>,
}

/// Python `datetime.strptime(value, "%H:%M")` 相当の寛容な時刻パーサ。
/// Python の strptime は 1〜2桁の時・分（例: "8:05"）を受け入れるため、
/// validate_fee_rule の等価性のためにここでは寛容に解析する。
fn parse_rule_time_lenient(value: &str) -> Result<i32, String> {
    let parts: Vec<&str> = value.split(':').collect();
    if parts.len() != 2 {
        return Err("invalid".to_string());
    }
    let valid_part = |s: &str| !s.is_empty() && s.len() <= 2 && s.chars().all(|c| c.is_ascii_digit());
    if !valid_part(parts[0]) || !valid_part(parts[1]) {
        return Err("invalid".to_string());
    }
    let h: i32 = parts[0].parse().map_err(|_| "invalid".to_string())?;
    let m: i32 = parts[1].parse().map_err(|_| "invalid".to_string())?;
    if !(0..=23).contains(&h) || !(0..=59).contains(&m) {
        return Err("invalid".to_string());
    }
    Ok(h * 60 + m)
}

/// Python の `extended_care_fee_service.validate_fee_rule` の純粋検証部を Rust で再現。
/// DB 依存の既存ルール重複チェックは除外（呼び出し側で別途実施）。
/// エラー時は改行結合した複数メッセージを Err として返す。
pub fn validate_fee_rule_spec(spec: &FeeRuleValidationInput) -> Result<(), String> {
    let mut errors: Vec<String> = Vec::new();

    // ルール名
    if spec.name.trim().is_empty() {
        errors.push("ルール名を入力してください。".to_string());
    }

    // 延長開始時刻
    if parse_rule_time_lenient(&spec.start_time).is_err() {
        errors.push("延長開始時刻は HH:MM 形式で入力してください。".to_string());
    }

    // 猶予時間
    if !(0..=120).contains(&spec.grace_minutes) {
        errors.push("猶予時間は 0 以上 120 以下で入力してください。".to_string());
    }

    // 丸め単位
    if !(1..=120).contains(&spec.rounding_minutes) {
        errors.push("丸め単位は 1 以上 120 以下で入力してください。".to_string());
    }

    // 単価
    if spec.unit_price < 0 {
        errors.push("単価は 0 以上で入力してください。".to_string());
    }

    // 日別上限額
    if let Some(cap) = spec.daily_cap_amount {
        if cap < 0 {
            errors.push("日別上限額は空欄または 0 以上で入力してください。".to_string());
        }
    }

    // 適用期間（effective_from/to の妥当性と大小関係）
    if !spec.effective_from.is_empty() {
        let _from_day = validate_iso_date(&spec.effective_from, "適用開始日")?;
        if let Some(to_str) = &spec.effective_to {
            if !to_str.is_empty() {
                let to_day = validate_iso_date(to_str, "適用終了日")?;
                let from_day = validate_iso_date(&spec.effective_from, "適用開始日")?;
                if to_day < from_day {
                    errors.push("適用終了日は適用開始日以降にしてください。".to_string());
                }
            }
        }
    }

    // 区分別料金チェック（care_time_category が設定されている場合のみ）
    if spec.care_time_category.is_some() {
        // 通常保育開始・終了時刻
        match (&spec.normal_start_time, &spec.normal_end_time) {
            (Some(ns), Some(ne)) => {
                match (parse_rule_time_lenient(ns), parse_rule_time_lenient(ne)) {
                    (Ok(start_min), Ok(end_min)) => {
                        if start_min >= end_min {
                            errors.push("通常保育終了時刻は開始時刻より後にしてください。".to_string());
                        }
                    }
                    _ => {
                        errors.push("通常保育開始・終了時刻は HH:MM 形式で入力してください。".to_string());
                    }
                }
            }
            _ => {
                errors.push("通常保育開始・終了時刻は HH:MM 形式で入力してください。".to_string());
            }
        }

        // 朝延長または夕延長のいずれかを有効
        if !spec.morning_enabled && !spec.evening_enabled {
            errors.push("朝延長または夕延長のいずれかを有効にしてください。".to_string());
        }

        // 朝猶予時間
        if !(0..=120).contains(&spec.morning_grace_minutes) {
            errors.push("朝猶予時間は 0 以上 120 以下で入力してください。".to_string());
        }

        // 朝丸め単位
        if !(1..=120).contains(&spec.morning_rounding_minutes) {
            errors.push("朝丸め単位は 1 以上 120 以下で入力してください。".to_string());
        }

        // 朝単価
        if spec.morning_unit_price < 0 {
            errors.push("朝単価は 0 以上で入力してください。".to_string());
        }

        // 夕猶予時間（未指定なら主ルールの grace_minutes を適用）
        let resolved_evening_grace = spec.evening_grace_minutes.unwrap_or(spec.grace_minutes);
        if !(0..=120).contains(&resolved_evening_grace) {
            errors.push("夕猶予時間は 0 以上 120 以下で入力してください。".to_string());
        }

        // 夕丸め単位（未指定なら主ルールの rounding_minutes を適用）
        let resolved_evening_rounding = spec
            .evening_rounding_minutes
            .unwrap_or(spec.rounding_minutes);
        if !(1..=120).contains(&resolved_evening_rounding) {
            errors.push("夕丸め単位は 1 以上 120 以下で入力してください。".to_string());
        }

        // 夕単価（未指定なら主ルールの unit_price を適用）
        let resolved_evening_price = spec.evening_unit_price.unwrap_or(spec.unit_price);
        if resolved_evening_price < 0 {
            errors.push("夕単価は 0 以上で入力してください。".to_string());
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

#[cfg(test)]
mod fee_rule_validation_tests {
    use super::*;

    fn valid_base() -> FeeRuleValidationInput {
        FeeRuleValidationInput {
            name: "テストルール".to_string(),
            effective_from: "2026-04-01".to_string(),
            effective_to: None,
            start_time: "07:00".to_string(),
            grace_minutes: 30,
            rounding_minutes: 15,
            unit_price: 100,
            daily_cap_amount: Some(2000),
            is_active: true,
            care_time_category: Some("short".to_string()),
            normal_start_time: Some("08:00".to_string()),
            normal_end_time: Some("16:00".to_string()),
            morning_enabled: true,
            morning_grace_minutes: 10,
            morning_rounding_minutes: 10,
            morning_unit_price: 50,
            evening_enabled: true,
            evening_grace_minutes: None,
            evening_rounding_minutes: None,
            evening_unit_price: None,
            fee_bands_json: None,
        }
    }

    #[test]
    fn valid_rule_passes() {
        let input = valid_base();
        match validate_fee_rule_spec(&input) {
            Ok(()) => {}
            Err(e) => panic!("Unexpected error: {}", e),
        }
    }

    #[test]
    fn empty_name_rejected() {
        let mut input = valid_base();
        input.name = "   ".to_string();
        let err = validate_fee_rule_spec(&input).unwrap_err();
        assert!(err.contains("ルール名を入力してください。"));
    }

    #[test]
    fn invalid_start_time_rejected() {
        let mut input = valid_base();
        input.start_time = "25:00".to_string();
        let err = validate_fee_rule_spec(&input).unwrap_err();
        assert!(err.contains("延長開始時刻は HH:MM 形式で入力してください。"));
    }

    #[test]
    fn grace_out_of_range_rejected() {
        let mut input = valid_base();
        input.grace_minutes = 121;
        let err = validate_fee_rule_spec(&input).unwrap_err();
        assert!(err.contains("猶予時間は 0 以上 120 以下で入力してください。"));
    }

    #[test]
    fn grace_min_zero_accepted() {
        let mut input = valid_base();
        input.grace_minutes = 0;
        assert!(validate_fee_rule_spec(&input).is_ok());
    }

    #[test]
    fn rounding_out_of_range_rejected() {
        let mut input = valid_base();
        input.rounding_minutes = 0;
        let err = validate_fee_rule_spec(&input).unwrap_err();
        assert!(err.contains("丸め単位は 1 以上 120 以下で入力してください。"));
    }

    #[test]
    fn negative_unit_price_rejected() {
        let mut input = valid_base();
        input.unit_price = -1;
        let err = validate_fee_rule_spec(&input).unwrap_err();
        assert!(err.contains("単価は 0 以上で入力してください。"));
    }

    #[test]
    fn negative_daily_cap_rejected() {
        let mut input = valid_base();
        input.daily_cap_amount = Some(-100);
        let err = validate_fee_rule_spec(&input).unwrap_err();
        assert!(err.contains("日別上限額は空欄または 0 以上で入力してください。"));
    }

    #[test]
    fn effective_to_before_from_rejected() {
        let mut input = valid_base();
        input.effective_from = "2026-04-01".to_string();
        input.effective_to = Some("2026-03-31".to_string());
        let err = validate_fee_rule_spec(&input).unwrap_err();
        assert!(err.contains("適用終了日は適用開始日以降にしてください。"));
    }

    #[test]
    fn normal_start_after_end_rejected() {
        let mut input = valid_base();
        input.normal_start_time = Some("16:00".to_string());
        input.normal_end_time = Some("08:00".to_string());
        let err = validate_fee_rule_spec(&input).unwrap_err();
        assert!(err.contains("通常保育終了時刻は開始時刻より後にしてください。"));
    }

    #[test]
    fn normal_start_invalid_format_rejected() {
        let mut input = valid_base();
        // "8-00" は Python の strptime("%H:%M") でも不正な形式
        input.normal_start_time = Some("8-00".to_string());
        let err = validate_fee_rule_spec(&input).unwrap_err();
        assert!(err.contains("通常保育開始・終了時刻は HH:MM 形式で入力してください。"));
    }

    #[test]
    fn normal_start_single_digit_hour_accepted() {
        // Python の strptime("%H:%M") は "8:00"（1桁時刻）を受け入れる
        let mut input = valid_base();
        input.normal_start_time = Some("8:00".to_string());
        assert!(validate_fee_rule_spec(&input).is_ok());
    }

    #[test]
    fn neither_morning_nor_evening_enabled_rejected() {
        let mut input = valid_base();
        input.morning_enabled = false;
        input.evening_enabled = false;
        let err = validate_fee_rule_spec(&input).unwrap_err();
        assert!(err.contains("朝延長または夕延長のいずれかを有効にしてください。"));
    }

    #[test]
    fn morning_grace_out_of_range_rejected() {
        let mut input = valid_base();
        input.morning_grace_minutes = 121;
        let err = validate_fee_rule_spec(&input).unwrap_err();
        assert!(err.contains("朝猶予時間は 0 以上 120 以下で入力してください。"));
    }

    #[test]
    fn morning_rounding_out_of_range_rejected() {
        let mut input = valid_base();
        input.morning_rounding_minutes = 0;
        let err = validate_fee_rule_spec(&input).unwrap_err();
        assert!(err.contains("朝丸め単位は 1 以上 120 以下で入力してください。"));
    }

    #[test]
    fn morning_unit_price_negative_rejected() {
        let mut input = valid_base();
        input.morning_unit_price = -1;
        let err = validate_fee_rule_spec(&input).unwrap_err();
        assert!(err.contains("朝単価は 0 以上で入力してください。"));
    }

    #[test]
    fn evening_grace_out_of_range_rejected() {
        let mut input = valid_base();
        input.evening_grace_minutes = Some(121);
        let err = validate_fee_rule_spec(&input).unwrap_err();
        assert!(err.contains("夕猶予時間は 0 以上 120 以下で入力してください。"));
    }

    #[test]
    fn evening_rounding_out_of_range_rejected() {
        let mut input = valid_base();
        input.evening_rounding_minutes = Some(0);
        let err = validate_fee_rule_spec(&input).unwrap_err();
        assert!(err.contains("夕丸め単位は 1 以上 120 以下で入力してください。"));
    }

    #[test]
    fn evening_unit_price_negative_rejected() {
        let mut input = valid_base();
        input.evening_unit_price = Some(-1);
        let err = validate_fee_rule_spec(&input).unwrap_err();
        assert!(err.contains("夕単価は 0 以上で入力してください。"));
    }

    #[test]
    fn evening_fields_fallback_to_main_rule() {
        // evening_* が None なら主ルールの grace/rounding/unit_price が適用され、範囲内なら OK
        let mut input = valid_base();
        input.grace_minutes = 30;
        input.rounding_minutes = 15;
        input.unit_price = 100;
        input.evening_grace_minutes = None;
        input.evening_rounding_minutes = None;
        input.evening_unit_price = None;
        assert!(validate_fee_rule_spec(&input).is_ok());
    }

    #[test]
    fn without_category_skips_normal_time_checks() {
        let mut input = valid_base();
        input.care_time_category = None;
        input.normal_start_time = None;
        input.normal_end_time = None;
        input.morning_enabled = false;
        input.evening_enabled = false;
        // カテゴリなしなら朝/夕の有効チェックもスキップ
        assert!(validate_fee_rule_spec(&input).is_ok());
    }

    #[test]
    fn multiple_errors_joined() {
        let mut input = valid_base();
        input.name = "".to_string();
        input.unit_price = -1;
        input.morning_unit_price = -1;
        input.evening_unit_price = Some(-1);
        let err = validate_fee_rule_spec(&input).unwrap_err();
        let lines: Vec<&str> = err.split('\n').collect();
        assert_eq!(lines.len(), 4);
        assert!(lines.contains(&"ルール名を入力してください。"));
        assert!(lines.contains(&"単価は 0 以上で入力してください。"));
        assert!(lines.contains(&"朝単価は 0 以上で入力してください。"));
        assert!(lines.contains(&"夕単価は 0 以上で入力してください。"));
    }
}

// ============================================================================
// R2-11: 延長保育料1件単位計算 (compute_attendance_charge)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttendanceChargeInput {
    pub attendance_date: String,
    pub check_in_at: Option<String>,
    pub check_out_at: Option<String>,
    pub start_time: String,
    pub grace_minutes: i64,
    pub rounding_minutes: i64,
    pub unit_price: i64,
    pub daily_cap_amount: Option<i64>,
    pub care_time_category: Option<String>,
    pub normal_start_time: Option<String>,
    pub normal_end_time: Option<String>,
    pub morning_enabled: bool,
    pub morning_grace_minutes: i64,
    pub morning_rounding_minutes: i64,
    pub morning_unit_price: i64,
    pub evening_enabled: bool,
    pub evening_grace_minutes: Option<i64>,
    pub evening_rounding_minutes: Option<i64>,
    pub evening_unit_price: Option<i64>,
    pub fee_bands_json: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ChargeComputationOutput {
    pub charge_start_at: Option<String>,
    pub actual_check_out_at: Option<String>,
    pub actual_check_in_at: Option<String>,
    pub normal_start_at: Option<String>,
    pub normal_end_at: Option<String>,
    pub extended_minutes: i64,
    pub billable_units: i64,
    pub auto_amount: i64,
    pub morning_extended_minutes: i64,
    pub morning_billable_units: i64,
    pub morning_amount: i64,
    pub evening_extended_minutes: i64,
    pub evening_billable_units: i64,
    pub evening_amount: i64,
    pub fee_breakdown_json: Option<String>,
}

fn ceil_div_i64(n: i64, d: i64) -> i64 {
    if n <= 0 {
        return 0;
    }
    (n + d - 1) / d
}

fn date_to_minutes(date_str: &str) -> Result<i64, String> {
    let parts: Vec<&str> = date_str.split('-').collect();
    if parts.len() != 3 {
        return Err("日付は YYYY-MM-DD 形式で入力してください。".to_string());
    }
    let year: i32 = parts[0]
        .parse()
        .map_err(|_| "日付は YYYY-MM-DD 形式で入力してください。".to_string())?;
    let month: u32 = parts[1]
        .parse()
        .map_err(|_| "日付は YYYY-MM-DD 形式で入力してください。".to_string())?;
    let day: u32 = parts[2]
        .parse()
        .map_err(|_| "日付は YYYY-MM-DD 形式で入力してください。".to_string())?;
    let sd = SimpleDate { year, month, day };
    Ok(sd.to_ordinal_days() * 1440)
}

fn parse_iso_datetime_minutes(s: &str) -> Result<i64, String> {
    let parts: Vec<&str> = s.split('T').collect();
    if parts.len() != 2 {
        return Err("日時は ISO 8601 形式で入力してください。".to_string());
    }
    let date_minutes = date_to_minutes(parts[0])?;

    let time_part = parts[1].split('.').next().unwrap_or(parts[1]);
    let time_parts: Vec<&str> = time_part.split(':').collect();
    if time_parts.len() < 2 || time_parts.len() > 3 {
        return Err("日時は ISO 8601 形式で入力してください。".to_string());
    }
    let hour: i64 = time_parts[0]
        .parse()
        .map_err(|_| "日時は ISO 8601 形式で入力してください。".to_string())?;
    let minute: i64 = time_parts[1]
        .parse()
        .map_err(|_| "日時は ISO 8601 形式で入力してください。".to_string())?;

    Ok(date_minutes + hour * 60 + minute)
}

fn minutes_to_iso_datetime(total_minutes: i64) -> Result<String, String> {
    let days = total_minutes / 1440;
    let mins = total_minutes % 1440;
    let hour = mins / 60;
    let minute = mins % 60;
    match SimpleDate::from_ordinal_days(days) {
        Ok(sd) => Ok(format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:00",
            sd.year, sd.month, sd.day, hour, minute
        )),
        Err(e) => Err(e),
    }
}

fn hhmm_from_minutes(total_minutes: i64) -> String {
    let mins = total_minutes % 1440;
    let hour = mins / 60;
    let minute = mins % 60;
    format!("{:02}:{:02}", hour, minute)
}

pub fn compute_attendance_charge(
    input: &AttendanceChargeInput,
) -> Result<ChargeComputationOutput, String> {
    let date_minutes = date_to_minutes(&input.attendance_date)?;

    if input.fee_bands_json.is_some() {
        let bands_json = input.fee_bands_json.as_deref().unwrap();
        return compute_band_charge(input, date_minutes, bands_json);
    }
    if input.care_time_category.is_some() {
        return compute_category_charge(input, date_minutes);
    }
    compute_legacy_charge(input, date_minutes)
}

fn compute_legacy_charge(
    input: &AttendanceChargeInput,
    date_minutes: i64,
) -> Result<ChargeComputationOutput, String> {
    let check_out_minutes = match &input.check_out_at {
        Some(s) => parse_iso_datetime_minutes(s)?,
        None => return Err("降園打刻がないため計算できません。".to_string()),
    };

    let start_minutes = parse_minutes(&input.start_time)? as i64;
    let charge_start = date_minutes + start_minutes + input.grace_minutes;
    let actual_check_out = check_out_minutes;

    if actual_check_out <= charge_start {
        let charge_start_str = minutes_to_iso_datetime(charge_start)?;
        let check_out_str = minutes_to_iso_datetime(actual_check_out)?;
        return Ok(ChargeComputationOutput {
            charge_start_at: Some(charge_start_str),
            actual_check_out_at: Some(check_out_str),
            actual_check_in_at: None,
            normal_start_at: None,
            normal_end_at: None,
            extended_minutes: 0,
            billable_units: 0,
            auto_amount: 0,
            morning_extended_minutes: 0,
            morning_billable_units: 0,
            morning_amount: 0,
            evening_extended_minutes: 0,
            evening_billable_units: 0,
            evening_amount: 0,
            fee_breakdown_json: None,
        });
    }

    let raw_minutes = actual_check_out - charge_start;
    let billable_units = ceil_div_i64(raw_minutes, input.rounding_minutes);
    let extended_minutes = billable_units * input.rounding_minutes;
    let mut auto_amount = billable_units * input.unit_price;
    if let Some(cap) = input.daily_cap_amount {
        auto_amount = auto_amount.min(cap);
    }

    let charge_start_str = minutes_to_iso_datetime(charge_start)?;
    let check_out_str = minutes_to_iso_datetime(actual_check_out)?;
    Ok(ChargeComputationOutput {
        charge_start_at: Some(charge_start_str),
        actual_check_out_at: Some(check_out_str),
        actual_check_in_at: None,
        normal_start_at: None,
        normal_end_at: None,
        extended_minutes,
        billable_units,
        auto_amount,
        morning_extended_minutes: 0,
        morning_billable_units: 0,
        morning_amount: 0,
        evening_extended_minutes: extended_minutes,
        evening_billable_units: billable_units,
        evening_amount: auto_amount,
        fee_breakdown_json: None,
    })
}

fn compute_category_charge(
    input: &AttendanceChargeInput,
    date_minutes: i64,
) -> Result<ChargeComputationOutput, String> {
    let normal_start_str = input
        .normal_start_time
        .as_deref()
        .ok_or_else(|| "区分別料金ルールの通常保育時間が未設定です。".to_string())?;
    let normal_end_str = input
        .normal_end_time
        .as_deref()
        .ok_or_else(|| "区分別料金ルールの通常保育時間が未設定です。".to_string())?;

    let normal_start_minutes = parse_minutes(normal_start_str)? as i64;
    let normal_end_minutes = parse_minutes(normal_end_str)? as i64;
    let normal_start_at = date_minutes + normal_start_minutes;
    let normal_end_at = date_minutes + normal_end_minutes;

    let check_in_minutes = input
        .check_in_at
        .as_deref()
        .map(parse_iso_datetime_minutes)
        .transpose()?;
    let check_out_minutes = input
        .check_out_at
        .as_deref()
        .map(parse_iso_datetime_minutes)
        .transpose()?;

    let mut morning_minutes = 0i64;
    let mut morning_units = 0i64;
    let mut morning_amount = 0i64;

    if input.morning_enabled {
        let ci = check_in_minutes
            .ok_or_else(|| "登園打刻がないため朝延長を計算できません。".to_string())?;
        let morning_boundary = normal_start_at - input.morning_grace_minutes;
        let raw_morning = (morning_boundary - ci).max(0);
        morning_units = ceil_div_i64(raw_morning, input.morning_rounding_minutes);
        morning_minutes = morning_units * input.morning_rounding_minutes;
        morning_amount = morning_units * input.morning_unit_price;
    }

    let evening_grace = input.evening_grace_minutes.unwrap_or(input.grace_minutes);
    let evening_rounding = input.evening_rounding_minutes.unwrap_or(input.rounding_minutes);
    let evening_price = input.evening_unit_price.unwrap_or(input.unit_price);

    let charge_start_at = normal_end_at + evening_grace;

    let mut evening_minutes = 0i64;
    let mut evening_units = 0i64;
    let mut evening_amount = 0i64;

    if input.evening_enabled {
        let co = check_out_minutes
            .ok_or_else(|| "降園打刻がないため夕延長を計算できません。".to_string())?;
        let raw_evening = (co - charge_start_at).max(0);
        evening_units = ceil_div_i64(raw_evening, evening_rounding);
        evening_minutes = evening_units * evening_rounding;
        evening_amount = evening_units * evening_price;
    }

    let mut auto_amount = morning_amount + evening_amount;
    if let Some(cap) = input.daily_cap_amount {
        auto_amount = auto_amount.min(cap);
    }

    let normal_start_fmt = minutes_to_iso_datetime(normal_start_at)?;
    let normal_end_fmt = minutes_to_iso_datetime(normal_end_at)?;
    let charge_start_fmt = minutes_to_iso_datetime(charge_start_at)?;
    let check_out_fmt = check_out_minutes.map(minutes_to_iso_datetime).transpose()?;
    let check_in_fmt = check_in_minutes.map(minutes_to_iso_datetime).transpose()?;

    Ok(ChargeComputationOutput {
        charge_start_at: Some(charge_start_fmt),
        actual_check_out_at: check_out_fmt,
        actual_check_in_at: check_in_fmt,
        normal_start_at: Some(normal_start_fmt),
        normal_end_at: Some(normal_end_fmt),
        extended_minutes: morning_minutes + evening_minutes,
        billable_units: morning_units + evening_units,
        auto_amount,
        morning_extended_minutes: morning_minutes,
        morning_billable_units: morning_units,
        morning_amount,
        evening_extended_minutes: evening_minutes,
        evening_billable_units: evening_units,
        evening_amount,
        fee_breakdown_json: None,
    })
}

fn compute_band_charge(
    input: &AttendanceChargeInput,
    date_minutes: i64,
    bands_json: &str,
) -> Result<ChargeComputationOutput, String> {
    let check_in_str = input
        .check_in_at
        .as_deref()
        .ok_or_else(|| "登園・降園打刻がないため計算できません。".to_string())?;
    let check_out_str = input
        .check_out_at
        .as_deref()
        .ok_or_else(|| "登園・降園打刻がないため計算できません。".to_string())?;

    let ci_minutes = parse_iso_datetime_minutes(check_in_str)?;
    let co_minutes = parse_iso_datetime_minutes(check_out_str)?;

    let ci_date = ci_minutes / 1440;
    let co_date = co_minutes / 1440;
    let input_date = date_minutes / 1440;
    if ci_date != input_date || co_date != input_date {
        return Err(
            "日付をまたぐ利用は時間帯設定の対象外です。確認してください。".to_string(),
        );
    }

    let raw: serde_json::Value = serde_json::from_str(bands_json)
        .map_err(|e| format!("設定の形式が正しくありません。: {}", e))?;

    let ci_hhmm = hhmm_from_minutes(ci_minutes);
    let co_hhmm = hhmm_from_minutes(co_minutes);

    let result = evaluate_plan(&raw, &input.attendance_date, &ci_hhmm, &co_hhmm)?;

    let result_obj = result
        .as_object()
        .ok_or_else(|| "計算結果の形式が正しくありません。".to_string())?;

    let warnings = result_obj
        .get("warnings")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    if !warnings.is_empty() {
        return Err(warnings.join(" / "));
    }

    let normal_start_str = input.normal_start_time.as_deref().unwrap_or("");
    let normal_end_str = input.normal_end_time.as_deref().unwrap_or("");
    let normal_start_minutes = parse_minutes(normal_start_str)? as i64;
    let normal_end_minutes = parse_minutes(normal_end_str)? as i64;
    let normal_end_at = date_minutes + normal_end_minutes;

    let evening_grace = input.evening_grace_minutes.unwrap_or(input.grace_minutes);
    let charge_start_at = normal_end_at + evening_grace;

    let mut morning_extended = 0i64;
    let mut morning_units = 0i64;
    let mut morning_amount = 0i64;
    let mut evening_extended = 0i64;
    let mut evening_units = 0i64;
    let mut evening_amount = 0i64;

    if let Some(lines) = result_obj.get("lines").and_then(|v| v.as_array()) {
        for line in lines {
            let line_obj = line
                .as_object()
                .ok_or_else(|| "計算結果の行の形式が正しくありません。".to_string())?;
            let side = line_obj.get("side").and_then(|v| v.as_str()).unwrap_or("");
            let billable_minutes = line_obj
                .get("billableMinutes")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let units = line_obj.get("units").and_then(|v| v.as_i64()).unwrap_or(0);
            let amount = line_obj.get("amount").and_then(|v| v.as_i64()).unwrap_or(0);
            if side == "morning" {
                morning_extended += billable_minutes;
                morning_units += units;
                morning_amount += amount;
            } else if side == "evening" {
                evening_extended += billable_minutes;
                evening_units += units;
                evening_amount += amount;
            }
        }
    }

    let total = result_obj.get("total").and_then(|v| v.as_i64()).unwrap_or(0);

    let charge_start_fmt = minutes_to_iso_datetime(charge_start_at)?;
    let check_out_fmt = minutes_to_iso_datetime(co_minutes)?;
    let check_in_fmt = minutes_to_iso_datetime(ci_minutes)?;
    let normal_start_fmt = minutes_to_iso_datetime(date_minutes + normal_start_minutes)?;
    let normal_end_fmt = minutes_to_iso_datetime(normal_end_at)?;

    Ok(ChargeComputationOutput {
        charge_start_at: Some(charge_start_fmt),
        actual_check_out_at: Some(check_out_fmt),
        actual_check_in_at: Some(check_in_fmt),
        normal_start_at: Some(normal_start_fmt),
        normal_end_at: Some(normal_end_fmt),
        extended_minutes: morning_extended + evening_extended,
        billable_units: morning_units + evening_units,
        auto_amount: total,
        morning_extended_minutes: morning_extended,
        morning_billable_units: morning_units,
        morning_amount,
        evening_extended_minutes: evening_extended,
        evening_billable_units: evening_units,
        evening_amount,
        fee_breakdown_json: Some(
            serde_json::to_string(&result).map_err(|e| e.to_string())?,
        ),
    })
}

#[cfg(test)]
mod attendance_charge_tests {
    use super::*;

    fn legacy_input() -> AttendanceChargeInput {
        AttendanceChargeInput {
            attendance_date: "2026-04-01".to_string(),
            check_in_at: Some("2026-04-01T07:30:00".to_string()),
            check_out_at: Some("2026-04-01T18:30:00".to_string()),
            start_time: "07:00".to_string(),
            grace_minutes: 30,
            rounding_minutes: 15,
            unit_price: 100,
            daily_cap_amount: Some(2000),
            care_time_category: None,
            normal_start_time: None,
            normal_end_time: None,
            morning_enabled: false,
            morning_grace_minutes: 0,
            morning_rounding_minutes: 1,
            morning_unit_price: 0,
            evening_enabled: false,
            evening_grace_minutes: None,
            evening_rounding_minutes: None,
            evening_unit_price: None,
            fee_bands_json: None,
        }
    }

    fn category_input() -> AttendanceChargeInput {
        AttendanceChargeInput {
            attendance_date: "2026-04-01".to_string(),
            check_in_at: Some("2026-04-01T07:30:00".to_string()),
            check_out_at: Some("2026-04-01T18:30:00".to_string()),
            start_time: "07:00".to_string(),
            grace_minutes: 30,
            rounding_minutes: 15,
            unit_price: 100,
            daily_cap_amount: Some(2000),
            care_time_category: Some("short".to_string()),
            normal_start_time: Some("08:00".to_string()),
            normal_end_time: Some("16:00".to_string()),
            morning_enabled: true,
            morning_grace_minutes: 10,
            morning_rounding_minutes: 10,
            morning_unit_price: 50,
            evening_enabled: true,
            evening_grace_minutes: None,
            evening_rounding_minutes: None,
            evening_unit_price: None,
            fee_bands_json: None,
        }
    }

    #[test]
    fn legacy_basic_calculation() {
        let input = legacy_input();
        let out = compute_attendance_charge(&input).unwrap();
        // charge_start = 07:00 + 30min grace = 07:30
        // check_out = 18:30, elapsed = 660 min, units = ceil(660/15) = 44
        // extended = 44*15 = 660, amount = 44*100 = 4400, cap = 2000
        assert_eq!(out.extended_minutes, 660);
        assert_eq!(out.billable_units, 44);
        assert_eq!(out.auto_amount, 2000);
        assert_eq!(out.morning_extended_minutes, 0);
        assert_eq!(out.morning_billable_units, 0);
        assert_eq!(out.morning_amount, 0);
        assert_eq!(out.evening_extended_minutes, 660);
        assert_eq!(out.evening_billable_units, 44);
        assert_eq!(out.evening_amount, 2000);
        assert_eq!(out.charge_start_at, Some("2026-04-01T07:30:00".to_string()));
        assert_eq!(out.actual_check_out_at, Some("2026-04-01T18:30:00".to_string()));
    }

    #[test]
    fn legacy_no_check_out_error() {
        let mut input = legacy_input();
        input.check_out_at = None;
        let err = compute_attendance_charge(&input).unwrap_err();
        assert!(err.contains("降園打刻がないため計算できません。"));
    }

    #[test]
    fn legacy_zero_extended_when_early_checkout() {
        let mut input = legacy_input();
        input.check_out_at = Some("2026-04-01T07:15:00".to_string());
        let out = compute_attendance_charge(&input).unwrap();
        // charge_start = 07:30, check_out = 07:15 <= charge_start -> all zero
        assert_eq!(out.extended_minutes, 0);
        assert_eq!(out.billable_units, 0);
        assert_eq!(out.auto_amount, 0);
    }

    #[test]
    fn category_basic_calculation() {
        let input = category_input();
        let out = compute_attendance_charge(&input).unwrap();
        // Morning: boundary = 08:00 - 10min = 07:50, check_in = 07:30
        // raw = 20 min, units = ceil(20/10) = 2, minutes = 20, amount = 2*50 = 100
        // Evening: charge_start = 16:00 + 30min = 16:30, check_out = 18:30
        // raw = 120 min, units = ceil(120/15) = 8, minutes = 120, amount = 8*100 = 800
        // total = 900
        assert_eq!(out.morning_extended_minutes, 20);
        assert_eq!(out.morning_billable_units, 2);
        assert_eq!(out.morning_amount, 100);
        assert_eq!(out.evening_extended_minutes, 120);
        assert_eq!(out.evening_billable_units, 8);
        assert_eq!(out.evening_amount, 800);
        assert_eq!(out.auto_amount, 900);
        assert_eq!(out.extended_minutes, 140);
        assert_eq!(out.billable_units, 10);
    }

    #[test]
    fn category_no_morning_check_in_error() {
        let mut input = category_input();
        input.check_in_at = None;
        let err = compute_attendance_charge(&input).unwrap_err();
        assert!(err.contains("登園打刻がないため朝延長を計算できません。"));
    }

    #[test]
    fn category_no_evening_check_out_error() {
        let mut input = category_input();
        input.check_out_at = None;
        let err = compute_attendance_charge(&input).unwrap_err();
        assert!(err.contains("降園打刻がないため夕延長を計算できません。"));
    }

    #[test]
    fn category_morning_only_no_usage() {
        let mut input = category_input();
        input.check_in_at = Some("2026-04-01T07:55:00".to_string());
        input.evening_enabled = false;
        // boundary = 07:50, check_in = 07:55 > boundary -> raw = 0 -> units = 0
        let out = compute_attendance_charge(&input).unwrap();
        assert_eq!(out.morning_extended_minutes, 0);
        assert_eq!(out.morning_billable_units, 0);
        assert_eq!(out.morning_amount, 0);
    }

    #[test]
    fn band_charge_uses_evaluate_plan() {
        let bands_json = r#"{
            "name": "バンドルール",
            "from": "2026-04-01",
            "to": "",
            "normalStart": "08:00",
            "normalEnd": "16:00",
            "cap": "3000",
            "active": true,
            "morningEnabled": true,
            "morningGrace": "10",
            "morningBands": [
                {"id": "morning1", "start": "07:00", "end": "08:00", "mode": "unit", "unit": "15", "price": "50"}
            ],
            "eveningEnabled": true,
            "eveningGrace": "30",
            "eveningBands": [
                {"id": "evening1", "start": "16:00", "end": "18:30", "mode": "unit", "unit": "15", "price": "100"}
            ]
        }"#;
        let input = AttendanceChargeInput {
            attendance_date: "2026-04-01".to_string(),
            check_in_at: Some("2026-04-01T07:30:00".to_string()),
            check_out_at: Some("2026-04-01T18:00:00".to_string()),
            start_time: "07:00".to_string(),
            grace_minutes: 30,
            rounding_minutes: 15,
            unit_price: 100,
            daily_cap_amount: Some(2000),
            care_time_category: Some("short".to_string()),
            normal_start_time: Some("08:00".to_string()),
            normal_end_time: Some("16:00".to_string()),
            morning_enabled: true,
            morning_grace_minutes: 10,
            morning_rounding_minutes: 15,
            morning_unit_price: 50,
            evening_enabled: true,
            evening_grace_minutes: None,
            evening_rounding_minutes: None,
            evening_unit_price: None,
            fee_bands_json: Some(bands_json.to_string()),
        };
        let out = compute_attendance_charge(&input).unwrap();
        // Morning: grace 10 -> usable start = 08:00-10 = 07:50, used 07:50-08:00 = 10 min
        //   units = ceil(10/15) = 2 (in evalue_plan: (10+15-1)/15 = 24/15 = 1... wait (10+14)/15=1),
        //   Actually units = (used + unit - 1) / unit = (10 + 15 - 1) / 15 = 24 / 15 = 1
        //   billableMinutes = units * unit = 15
        //   amount = 1 * 50 = 50
        // Evening: grace 30 -> charge_start = 16:00+30 = 16:30, used 16:30-18:00 = 90 min
        //   units = ceil(90/15) = 6, amount = 6*100 = 600
        // Morning: used 20 min -> units = ceil(20/15) = 2, billableMinutes = 2*15 = 30, amount = 2*50 = 100
        // subtotal = 700, cap = 3000 -> total = 700
        assert_eq!(out.morning_extended_minutes, 30);
        assert_eq!(out.morning_billable_units, 2);
        assert_eq!(out.morning_amount, 100);
        assert_eq!(out.evening_extended_minutes, 90);
        assert_eq!(out.evening_billable_units, 6);
        assert_eq!(out.evening_amount, 600);
        assert_eq!(out.auto_amount, 700);
        assert!(out.fee_breakdown_json.is_some());
    }

    #[test]
    fn band_charge_warnings_become_errors() {
        let bands_json = r#"{
            "name": "バンドルール",
            "from": "2026-04-01",
            "to": "",
            "normalStart": "08:00",
            "normalEnd": "16:00",
            "cap": "",
            "active": true,
            "morningEnabled": false,
            "morningGrace": "0",
            "morningBands": [],
            "eveningEnabled": false,
            "eveningGrace": "0",
            "eveningBands": []
        }"#;
        let input = AttendanceChargeInput {
            attendance_date: "2026-04-01".to_string(),
            check_in_at: Some("2026-04-01T07:00:00".to_string()),
            check_out_at: Some("2026-04-01T18:00:00".to_string()),
            start_time: "07:00".to_string(),
            grace_minutes: 30,
            rounding_minutes: 15,
            unit_price: 100,
            daily_cap_amount: None,
            care_time_category: Some("short".to_string()),
            normal_start_time: Some("08:00".to_string()),
            normal_end_time: Some("16:00".to_string()),
            morning_enabled: false,
            morning_grace_minutes: 0,
            morning_rounding_minutes: 1,
            morning_unit_price: 0,
            evening_enabled: false,
            evening_grace_minutes: None,
            evening_rounding_minutes: None,
            evening_unit_price: None,
            fee_bands_json: Some(bands_json.to_string()),
        };
        let err = compute_attendance_charge(&input).unwrap_err();
        assert!(err.contains("を使用しない設定ですが、通常保育の外に"));
    }

    #[test]
    fn band_charge_different_date_error() {
        let bands_json = r#"{
            "name": "バンドルール",
            "from": "2026-04-01",
            "to": "",
            "normalStart": "08:00",
            "normalEnd": "16:00",
            "cap": "",
            "active": true,
            "morningEnabled": false,
            "morningGrace": "0",
            "morningBands": [],
            "eveningEnabled": false,
            "eveningGrace": "0",
            "eveningBands": []
        }"#;
        let input = AttendanceChargeInput {
            attendance_date: "2026-04-01".to_string(),
            check_in_at: Some("2026-04-01T23:00:00".to_string()),
            check_out_at: Some("2026-04-02T01:00:00".to_string()),
            start_time: "07:00".to_string(),
            grace_minutes: 30,
            rounding_minutes: 15,
            unit_price: 100,
            daily_cap_amount: None,
            care_time_category: Some("short".to_string()),
            normal_start_time: Some("08:00".to_string()),
            normal_end_time: Some("16:00".to_string()),
            morning_enabled: false,
            morning_grace_minutes: 0,
            morning_rounding_minutes: 1,
            morning_unit_price: 0,
            evening_enabled: false,
            evening_grace_minutes: None,
            evening_rounding_minutes: None,
            evening_unit_price: None,
            fee_bands_json: Some(bands_json.to_string()),
        };
        let err = compute_attendance_charge(&input).unwrap_err();
        assert!(err.contains("日付をまたぐ利用は時間帯設定の対象外です。"));
    }
}

// ============================================================================
// R2-12: 月次園児別集計 (summarize_monthly_charges)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonthlyChargeItemInput {
    pub child_id: i64,
    pub child_name: String,
    pub child_name_kana: String,
    pub classroom_name: String,
    pub classroom_sort_order: i64,
    pub target_date: String,
    pub extended_minutes: i64,
    pub auto_amount: i64,
    pub adjustment_amount: i64,
    pub final_amount: i64,
    pub care_time_category: Option<String>,
    pub morning_extended_minutes: i64,
    pub morning_amount: i64,
    pub evening_extended_minutes: i64,
    pub evening_amount: i64,
    pub is_unconfirmed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct MonthlyChargeSummary {
    pub child_id: i64,
    pub child_name: String,
    pub child_name_kana: String,
    pub classroom_name: String,
    pub classroom_sort_order: i64,
    pub extended_days: i64,
    pub extended_minutes_total: i64,
    pub auto_amount_total: i64,
    pub adjustment_amount_total: i64,
    pub final_amount_total: i64,
    pub unconfirmed_count: i64,
    pub standard_days: i64,
    pub short_days: i64,
    pub morning_minutes_total: i64,
    pub morning_amount_total: i64,
    pub evening_minutes_total: i64,
    pub evening_amount_total: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct MonthlyOverviewCalcOutput {
    pub summaries: Vec<MonthlyChargeSummary>,
    pub total_extended_days: i64,
    pub total_extended_minutes: i64,
    pub total_auto_amount: i64,
    pub total_adjustment_amount: i64,
    pub total_final_amount: i64,
    pub total_unconfirmed_count: i64,
}

fn normalize_text_for_sort(value: &str) -> String {
    value
        .to_lowercase()
        .split_whitespace()
        .collect::<String>()
}

pub fn summarize_monthly_charges(
    items: &[MonthlyChargeItemInput],
) -> MonthlyOverviewCalcOutput {
    let mut summaries: std::collections::BTreeMap<i64, MonthlyChargeSummary> =
        std::collections::BTreeMap::new();

    for item in items {
        let summary = summaries.entry(item.child_id).or_insert(MonthlyChargeSummary {
            child_id: item.child_id,
            child_name: item.child_name.clone(),
            child_name_kana: item.child_name_kana.clone(),
            classroom_name: item.classroom_name.clone(),
            classroom_sort_order: item.classroom_sort_order,
            extended_days: 0,
            extended_minutes_total: 0,
            auto_amount_total: 0,
            adjustment_amount_total: 0,
            final_amount_total: 0,
            unconfirmed_count: 0,
            standard_days: 0,
            short_days: 0,
            morning_minutes_total: 0,
            morning_amount_total: 0,
            evening_minutes_total: 0,
            evening_amount_total: 0,
        });

        if item.final_amount > 0 {
            summary.extended_days += 1;
        }
        summary.extended_minutes_total += item.extended_minutes;
        summary.auto_amount_total += item.auto_amount;
        summary.adjustment_amount_total += item.adjustment_amount;
        summary.final_amount_total += item.final_amount;

        match item.care_time_category.as_deref() {
            Some("standard") => summary.standard_days += 1,
            Some("short") => summary.short_days += 1,
            _ => {}
        }

        summary.morning_minutes_total += item.morning_extended_minutes;
        summary.morning_amount_total += item.morning_amount;
        summary.evening_minutes_total += item.evening_extended_minutes;
        summary.evening_amount_total += item.evening_amount;

        if item.is_unconfirmed {
            summary.unconfirmed_count += 1;
        }
    }

    let mut summary_list: Vec<MonthlyChargeSummary> = summaries.into_values().collect();
    summary_list.sort_by(|a, b| {
        a.classroom_sort_order
            .cmp(&b.classroom_sort_order)
            .then_with(|| normalize_text_for_sort(&a.child_name_kana).cmp(&normalize_text_for_sort(&b.child_name_kana)))
            .then_with(|| a.child_id.cmp(&b.child_id))
    });

    MonthlyOverviewCalcOutput {
        total_extended_days: summary_list.iter().map(|s| s.extended_days).sum(),
        total_extended_minutes: summary_list.iter().map(|s| s.extended_minutes_total).sum(),
        total_auto_amount: summary_list.iter().map(|s| s.auto_amount_total).sum(),
        total_adjustment_amount: summary_list.iter().map(|s| s.adjustment_amount_total).sum(),
        total_final_amount: summary_list.iter().map(|s| s.final_amount_total).sum(),
        total_unconfirmed_count: summary_list.iter().map(|s| s.unconfirmed_count).sum(),
        summaries: summary_list,
    }
}

#[cfg(test)]
mod monthly_summary_tests {
    use super::*;

    fn item(child_id: i64, final_amount: i64, extended_minutes: i64) -> MonthlyChargeItemInput {
        MonthlyChargeItemInput {
            child_id,
            child_name: format!("園児{}", child_id),
            child_name_kana: format!("エンジ{}", child_id),
            classroom_name: "ばら組".to_string(),
            classroom_sort_order: 1,
            target_date: "2026-04-01".to_string(),
            extended_minutes,
            auto_amount: final_amount,
            adjustment_amount: 0,
            final_amount,
            care_time_category: Some("short".to_string()),
            morning_extended_minutes: 30,
            morning_amount: 100,
            evening_extended_minutes: 60,
            evening_amount: 200,
            is_unconfirmed: true,
        }
    }

    #[test]
    fn summarize_basic_aggregation() {
        let items = vec![
            item(1, 1000, 120),
            item(1, 500, 60),
            item(2, 2000, 180),
        ];
        let out = summarize_monthly_charges(&items);

        assert_eq!(out.summaries.len(), 2);
        let s1 = &out.summaries[0];
        assert_eq!(s1.child_id, 1);
        assert_eq!(s1.extended_days, 2);
        assert_eq!(s1.extended_minutes_total, 180);
        assert_eq!(s1.auto_amount_total, 1500);
        assert_eq!(s1.final_amount_total, 1500);
        assert_eq!(s1.unconfirmed_count, 2);
        assert_eq!(s1.short_days, 2);
        assert_eq!(s1.morning_minutes_total, 60);
        assert_eq!(s1.morning_amount_total, 200);
        assert_eq!(s1.evening_minutes_total, 120);
        assert_eq!(s1.evening_amount_total, 400);

        let s2 = &out.summaries[1];
        assert_eq!(s2.child_id, 2);
        assert_eq!(s2.extended_days, 1);
        assert_eq!(s2.final_amount_total, 2000);

        assert_eq!(out.total_extended_days, 3);
        assert_eq!(out.total_extended_minutes, 360);
        assert_eq!(out.total_auto_amount, 3500);
        assert_eq!(out.total_final_amount, 3500);
        assert_eq!(out.total_unconfirmed_count, 3);
    }

    #[test]
    fn summarize_zero_amount_not_counted_as_extended_day() {
        let items = vec![item(1, 0, 0)];
        let out = summarize_monthly_charges(&items);
        assert_eq!(out.summaries[0].extended_days, 0);
        assert_eq!(out.total_extended_days, 0);
    }

    #[test]
    fn summarize_sorting_by_classroom_then_kana_then_id() {
        let items = vec![
            MonthlyChargeItemInput {
                child_id: 2,
                child_name: "園児B".to_string(),
                child_name_kana: "エンジビ".to_string(),
                classroom_name: "ばら組".to_string(),
                classroom_sort_order: 1,
                target_date: "2026-04-01".to_string(),
                extended_minutes: 0,
                auto_amount: 0,
                adjustment_amount: 0,
                final_amount: 0,
                care_time_category: None,
                morning_extended_minutes: 0,
                morning_amount: 0,
                evening_extended_minutes: 0,
                evening_amount: 0,
                is_unconfirmed: false,
            },
            MonthlyChargeItemInput {
                child_id: 1,
                child_name: "園児A".to_string(),
                child_name_kana: "エンジア".to_string(),
                classroom_name: "ばら組".to_string(),
                classroom_sort_order: 1,
                target_date: "2026-04-01".to_string(),
                extended_minutes: 0,
                auto_amount: 0,
                adjustment_amount: 0,
                final_amount: 0,
                care_time_category: None,
                morning_extended_minutes: 0,
                morning_amount: 0,
                evening_extended_minutes: 0,
                evening_amount: 0,
                is_unconfirmed: false,
            },
        ];
        let out = summarize_monthly_charges(&items);
        assert_eq!(out.summaries[0].child_id, 1); // "エンジア" < "エンジビ"
        assert_eq!(out.summaries[1].child_id, 2);
    }

    #[test]
    fn summarize_empty_input() {
        let out = summarize_monthly_charges(&[]);
        assert!(out.summaries.is_empty());
        assert_eq!(out.total_extended_days, 0);
        assert_eq!(out.total_final_amount, 0);
    }
}

// R2-13: 月次延長保育CSV出力 (build_extended_care_monthly_csv)
// Python実装と同一の列順・BOM付きUTF-8のCSVを生成する。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonthlyCsvRowInput {
    pub month: String,
    pub child_id: i64,
    pub child_name: String,
    pub child_name_kana: String,
    pub classroom_name: String,
    pub extended_days: i64,
    pub extended_minutes_total: i64,
    pub auto_amount_total: i64,
    pub adjustment_amount_total: i64,
    pub final_amount_total: i64,
    pub unconfirmed_count: i64,
    pub standard_days: i64,
    pub short_days: i64,
    pub morning_minutes_total: i64,
    pub morning_amount_total: i64,
    pub evening_minutes_total: i64,
    pub evening_amount_total: i64,
}

pub fn build_extended_care_monthly_csv(rows_json: &str) -> Result<Vec<u8>, String> {
    let rows: Vec<MonthlyCsvRowInput> = serde_json::from_str(rows_json)
        .map_err(|e| format!("CSV 行データの形式が正しくありません。: {}", e))?;

    let mut buffer: Vec<u8> = Vec::new();

    // BOM (UTF-8: 0xEF 0xBB 0xBF)
    buffer.extend_from_slice(&[0xEF, 0xBB, 0xBF]);

    // ヘッダ行
    let header = [
        "対象月", "園児ID", "園児名", "園児名カナ", "クラス", "延長回数", "延長分数合計",
        "自動計算額合計", "調整額合計", "確定額合計", "未確認件数", "保育標準時間日数",
        "保育短時間日数", "朝延長分数合計", "朝延長金額合計", "夕延長分数合計", "夕延長金額合計",
    ];
    buffer.extend_from_slice(header.join(",").as_bytes());
    buffer.extend_from_slice(b"\r\n");

    // データ行
    for row in &rows {
        let values = [
            sanitize_csv_field(&row.month),
            row.child_id.to_string(),
            sanitize_csv_field(&row.child_name),
            sanitize_csv_field(&row.child_name_kana),
            sanitize_csv_field(&row.classroom_name),
            row.extended_days.to_string(),
            row.extended_minutes_total.to_string(),
            row.auto_amount_total.to_string(),
            row.adjustment_amount_total.to_string(),
            row.final_amount_total.to_string(),
            row.unconfirmed_count.to_string(),
            row.standard_days.to_string(),
            row.short_days.to_string(),
            row.morning_minutes_total.to_string(),
            row.morning_amount_total.to_string(),
            row.evening_minutes_total.to_string(),
            row.evening_amount_total.to_string(),
        ];
        // 氏名・クラス名にカンマ・引用符・改行が含まれても列がずれないよう、Python `csv.writer` と同じ RFC 4180 クォートを適用する。
        let line = values
            .iter()
            .map(|v| crate::tabular::csv_quote_field(v))
            .collect::<Vec<_>>()
            .join(",");
        buffer.extend_from_slice(line.as_bytes());
        buffer.extend_from_slice(b"\r\n");
    }

    Ok(buffer)
}

// R2-17: 請求転記プレビュー集計・手動明細競合検出 (evaluate_billing_transfer_preview)
// Python の extended_care_billing_transfer_service.build_extended_care_transfer_preview の
// 純粋集計ロジックを Rust で再現（DB アクセス部分は呼び出し側で別途実施）。

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferPreviewChargeInput {
    pub final_amount: i64,
    pub extended_minutes: i64,
    pub billing_charge_line_id: Option<i64>,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferPreviewLineInput {
    pub amount: i64,
    pub source_type: String,
    pub is_locked: bool,
    pub id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferPreviewChildInput {
    pub child_id: i64,
    pub child_name: String,
    pub classroom_name: String,
    pub family_id: Option<i64>,
    pub charges: Vec<TransferPreviewChargeInput>,
    pub existing_line: Option<TransferPreviewLineInput>,
    pub manual_lines_amount: i64,
    #[serde(default)]
    pub child_found: Option<bool>,
    #[serde(default)]
    pub manual_lines_count: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TransferPreviewChildOutput {
    pub child_id: i64,
    pub child_name: String,
    pub classroom_name: String,
    pub family_id: Option<i64>,
    pub charge_count: i64,
    pub extended_minutes: i64,
    pub target_amount: i64,
    pub current_amount: i64,
    pub difference: i64,
    pub state: String,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferPreviewInput {
    pub children: Vec<TransferPreviewChildInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TransferPreviewOutput {
    pub child_rows: Vec<TransferPreviewChildOutput>,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub target_charge_count: i64,
    pub target_child_count: i64,
    pub target_amount: i64,
    pub current_amount: i64,
}

fn format_comma_i64(value: i64) -> String {
    let neg = value < 0;
    let s = value.unsigned_abs().to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3 + 1);
    if neg {
        out.push('-');
    }
    for (idx, ch) in s.chars().enumerate() {
        if idx > 0 && (s.len() - idx) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn evaluate_billing_transfer_preview(input: &TransferPreviewInput) -> TransferPreviewOutput {
    let mut errors: Vec<String> = Vec::new();
    let warnings: Vec<String> = Vec::new();
    let mut child_rows: Vec<TransferPreviewChildOutput> = Vec::new();

    let mut target_charge_count: i64 = 0;
    let mut target_amount: i64 = 0;
    let mut current_amount: i64 = 0;

    let mut sorted_children: Vec<&TransferPreviewChildInput> =
        input.children.iter().collect();
    sorted_children.sort_by_key(|c| c.child_id);

    for child in &sorted_children {
        let mut row_errors: Vec<String> = Vec::new();

        let is_child_found = child.child_found.unwrap_or(!child.child_name.is_empty());
        if !is_child_found {
            row_errors.push("園児情報が見つかりません。".to_string());
        } else if child.family_id.is_none() {
            row_errors.push("家族情報が設定されていません。".to_string());
        }

        // 既存明細の妥当性チェック
        if let Some(line) = &child.existing_line {
            if line.source_type != "extension_auto" || !line.is_locked {
                row_errors.push("既存の転送明細の状態が不正です。".to_string());
            }
        }

        // 手入力明細の競合チェック
        let has_manual_conflict = child
            .manual_lines_count
            .map(|c| c > 0)
            .unwrap_or(child.manual_lines_amount > 0);
        if has_manual_conflict {
            row_errors.push(format!(
                "手入力の延長保育料 {}円と競合しています。",
                format_comma_i64(child.manual_lines_amount)
            ));
        }

        // 転送済み料金の整合性チェック
        for charge in &child.charges {
            if let Some(line_id) = charge.billing_charge_line_id {
                let mismatch = match &child.existing_line {
                    None => true,
                    Some(existing) => existing.id != Some(line_id),
                };
                if mismatch {
                    row_errors.push("別の請求明細に転送済みの料金が含まれています。".to_string());
                    break;
                }
            }
        }

        // 集計
        let charge_count = child.charges.len() as i64;
        let extended_minutes: i64 = child.charges.iter().map(|c| c.extended_minutes).sum();
        let target_amount_child: i64 = child
            .charges
            .iter()
            .filter(|c| {
                c.status == "confirmed" || c.status == "manual_adjusted"
            })
            .map(|c| c.final_amount)
            .sum();
        let current_amount_child = child
            .existing_line
            .as_ref()
            .map(|l| l.amount)
            .unwrap_or(0);

        let all_linked = child
            .existing_line
            .as_ref()
            .and_then(|l| l.id)
            .map(|eid| {
                child
                    .charges
                    .iter()
                    .all(|c| c.billing_charge_line_id == Some(eid))
            })
            .unwrap_or(false);

        let state = if !row_errors.is_empty() {
            "転送不可".to_string()
        } else if child.existing_line.is_none() {
            "新規".to_string()
        } else if target_amount_child == current_amount_child && all_linked {
            "変更なし".to_string()
        } else {
            "更新".to_string()
        };

        child_rows.push(TransferPreviewChildOutput {
            child_id: child.child_id,
            child_name: child.child_name.clone(),
            classroom_name: child.classroom_name.clone(),
            family_id: child.family_id,
            charge_count,
            extended_minutes,
            target_amount: target_amount_child,
            current_amount: current_amount_child,
            difference: target_amount_child - current_amount_child,
            state,
            errors: row_errors.clone(),
        });

        errors.extend(row_errors);

        target_charge_count += charge_count;
        target_amount += target_amount_child;
        current_amount += current_amount_child;
    }

    if child_rows.is_empty() && errors.is_empty() {
        errors.push("転送対象の延長保育料金がありません。".to_string());
    }

    let target_child_count = child_rows.len() as i64;

    TransferPreviewOutput {
        child_rows,
        errors,
        warnings,
        target_charge_count,
        target_child_count,
        target_amount,
        current_amount,
    }
}

// CSV 数式インジェクション対策（Python の sanitize_csv_cell と同等）。
fn sanitize_csv_field(value: &str) -> String {
    let trimmed = value.trim_start();
    let starts_with_formula = matches!(
        trimmed.chars().next(),
        Some('=') | Some('+') | Some('-') | Some('@') | Some('\t') | Some('\r')
    );
    if !starts_with_formula {
        return value.to_string();
    }
    let binding = value.replace(',', "");
    let cleaned = binding.trim();
    if cleaned.parse::<f64>().is_ok() {
        return value.to_string();
    }
    format!("'{}", value)
}

#[cfg(test)]
mod monthly_csv_tests {
    use super::*;

    fn csv_row() -> MonthlyCsvRowInput {
        MonthlyCsvRowInput {
            month: "2026-04".to_string(),
            child_id: 1,
            child_name: "園児A".to_string(),
            child_name_kana: "エンジア".to_string(),
            classroom_name: "ばら組".to_string(),
            extended_days: 5,
            extended_minutes_total: 300,
            auto_amount_total: 5000,
            adjustment_amount_total: 0,
            final_amount_total: 5000,
            unconfirmed_count: 2,
            standard_days: 3,
            short_days: 2,
            morning_minutes_total: 90,
            morning_amount_total: 300,
            evening_minutes_total: 210,
            evening_amount_total: 700,
        }
    }

    #[test]
    fn csv_has_bom_and_header() {
        let rows = vec![csv_row()];
        let rows_json = serde_json::to_string(&rows).unwrap();
        let out = build_extended_care_monthly_csv(&rows_json).unwrap();
        let s = String::from_utf8(out.clone()).unwrap();

        // BOM の確認
        assert!(s.starts_with('\u{FEFF}'));

        // ヘッダ行の列順確認
        let header_line = s.lines().next().unwrap();
        assert!(header_line.contains("対象月"));
        assert!(header_line.contains("園児ID"));
        assert!(header_line.contains("園児名"));
        assert!(header_line.contains("園児名カナ"));
        assert!(header_line.contains("クラス"));
        assert!(header_line.contains("延長回数"));
        assert!(header_line.contains("延長分数合計"));
        assert!(header_line.contains("自動計算額合計"));
        assert!(header_line.contains("調整額合計"));
        assert!(header_line.contains("確定額合計"));
        assert!(header_line.contains("未確認件数"));
        assert!(header_line.contains("保育標準時間日数"));
        assert!(header_line.contains("保育短時間日数"));
        assert!(header_line.contains("朝延長分数合計"));
        assert!(header_line.contains("朝延長金額合計"));
        assert!(header_line.contains("夕延長分数合計"));
        assert!(header_line.contains("夕延長金額合計"));

        // データ行に数値が含まれる
        assert!(s.contains("1"));
        assert!(s.contains("5"));
        assert!(s.contains("300"));
        assert!(s.contains("5000"));
    }

    #[test]
    fn csv_uses_crlf() {
        let rows = vec![csv_row(), csv_row()];
        let rows_json = serde_json::to_string(&rows).unwrap();
        let out = build_extended_care_monthly_csv(&rows_json).unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(s.ends_with("\r\n"));
        let crlf_count = s.match_indices("\r\n").count();
        assert_eq!(crlf_count, 3);
    }

    #[test]
    fn csv_sanitizes_formula_injection() {
        let mut row = csv_row();
        row.child_name = "=1+1".to_string();
        let rows = vec![row];
        let rows_json = serde_json::to_string(&rows).unwrap();
        let out = build_extended_care_monthly_csv(&rows_json).unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(s.contains("'=1+1"));
    }

    #[test]
    fn csv_empty_rows() {
        let rows_json = "[]".to_string();
        let out = build_extended_care_monthly_csv(&rows_json).unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(s.starts_with('\u{FEFF}'));
        assert!(s.contains("対象月"));
        let lines: Vec<&str> = s.lines().collect();
        assert_eq!(lines.len(), 1);
    }

    #[test]
    fn csv_invalid_json_error() {
        let err = build_extended_care_monthly_csv("not json").unwrap_err();
        assert!(err.contains("形式が正しくありません"));
    }
}

// R2-17: 請求転記プレビュー集計の単体テスト
#[cfg(test)]
mod transfer_preview_tests {
    use super::*;

    fn charge(final_amount: i64, extended_minutes: i64, status: &str) -> TransferPreviewChargeInput {
        TransferPreviewChargeInput {
            final_amount,
            extended_minutes,
            billing_charge_line_id: None,
            status: status.to_string(),
        }
    }

    fn line(amount: i64, source_type: &str, is_locked: bool, id: Option<i64>) -> TransferPreviewLineInput {
        TransferPreviewLineInput {
            amount,
            source_type: source_type.to_string(),
            is_locked,
            id,
        }
    }

    fn child(
        child_id: i64,
        child_name: &str,
        family_id: Option<i64>,
        charges: Vec<TransferPreviewChargeInput>,
        existing_line: Option<TransferPreviewLineInput>,
        manual_lines_amount: i64,
    ) -> TransferPreviewChildInput {
        TransferPreviewChildInput {
            child_id,
            child_name: child_name.to_string(),
            classroom_name: "ばら組".to_string(),
            family_id,
            charges,
            existing_line,
            manual_lines_amount,
            child_found: None,
            manual_lines_count: None,
        }
    }

    #[test]
    fn transfer_preview_new_child() {
        let input = TransferPreviewInput {
            children: vec![child(
                1,
                "園児A",
                Some(10),
                vec![charge(5000, 300, "confirmed")],
                None,
                0,
            )],
        };
        let out = evaluate_billing_transfer_preview(&input);
        assert!(out.errors.is_empty());
        assert_eq!(out.child_rows.len(), 1);
        let row = &out.child_rows[0];
        assert_eq!(row.state, "新規");
        assert_eq!(row.target_amount, 5000);
        assert_eq!(row.current_amount, 0);
        assert_eq!(row.difference, 5000);
        assert_eq!(row.charge_count, 1);
        assert_eq!(row.extended_minutes, 300);
        assert_eq!(out.target_charge_count, 1);
        assert_eq!(out.target_child_count, 1);
        assert_eq!(out.target_amount, 5000);
        assert_eq!(out.current_amount, 0);
    }

    #[test]
    fn transfer_preview_no_changes() {
        let mut linked_charge = charge(5000, 300, "confirmed");
        linked_charge.billing_charge_line_id = Some(100);
        let input = TransferPreviewInput {
            children: vec![child(
                1,
                "園児A",
                Some(10),
                vec![linked_charge],
                Some(line(5000, "extension_auto", true, Some(100))),
                0,
            )],
        };
        let out = evaluate_billing_transfer_preview(&input);
        assert!(out.errors.is_empty());
        assert_eq!(out.child_rows[0].state, "変更なし");
        assert_eq!(out.child_rows[0].difference, 0);
    }

    #[test]
    fn transfer_preview_update() {
        let input = TransferPreviewInput {
            children: vec![child(
                1,
                "園児A",
                Some(10),
                vec![charge(6000, 300, "confirmed")],
                Some(line(5000, "extension_auto", true, Some(100))),
                0,
            )],
        };
        let out = evaluate_billing_transfer_preview(&input);
        assert_eq!(out.child_rows[0].state, "更新");
        assert_eq!(out.child_rows[0].difference, 1000);
    }

    #[test]
    fn transfer_preview_manual_line_conflict() {
        let input = TransferPreviewInput {
            children: vec![child(
                1,
                "園児A",
                Some(10),
                vec![charge(5000, 300, "confirmed")],
                None,
                3000,
            )],
        };
        let out = evaluate_billing_transfer_preview(&input);
        assert!(!out.errors.is_empty());
        assert_eq!(out.child_rows[0].state, "転送不可");
        assert!(out.child_rows[0].errors.iter().any(|e| e.contains("手入力")));
    }

    #[test]
    fn transfer_preview_existing_line_invalid_state() {
        let input = TransferPreviewInput {
            children: vec![child(
                1,
                "園児A",
                Some(10),
                vec![charge(5000, 300, "confirmed")],
                Some(line(5000, "manual", false, Some(100))),
                0,
            )],
        };
        let out = evaluate_billing_transfer_preview(&input);
        assert_eq!(out.child_rows[0].state, "転送不可");
        assert!(out.child_rows[0].errors.iter().any(|e| e.contains("状態が不正")));
    }

    #[test]
    fn transfer_preview_missing_family_info() {
        let input = TransferPreviewInput {
            children: vec![child(
                1,
                "園児A",
                None,
                vec![charge(5000, 300, "confirmed")],
                None,
                0,
            )],
        };
        let out = evaluate_billing_transfer_preview(&input);
        assert_eq!(out.child_rows[0].state, "転送不可");
        assert!(out.child_rows[0].errors.iter().any(|e| e.contains("家族情報")));
    }

    #[test]
    fn transfer_preview_empty_input() {
        let input = TransferPreviewInput { children: vec![] };
        let out = evaluate_billing_transfer_preview(&input);
        assert!(!out.errors.is_empty());
        assert_eq!(out.target_charge_count, 0);
        assert_eq!(out.target_amount, 0);
    }

    #[test]
    fn transfer_preview_excluded_charges_not_counted() {
        let input = TransferPreviewInput {
            children: vec![child(
                1,
                "園児A",
                Some(10),
                vec![charge(0, 0, "excluded")],
                None,
                0,
            )],
        };
        let out = evaluate_billing_transfer_preview(&input);
        assert_eq!(out.child_rows[0].target_amount, 0);
        assert_eq!(out.target_amount, 0);
    }

    #[test]
    fn transfer_preview_multiple_children_sorted() {
        let input = TransferPreviewInput {
            children: vec![
                child(2, "園児B", Some(20), vec![charge(3000, 100, "confirmed")], None, 0),
                child(1, "園児A", Some(10), vec![charge(5000, 300, "confirmed")], None, 0),
            ],
        };
        let out = evaluate_billing_transfer_preview(&input);
        assert_eq!(out.child_rows.len(), 2);
        assert_eq!(out.child_rows[0].child_id, 1);
        assert_eq!(out.child_rows[1].child_id, 2);
        assert_eq!(out.target_amount, 8000);
    }
}
