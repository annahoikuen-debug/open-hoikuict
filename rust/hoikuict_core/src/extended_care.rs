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
