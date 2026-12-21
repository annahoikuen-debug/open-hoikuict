//! アンケートルール（Phase R6: R6-07〜R6-08）。
//!
//! 対応元: `survey_service.py` の `survey_effective_status_key` / `closes_soon` /
//! `survey_matches_parent_targets` / `validate_survey_definition` /
//! `normalize_question_specs` / `sanitize_csv_header_label`。

use crate::primitives::SimpleDate;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use serde::{Deserialize, Serialize};

// ============================================================================
// R6-07: survey_effective_status_key / closes_soon / survey_matches_parent_targets
// ============================================================================

/// ISO 日時 ("YYYY-MM-DDTHH:MM:SS...") または日付 ("YYYY-MM-DD") を UNIX エポック秒に変換する。
fn parse_iso_datetime_seconds(raw: &str) -> Option<i64> {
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
        let core = tp
            .split(['Z', '+', '-'])
            .next()
            .unwrap_or(tp)
            .split('.')
            .next()
            .unwrap_or(tp);
        let mut it = core.split(':');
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
    let unix_epoch_ord = SimpleDate { year: 1970, month: 1, day: 1 }.to_ordinal_days();
    let days = date.to_ordinal_days() - unix_epoch_ord;
    Some(days * 86_400 + (hour as i64) * 3_600 + (minute as i64) * 60 + (second as i64))
}

/// アンケートの実効ステータスキーを返す（Python `survey_effective_status_key` 等価）。
/// 戻り値: "draft" / "closed" / "scheduled" / "published"
pub fn survey_effective_status_key(
    status: &str,
    opens_at_iso: Option<&str>,
    closes_at_iso: Option<&str>,
    now_iso: Option<&str>,
) -> String {
    if status == "draft" {
        return "draft".to_string();
    }
    if status == "closed" {
        return "closed".to_string();
    }

    let now_secs = match now_iso.and_then(parse_iso_datetime_seconds) {
        Some(s) => s,
        None => return status.to_string(),
    };

    // opens_at が未来なら "scheduled"
    if let Some(opens_at_secs) = opens_at_iso.and_then(parse_iso_datetime_seconds) {
        if opens_at_secs > now_secs {
            return "scheduled".to_string();
        }
    }

    // closes_at が過去なら "closed"
    if let Some(closes_at_secs) = closes_at_iso.and_then(parse_iso_datetime_seconds) {
        if closes_at_secs < now_secs {
            return "closed".to_string();
        }
    }

    "published".to_string()
}

/// 締切が 3 日以内に迫っているかを返す（Python `closes_soon` 等価）。
pub fn closes_soon(closes_at_iso: Option<&str>, now_iso: Option<&str>) -> bool {
    let Some(closes_at_secs) = closes_at_iso.and_then(parse_iso_datetime_seconds) else {
        return false;
    };
    let Some(now_secs) = now_iso.and_then(parse_iso_datetime_seconds) else {
        return false;
    };
    // current <= closes_at <= current + 3 days
    closes_at_secs >= now_secs && closes_at_secs <= now_secs + 3 * 86_400
}

/// 保護者向けアンケートの対象マッチング（Python `survey_matches_parent_targets` 等価）。
/// targets: JSON 文字列（[{ "target_type": "all"|"classroom"|"child", "target_value": "..." }]）
/// parent_child_ids: カンマ区切りの子IDリスト
/// parent_classroom_ids: カンマ区切りのクラスIDリスト
pub fn survey_matches_parent_targets(
    targets_json: &str,
    parent_child_ids: &str,
    parent_classroom_ids: &str,
) -> bool {
    let targets: Vec<serde_json::Value> = match serde_json::from_str(targets_json) {
        Ok(v) => v,
        Err(_) => return false,
    };

    let child_ids: std::collections::HashSet<i32> = parent_child_ids
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    let classroom_ids: std::collections::HashSet<i32> = parent_classroom_ids
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect();

    for target in targets {
        let target_type = target.get("target_type").and_then(|v| v.as_str()).unwrap_or("");
        let target_value = target.get("target_value").and_then(|v| v.as_str()).unwrap_or("");

        match target_type {
            "all" => return true,
            "classroom" => {
                if let Ok(value) = target_value.parse::<i32>() {
                    if classroom_ids.contains(&value) {
                        return true;
                    }
                }
            }
            "child" => {
                if let Ok(value) = target_value.parse::<i32>() {
                    if child_ids.contains(&value) {
                        return true;
                    }
                }
            }
            _ => {}
        }
    }
    false
}

// ============================================================================
// R6-08: validate_survey_definition / normalize_question_specs
// ============================================================================

/// 設問タイプのバリデーション結果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SurveyQuestionSpec {
    pub label: String,
    pub description: Option<String>,
    pub question_type: String,
    pub is_required: bool,
    pub options: Vec<String>,
}

/// アンケート定義バリデーション（Python `validate_survey_definition` 等価）。
/// 入力JSON: { title, audience_type, answer_unit, target_type, target_value, questions, opens_at, closes_at }
/// 出力JSON: { errors: [string] }
pub fn validate_survey_definition(payload_json: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct ValidateInput {
        title: String,
        audience_type: String,
        answer_unit: String,
        target_type: String,
        target_value: Option<String>,
        questions: Vec<serde_json::Value>,
        opens_at: Option<String>,
        closes_at: Option<String>,
    }

    let input: ValidateInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:{e}")))?;

    let mut errors: Vec<String> = Vec::new();

    let title = input.title.trim();
    if title.is_empty() {
        errors.push("タイトルを入力してください。".to_string());
    }
    if title.chars().count() > 255 {
        errors.push("タイトルは255文字以内で入力してください。".to_string());
    }

    // 公開開始・公開終了の比較（ISO 日時比較）
    if let (Some(opens_at), Some(closes_at)) = (&input.opens_at, &input.closes_at) {
        if let (Some(opens_s), Some(closes_s)) = (
            parse_iso_datetime_seconds(opens_at),
            parse_iso_datetime_seconds(closes_at),
        ) {
            if opens_s >= closes_s {
                errors.push("公開開始は公開終了より前にしてください。".to_string());
            }
        }
    }

    // audience_type / answer_unit / target_type の組み合わせチェック
    match input.audience_type.as_str() {
        "parent" => {
            if !matches!(input.answer_unit.as_str(), "family" | "child") {
                errors.push("保護者向けアンケートの回答単位が不正です。".to_string());
            }
            if !matches!(
                input.target_type.as_str(),
                "all" | "classroom" | "child"
            ) {
                errors.push("保護者向けアンケートの対象種別が不正です。".to_string());
            }
        }
        "staff" => {
            if input.answer_unit != "staff_user" {
                errors.push("職員向けアンケートの回答単位は職員単位にしてください。".to_string());
            }
            if !matches!(
                input.target_type.as_str(),
                "all_staff" | "staff_role" | "staff_user"
            ) {
                errors.push("職員向けアンケートの対象種別が不正です。".to_string());
            }
        }
        _ => {}
    }

    // 全体配信では対象値を指定しない
    if matches!(input.target_type.as_str(), "all" | "all_staff") {
        if input.target_value.as_deref().map_or(false, |v| !v.trim().is_empty()) {
            errors.push("全体配信では対象値を指定しないでください。".to_string());
        }
    }

    // 特定対象では対象値が必要
    if matches!(
        input.target_type.as_str(),
        "classroom" | "child" | "staff_role" | "staff_user"
    ) {
        if input.target_value.as_deref().map_or(true, |v| v.trim().is_empty()) {
            errors.push("対象を選択してください。".to_string());
        }
    }

    // 質問チェック
    let mut normalized_questions: Vec<&serde_json::Value> = Vec::new();
    for q in &input.questions {
        if let Some(label) = q.get("label").and_then(|v| v.as_str()) {
            if !label.trim().is_empty() {
                normalized_questions.push(q);
            }
        }
    }
    if normalized_questions.is_empty() {
        errors.push("質問を1件以上入力してください。".to_string());
    }
    for (index, q) in normalized_questions.iter().enumerate() {
        let qt = q.get("question_type").and_then(|v| v.as_str()).unwrap_or("");
        let valid_types = [
            "text_short", "text_long", "single_choice", "multiple_choice", "scale", "yes_no", "date",
        ];
        if !valid_types.contains(&qt) {
            errors.push(format!("質問{}の形式が不正です。", index + 1));
            continue;
        }
        if matches!(qt, "single_choice" | "multiple_choice") {
            let options = q
                .get("options")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| item.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .count()
                })
                .unwrap_or(0);
            if options < 2 {
                errors.push(format!("質問{}は選択肢を2件以上入力してください。", index + 1));
            }
        }
    }

    let output = serde_json::json!({ "errors": errors });
    Ok(serde_json::to_string(&output).map_err(|e| PyValueError::new_err(e.to_string()))?)
}

/// 設問定義の正規化（Python `normalize_question_specs` 等価）。
/// 入力JSON: [{ label, description, question_type, is_required, options }, ...]
/// 出力JSON: [{ label, description, question_type, is_required, options }, ...]
pub fn normalize_question_specs(specs_json: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct QuestionSpecInput {
        label: Option<String>,
        description: Option<String>,
        question_type: Option<String>,
        is_required: Option<bool>,
        options: Option<Vec<String>>,
    }

    let specs: Vec<QuestionSpecInput> = serde_json::from_str(specs_json)
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:{e}")))?;

    let valid_types = [
        "text_short", "text_long", "single_choice", "multiple_choice", "scale", "yes_no", "date",
    ];

    let mut normalized: Vec<serde_json::Value> = Vec::new();
    for spec in specs {
        let label = match &spec.label {
            Some(l) => l.trim().to_string(),
            None => continue,
        };
        if label.is_empty() {
            continue;
        }

        let question_type = match &spec.question_type {
            Some(qt) if valid_types.contains(&qt.as_str()) => qt.clone(),
            _ => "text_short".to_string(),
        };

        let description = spec
            .description
            .as_deref()
            .map(|d| d.trim().to_string())
            .filter(|d| !d.is_empty());

        let options = spec
            .options
            .unwrap_or_default()
            .into_iter()
            .map(|item| item.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect::<Vec<String>>();

        normalized.push(serde_json::json!({
            "label": label,
            "description": description,
            "question_type": question_type,
            "is_required": spec.is_required.unwrap_or(false),
            "options": options,
        }));
    }

    Ok(serde_json::to_string(&normalized).map_err(|e| PyValueError::new_err(e.to_string()))?)
}

/// CSVヘッダラベルの無害化（Python `sanitize_csv_header_label` 等価）。
pub fn sanitize_csv_header_label(label: &str) -> String {
    let value = unicodedata_normalize_nfkc(label);
    let value = value.replace('\n', " ").replace('\t', " ").replace(',', " ");
    let value = regex_replace_non_word(&value);
    let value = regex_collapse_spaces_and_underscores(&value);
    let value = value.trim_matches(|c| c == '_' || c == ' ');
    let truncated: String = if value.chars().count() > 40 {
        value
            .chars()
            .take(40)
            .collect::<String>()
            .trim_matches(|c| c == '_' || c == ' ')
            .to_string()
    } else {
        value.to_string()
    };
    if truncated.is_empty() {
        return "question".to_string();
    }
    truncated
}

/// 回答値検証（必須・単一選択・複数選択・自由記述長上限）。
pub fn validate_survey_answer_value(
    question_type: &str,
    is_required: bool,
    options: &[String],
    value: Option<&str>,
    selected_values: &[String],
    max_text_len: usize,
) -> Result<(), String> {
    match question_type {
        "single_choice" | "yes_no" => {
            let trimmed = value.unwrap_or("").trim();
            if is_required && trimmed.is_empty() {
                return Err("必須項目です。".to_string());
            }
            if !trimmed.is_empty() && !options.is_empty() && !options.iter().any(|o| o == trimmed) {
                return Err("選択肢にない値です。".to_string());
            }
        }
        "multiple_choice" => {
            let cleaned: Vec<&str> = selected_values
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();
            if is_required && cleaned.is_empty() {
                return Err("1つ以上選択してください。".to_string());
            }
            if !options.is_empty() && cleaned.iter().any(|v| !options.iter().any(|o| o == v)) {
                return Err("選択肢にない値が含まれています。".to_string());
            }
        }
        _ => {
            let trimmed = value.unwrap_or("").trim();
            if is_required && trimmed.is_empty() {
                return Err("必須項目です。".to_string());
            }
            if max_text_len > 0 && trimmed.chars().count() > max_text_len {
                return Err(format!("{max_text_len}文字以内で入力してください。"));
            }
        }
    }
    Ok(())
}

// ---- ヘルパー（Rust 標準ライブラリのみで unicodedata / re の代替） ----

fn unicodedata_normalize_nfkc(s: &str) -> String {
    // 全角ASCII（！〜～）および全角スペースを半角へ正規化する。
    s.chars()
        .map(|c| match c {
            '\u{3000}' => ' ',
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
            _ => c,
        })
        .collect()
}

fn regex_replace_non_word(s: &str) -> String {
    // \w, \u3040-\u30ff, \u3400-\u9fff, 空白 以外を "_" に置換
    s.chars()
        .map(|c| {
            if c.is_alphanumeric()
                || c == '_'
                || matches!(c, '\u{3040}'..='\u{30ff}')
                || matches!(c, '\u{3400}'..='\u{9fff}')
                || c.is_whitespace()
            {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn regex_collapse_spaces_and_underscores(s: &str) -> String {
    let mut result = String::new();
    let mut prev_was_separator = false;
    for c in s.chars() {
        if c.is_whitespace() || c == '_' {
            if !prev_was_separator {
                result.push('_');
                prev_was_separator = true;
            }
        } else {
            result.push(c);
            prev_was_separator = false;
        }
    }
    result
}

// ============================================================================
// PyO3 公開関数（R6-09）
// ============================================================================

#[pyfunction]
pub fn survey_evaluate_status_json(
    status: &str,
    opens_at_iso: Option<&str>,
    closes_at_iso: Option<&str>,
    now_iso: Option<&str>,
) -> PyResult<String> {
    let key = survey_effective_status_key(status, opens_at_iso, closes_at_iso, now_iso);
    Ok(serde_json::to_string(&key).map_err(|e| PyValueError::new_err(e.to_string()))?)
}

#[pyfunction]
pub fn survey_closes_soon_json(closes_at_iso: Option<&str>, now_iso: Option<&str>) -> PyResult<String> {
    let soon = closes_soon(closes_at_iso, now_iso);
    Ok(serde_json::to_string(&soon).map_err(|e| PyValueError::new_err(e.to_string()))?)
}

#[pyfunction]
pub fn survey_matches_parent_targets_json(
    targets_json: &str,
    parent_child_ids: &str,
    parent_classroom_ids: &str,
) -> PyResult<String> {
    let matched = survey_matches_parent_targets(targets_json, parent_child_ids, parent_classroom_ids);
    Ok(serde_json::to_string(&matched).map_err(|e| PyValueError::new_err(e.to_string()))?)
}

#[pyfunction]
pub fn survey_validate_definition_json(payload_json: &str) -> PyResult<String> {
    validate_survey_definition(payload_json)
}

#[pyfunction]
pub fn survey_normalize_questions_json(specs_json: &str) -> PyResult<String> {
    normalize_question_specs(specs_json)
}

#[pyfunction]
pub fn survey_sanitize_csv_header(label: &str) -> PyResult<String> {
    Ok(sanitize_csv_header_label(label))
}

// ============================================================================
// 単体テスト
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_survey_effective_status_key_draft() {
        assert_eq!(
            survey_effective_status_key("draft", None, None, None),
            "draft"
        );
    }

    #[test]
    fn test_survey_effective_status_key_closed() {
        assert_eq!(
            survey_effective_status_key("closed", None, None, None),
            "closed"
        );
    }

    #[test]
    fn test_survey_effective_status_key_scheduled() {
        // 公開開始が未来
        assert_eq!(
            survey_effective_status_key("published", Some("2026-12-25"), None, Some("2026-12-19")),
            "scheduled"
        );
    }

    #[test]
    fn test_survey_effective_status_key_published() {
        // 公開開始が過去、締切が未来
        assert_eq!(
            survey_effective_status_key("published", Some("2026-12-01"), Some("2026-12-31"), Some("2026-12-19")),
            "published"
        );
    }

    #[test]
    fn test_survey_effective_status_key_expired() {
        // 締切が過去
        assert_eq!(
            survey_effective_status_key("published", Some("2026-12-01"), Some("2026-12-10"), Some("2026-12-19")),
            "closed"
        );
    }

    #[test]
    fn test_closes_soon_within_3_days() {
        assert!(closes_soon(Some("2026-12-22"), Some("2026-12-19")));
        assert!(closes_soon(Some("2026-12-19"), Some("2026-12-19")));
    }

    #[test]
    fn test_closes_soon_outside_3_days() {
        assert!(!closes_soon(Some("2026-12-23"), Some("2026-12-19")));
        assert!(!closes_soon(None, Some("2026-12-19")));
    }

    #[test]
    fn test_survey_matches_parent_targets_all() {
        let targets = r#"[{"target_type":"all","target_value":null}]"#;
        assert!(survey_matches_parent_targets(targets, "", ""));
    }

    #[test]
    fn test_survey_matches_parent_targets_classroom() {
        let targets = r#"[{"target_type":"classroom","target_value":"5"}]"#;
        assert!(survey_matches_parent_targets(targets, "", "5"));
        assert!(!survey_matches_parent_targets(targets, "", "3"));
    }

    #[test]
    fn test_survey_matches_parent_targets_child() {
        let targets = r#"[{"target_type":"child","target_value":"10"}]"#;
        assert!(survey_matches_parent_targets(targets, "10", ""));
        assert!(!survey_matches_parent_targets(targets, "11", ""));
    }

    #[test]
    fn test_validate_survey_definition_empty_title() {
        let payload = r#"{"title":"","audience_type":"parent","answer_unit":"family","target_type":"all","target_value":null,"questions":[],"opens_at":null,"closes_at":null}"#;
        let result = validate_survey_definition(payload).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&result).unwrap();
        let errors = parsed.get("errors").unwrap().as_array().unwrap();
        assert!(!errors.is_empty());
        assert!(errors.iter().any(|e| e.as_str().unwrap().contains("タイトル")));
    }

    #[test]
    fn test_validate_survey_definition_no_questions() {
        let payload = r#"{"title":"テスト","audience_type":"parent","answer_unit":"family","target_type":"all","target_value":null,"questions":[],"opens_at":null,"closes_at":null}"#;
        let result = validate_survey_definition(payload).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&result).unwrap();
        let errors = parsed.get("errors").unwrap().as_array().unwrap();
        assert!(errors.iter().any(|e| e.as_str().unwrap().contains("質問")));
    }

    #[test]
    fn test_normalize_question_specs() {
        let specs = r#"[{"label":"  名前  ","question_type":"text_short","is_required":true,"options":[]},{"label":"","question_type":"text_long","is_required":false,"options":[]}]"#;
        let result = normalize_question_specs(specs).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&result).unwrap();
        let arr = parsed.as_array().unwrap();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0].get("label").unwrap().as_str().unwrap(), "名前");
        assert!(arr[0].get("is_required").unwrap().as_bool().unwrap());
    }

    #[test]
    fn test_sanitize_csv_header_label() {
        assert_eq!(sanitize_csv_header_label("  名前（フルネーム）  "), "名前_フルネーム");
        assert_eq!(sanitize_csv_header_label(""), "question");
        assert_eq!(sanitize_csv_header_label("   "), "question");
        let long = "a".repeat(50);
        let result = sanitize_csv_header_label(&long);
        assert!(result.chars().count() <= 40);
        // 日本語40文字超でも UTF-8 境界パニックせず 40 文字以下に収まる
        let long_jp = "あ".repeat(50);
        let jp_result = sanitize_csv_header_label(&long_jp);
        assert_eq!(jp_result.chars().count(), 40);
    }

    #[test]
    fn test_validate_survey_answer_value() {
        let opts = vec!["A".to_string(), "B".to_string()];
        assert!(validate_survey_answer_value("single_choice", true, &opts, Some("A"), &[], 100).is_ok());
        assert!(validate_survey_answer_value("single_choice", true, &opts, Some("C"), &[], 100).is_err());
        assert!(validate_survey_answer_value("multiple_choice", true, &opts, None, &[], 100).is_err());
        assert!(validate_survey_answer_value("text_short", true, &[], Some("あいう"), &[], 2).is_err());
    }
}
