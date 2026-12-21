//! plan_docs_core（Phase R6: R6-11〜R6-13）。
//!
//! 対応元:
//! - `open-hoikuict/plan_docs/services/bunrei.py` の `_mask_facility_text` / `_facility_row_id`
//! - `open-hoikuict/plan_docs/services/monthly_merge.py` の `merge_cells`
//! - `open-hoikuict/plan_docs/services/daily_export_layout.py` の `_wrap_text_to_lines`
//! - `open-hoikuict/plan_docs/services/monthly_export_layout.py` の `wrapped` / `chunks`

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::collections::HashMap;

// ============================================================================
// R6-11: mask_facility_text / compute_facility_row_id （bunrei.py より移植）
// ============================================================================

/// 施設名・電話番号をマスク化した結果を返す。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaskFacilityTextOutput {
    pub masked_text: String,
    pub masked: bool,
}

/// 文字数（バイト数ではなく）を返すヘルパー。
fn char_count(s: &str) -> usize {
    s.chars().count()
}

/// 先頭 n 文字を返すヘルパー（バイト境界に依存しない）。
fn take_chars(s: &str, n: usize) -> &str {
    s.char_indices()
        .nth(n)
        .map(|(i, _)| &s[..i])
        .unwrap_or(s)
}

/// 末尾から n 文字を除いた部分を返すヘルパー。
fn drop_last_chars(s: &str, n: usize) -> &str {
    let len = char_count(s);
    if n >= len {
        ""
    } else {
        take_chars(s, len - n)
    }
}

/// `_mask_facility_text` の Rust 移植。
///
/// 名前（1〜6 文字の漢字・かな・アルファベット）に「ちゃん/くん/君」が続く場合、
/// 名前の部分を「◯◯」に置換する。7 桁以上の長い電話番号は「◯◯◯」に置換する。
pub fn mask_facility_text(text: &str) -> MaskFacilityTextOutput {
    let mut masked = false;

    // 名前＋敬称パターン：[一-龥ぁ-んァ-ヶ\u{30FC}A-Za-zＡ-Ｚａ-ｚ]{1,6} + (ちゃん|くん|君)
    let name_honorific_re = Regex::new(
        r"(?P<name>[一-龥ぁ-んァ-ヶ\u{30FC}A-Za-zＡ-Ｚａ-ｚ]{1,6})(?P<honorific>ちゃん|くん|君)",
    )
    .expect("invalid regex");

    let mut masked_text = text.to_string();

    // 名前マスク化
    masked_text = name_honorific_re
        .replace_all(masked_text.as_str(), |caps: &regex::Captures| {
            masked = true;
            let name = &caps["name"];
            let honorific = &caps["honorific"];
            let prefix = if char_count(name) > 4 {
                drop_last_chars(name, 3)
            } else if char_count(name) > 3 && "とやがはをにへで".contains(take_chars(name, 1)) {
                take_chars(name, 1)
            } else {
                ""
            };
            format!("{prefix}◯◯{honorific}")
        })
        .to_string();

    // 長い電話番号マスク化
    let long_digits_re = Regex::new(
        r"0[0-9０-９]{1,3}[\-‐ー－—\s]?[0-9０-９]{2,4}[\-‐ー－—\s]?[0-9０-９]{3,4}",
    )
    .expect("invalid regex");
    if long_digits_re.is_match(masked_text.as_str()) {
        masked_text = long_digits_re.replace_all(masked_text.as_str(), "◯◯◯").to_string();
        masked = true;
    }

    MaskFacilityTextOutput { masked_text, masked }
}

/// `_facility_row_id` の Rust 移植。
///
/// `f"{nursery_ref}|{plan_type}|{age_class}|{month or ''}|{item}|{ryoiki or ''}|{text}"`
/// を SHA1 でハッシュし、「fac_」プレフィックス + 先頭 10 文字を返す。
pub fn compute_facility_row_id(
    nursery_ref: &str,
    plan_type: &str,
    age_class: &str,
    month: Option<i32>,
    item: &str,
    ryoiki: Option<&str>,
    text: &str,
) -> String {
    let month_str = month.map_or("".to_string(), |m| m.to_string());
    let ryoiki_str = ryoiki.unwrap_or("");
    let key = format!(
        "{nursery_ref}|{plan_type}|{age_class}|{month_str}|{item}|{ryoiki_str}|{text}"
    );
    let mut hasher = Sha1::new();
    hasher.update(key.as_bytes());
    let result = hasher.finalize();
    let hex = hex::encode(result);
    format!("fac_{}", &hex[..10])
}

// ============================================================================
// R6-12: merge_cells （monthly_merge.py より移植）
// ============================================================================

/// 3-way マージセルの入力レコード。
#[derive(Debug, Clone, Deserialize)]
pub struct MergeCellRecordInput {
    pub owner: String,
    pub fields: HashMap<String, serde_json::Value>,
}

/// `merge_cells` の Rust 移植。
///
/// base / mine / latest の 3 者間でセルをマージし、
/// 競合セル名のリストと自動マージされたセル名のリストを返す。
pub fn merge_cells(
    base_json: &str,
    mine_json: &str,
    latest_json: &str,
) -> PyResult<String> {
    #[derive(Deserialize)]
    struct MergeInput {
        owner: String,
        fields: HashMap<String, serde_json::Value>,
    }

    let base: MergeInput = serde_json::from_str(base_json)
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:base parse error: {e}")))?;
    let mine: MergeInput = serde_json::from_str(mine_json)
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:mine parse error: {e}")))?;
    let latest: MergeInput = serde_json::from_str(latest_json)
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:latest parse error: {e}")))?;

    fn wire_cell_value(record: &MergeInput, key: &str) -> serde_json::Value {
        if key == "@owner" {
            return serde_json::Value::String(record.owner.clone());
        }
        let cell = record.fields.get(key).and_then(|v| v.as_object());
        let body = cell
            .and_then(|m| m.get("body"))
            .cloned()
            .unwrap_or_else(|| serde_json::Value::String(String::new()));
        let origins = cell
            .and_then(|m| m.get("origins"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|o| {
                        let obj = o.as_object()?;
                        if obj.get("kind").and_then(|k| k.as_str()) == Some("ai") {
                            Some(serde_json::json!({
                                "kind": "ai",
                                "token": obj.get("token").cloned().unwrap_or(serde_json::Value::Null),
                            }))
                        } else {
                            Some(serde_json::json!({
                                "source_key": obj.get("source_key").cloned().unwrap_or(serde_json::Value::Null),
                                "phrase_id": obj.get("phrase_id").cloned().unwrap_or(serde_json::Value::Null),
                            }))
                        }
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        serde_json::json!({
            "body": body,
            "origins": origins,
        })
    }

    let mut all_keys: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for key in base.fields.keys() {
        all_keys.insert(key.clone());
    }
    for key in mine.fields.keys() {
        all_keys.insert(key.clone());
    }
    for key in latest.fields.keys() {
        all_keys.insert(key.clone());
    }
    all_keys.insert("@owner".to_string());

    let changed: Vec<String> = all_keys
        .iter()
        .filter(|key| wire_cell_value(&mine, key) != wire_cell_value(&base, key))
        .cloned()
        .collect();

    let remote: Vec<String> = all_keys
        .iter()
        .filter(|key| wire_cell_value(&latest, key) != wire_cell_value(&base, key))
        .cloned()
        .collect();

    let changed_set: std::collections::HashSet<&str> =
        changed.iter().map(|s| s.as_str()).collect();
    let remote_set: std::collections::HashSet<&str> =
        remote.iter().map(|s| s.as_str()).collect();

    let conflicts: Vec<String> = changed_set
        .intersection(&remote_set)
        .filter(|key| wire_cell_value(&mine, key) != wire_cell_value(&latest, key))
        .map(|s| s.to_string())
        .collect();

    let auto_merged: Vec<String> = remote_set
        .difference(&changed_set)
        .map(|s| s.to_string())
        .collect();

    // merged = deepcopy(latest) 然后 mine の changed キーを上書き
    let mut merged_fields: HashMap<String, serde_json::Value> = latest.fields.clone();
    let mut merged_owner = latest.owner.clone();

    for key in &changed {
        if key == "@owner" {
            merged_owner = mine.owner.clone();
        } else if let Some(val) = mine.fields.get(key) {
            merged_fields.insert(key.clone(), val.clone());
        } else {
            merged_fields.remove(key);
        }
    }

    #[derive(Serialize)]
    struct MergeRecordOutput {
        owner: String,
        fields: HashMap<String, serde_json::Value>,
    }

    #[derive(Serialize)]
    struct MergeOutput {
        merged: MergeRecordOutput,
        conflicts: Vec<String>,
        auto_merged: Vec<String>,
    }

    let mut conflicts = conflicts;
    conflicts.sort();
    let mut auto_merged = auto_merged;
    auto_merged.sort();

    let output = MergeOutput {
        merged: MergeRecordOutput {
            owner: merged_owner,
            fields: merged_fields,
        },
        conflicts,
        auto_merged,
    };

    serde_json::to_string(&output)
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:serialize error: {e}")))
}

// ============================================================================
// R6-13: wrap_text_lines / wrapped_chunks （レイアウト より移植）
// ============================================================================

/// `_wrap_text_to_lines` の Rust 移植（daily_export_layout.py）。
///
/// 与えられたテキストを最大幅に収まるよう折り返し、禁則処理を行う。
/// ここでは 1 文字 = 1 幅の簡易モデルを使用する。
pub fn wrap_text_lines(text: &str, max_width: usize) -> Vec<String> {
    if text.is_empty() {
        return vec![];
    }

    let mut lines: Vec<String> = Vec::new();
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let paragraphs: Vec<&str> = normalized.split('\n').collect();

    for para in paragraphs {
        if para.is_empty() {
            lines.push(String::new());
            continue;
        }

        let mut cur_line: String = String::new();
        let trail_chars = "、。，．！？)]）］｝」』】〉》";

        for ch in para.chars() {
            let test_line = format!("{cur_line}{ch}");
            if test_line.chars().count() <= max_width {
                cur_line = test_line;
            } else {
                // 追い出し：行末に句読点類が来る場合はその行に含めて改行
                if trail_chars.contains(ch) && !cur_line.is_empty() {
                    cur_line.push(ch);
                    lines.push(cur_line.clone());
                    cur_line.clear();
                } else {
                    lines.push(cur_line.clone());
                    cur_line = ch.to_string();
                }
            }
        }
        if !cur_line.is_empty() {
            lines.push(cur_line);
        }
    }

    lines
}

/// `wrapped` の Rust 移植（monthly_export_layout.py）。
///
/// `(original_slice, display_line)` のペアリストを返す。
/// span は文字数換算の幅。
pub fn wrapped_chunks(text: &str, span: usize) -> Vec<(String, String)> {
    let width = (span * 10).saturating_sub(9).max(1); // span * COL - 9（簡易）
    let mut result: Vec<(String, String)> = Vec::new();
    let mut raw: String = String::new();
    let mut display: String = String::new();
    let trail_chars = "、。，．！？)]）］｝」』】〉》";
    let lead_chars = "([（［｛「『【〈《";

    for ch in text.chars() {
        if ch == '\n' {
            raw.push(ch);
            result.push((raw.clone(), display.clone()));
            raw.clear();
            display.clear();
        } else if !display.is_empty() && (display.chars().count() + 1) > width {
            let last_opt = display.chars().last();
            if trail_chars.contains(ch)
                || last_opt.map_or(false, |l| lead_chars.contains(l))
            {
                if display.chars().count() > 1 {
                    let last = display.pop().unwrap_or(' ');
                    raw.pop();
                    result.push((raw.clone(), display.clone()));
                    raw = format!("{last}{ch}");
                    display = format!("{last}{ch}");
                } else {
                    result.push((raw.clone(), display.clone()));
                    raw = ch.to_string();
                    display = ch.to_string();
                }
            } else {
                result.push((raw.clone(), display.clone()));
                raw = ch.to_string();
                display = ch.to_string();
            }
        } else {
            raw.push(ch);
            display.push(ch);
        }
    }

    if !raw.is_empty() || result.is_empty() || text.ends_with('\n') {
        result.push((raw, display));
    }

    result
}

/// `chunks` の Rust 移植（monthly_export_layout.py）。
///
/// wrapped の結果を `lines` 行ごとに分割し、各チャンクの raw 部分を結合して返す。
pub fn wrap_chunks(text: &str, span: usize, lines: usize) -> Vec<String> {
    let step = lines.max(1);
    let all_lines = wrapped_chunks(text, span);
    let mut chunks: Vec<String> = Vec::new();
    for i in (0..all_lines.len()).step_by(step) {
        let end = std::cmp::min(i + step, all_lines.len());
        let chunk: String = all_lines[i..end]
            .iter()
            .map(|(raw, _)| raw.clone())
            .collect();
        chunks.push(chunk);
    }
    chunks
}

// ============================================================================
// PyO3 ワッパー関数（JSON 境界）
// ============================================================================

/// `mask_facility_text` の PyO3 ワッパー。
#[pyfunction]
pub fn plandocs_mask_facility_text_json(text: &str) -> PyResult<String> {
    let output = mask_facility_text(text);
    serde_json::to_string(&output)
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:{e}")))
}

/// `compute_facility_row_id` の PyO3 ワッパー。
#[pyfunction]
#[pyo3(signature = (nursery_ref, plan_type, age_class, item, text, month=None, ryoiki=None))]
pub fn plandocs_facility_row_id(
    nursery_ref: &str,
    plan_type: &str,
    age_class: &str,
    item: &str,
    text: &str,
    month: Option<i32>,
    ryoiki: Option<&str>,
) -> PyResult<String> {
    let id = compute_facility_row_id(nursery_ref, plan_type, age_class, month, item, ryoiki, text);
    serde_json::to_string(&id)
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:{e}")))
}

/// `merge_cells` の PyO3 ワッパー。
#[pyfunction]
pub fn plandocs_merge_cells_json(
    base_json: &str,
    mine_json: &str,
    latest_json: &str,
) -> PyResult<String> {
    merge_cells(base_json, mine_json, latest_json)
}

/// `wrap_text_lines` の PyO3 ワッパー。
#[pyfunction]
pub fn plandocs_wrap_text_lines_json(text: &str, max_width: usize) -> PyResult<String> {
    let lines = wrap_text_lines(text, max_width);
    serde_json::to_string(&lines)
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:{e}")))
}

/// `wrap_chunks` の PyO3 ワッパー。
#[pyfunction]
pub fn plandocs_layout_chunks_json(text: &str, span: usize, lines: usize) -> PyResult<String> {
    let chunks = wrap_chunks(text, span, lines);
    serde_json::to_string(&chunks)
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:{e}")))
}

// ============================================================================
// ユニットテスト
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mask_facility_text_name_only() {
        let out = mask_facility_text("佐藤くん");
        assert!(out.masked);
        assert_eq!(out.masked_text, "◯◯くん");
    }

    #[test]
    fn test_mask_facility_text_long_name() {
        let out = mask_facility_text("佐藤太郎ですくん");
        // 名前が 6 文字 (> 4) なので先頭 3 文字が prefix に残る
        assert!(out.masked);
        assert_eq!(out.masked_text, "佐藤太◯◯くん");
        // 4 文字以下はすべて◯◯に置換
        let out4 = mask_facility_text("佐藤太郎くん");
        assert!(out4.masked);
        assert_eq!(out4.masked_text, "◯◯くん");
    }

    #[test]
    fn test_mask_facility_text_no_match() {
        let out = mask_facility_text("おはようございます");
        assert!(!out.masked);
        assert_eq!(out.masked_text, "おはようございます");
    }

    #[test]
    fn test_mask_facility_text_phone() {
        let out = mask_facility_text("090-1234-5678");
        assert!(out.masked);
        assert_eq!(out.masked_text, "◯◯◯");
    }

    #[test]
    fn test_mask_facility_text_name_and_phone() {
        let out = mask_facility_text("田中くん 090-1234-5678");
        assert!(out.masked);
        assert_eq!(out.masked_text, "◯◯くん ◯◯◯");
    }

    #[test]
    fn test_compute_facility_row_id() {
        let id = compute_facility_row_id(
            "nursery-1",
            "monthly",
            "3歳児",
            Some(4),
            "年間目標",
            Some("保育"),
            "子どもが元気に遊べる環境を作る",
        );
        assert!(id.starts_with("fac_"));
        assert_eq!(id.len(), 14); // "fac_" + 10 hex chars
    }

    #[test]
    fn test_compute_facility_row_id_deterministic() {
        let id1 = compute_facility_row_id("nr", "pt", "ac", Some(1), "item", None, "text");
        let id2 = compute_facility_row_id("nr", "pt", "ac", Some(1), "item", None, "text");
        assert_eq!(id1, id2);
    }

    #[test]
    fn test_merge_cells_no_conflict() {
        let base = r#"{"owner":"alice","fields":{"a":{"body":"base_a"}}}"#;
        let mine = r#"{"owner":"alice","fields":{"a":{"body":"mine_a"}}}"#;
        let latest = r#"{"owner":"alice","fields":{"a":{"body":"base_a"},"b":{"body":"latest_b"}}}"#;

        let result = merge_cells(base, mine, latest).unwrap();
        let output: serde_json::Value = serde_json::from_str(&result).unwrap();

        assert!(output["conflicts"].as_array().unwrap().is_empty());
        // b は latest のみに変更あり、mine には変更なし → auto_merged
        let auto_merged: Vec<String> = serde_json::from_value(output["auto_merged"].clone()).unwrap();
        assert!(auto_merged.contains(&"b".to_string()));
        assert_eq!(output["merged"]["fields"]["a"]["body"], "mine_a");
        assert_eq!(output["merged"]["fields"]["b"]["body"], "latest_b");
    }

    #[test]
    fn test_merge_cells_conflict() {
        let base = r#"{"owner":"alice","fields":{"a":{"body":"base_a"}}}"#;
        let mine = r#"{"owner":"alice","fields":{"a":{"body":"mine_a"}}}"#;
        let latest = r#"{"owner":"alice","fields":{"a":{"body":"latest_a"}}}"#;

        let result = merge_cells(base, mine, latest).unwrap();
        let output: serde_json::Value = serde_json::from_str(&result).unwrap();

        let conflicts: Vec<String> = serde_json::from_value(output["conflicts"].clone()).unwrap();
        assert!(conflicts.contains(&"a".to_string()));
    }

    #[test]
    fn test_wrap_text_lines_empty() {
        let lines = wrap_text_lines("", 10);
        assert!(lines.is_empty());
    }

    #[test]
    fn test_wrap_text_lines_simple() {
        let lines = wrap_text_lines("abcdef", 3);
        assert_eq!(lines, vec!["abc", "def"]);
    }

    #[test]
    fn test_wrapped_chunks_basic() {
        let result = wrapped_chunks("abc", 5);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].0, "abc");
        assert_eq!(result[0].1, "abc");
    }

    #[test]
    fn test_wrap_chunks_basic() {
        // span=1 → width = 10 - 9 = 1 なので 1文字ずつ、lines=3 で ["abc", "def"]
        let chunks = wrap_chunks("abcdef", 1, 3);
        assert_eq!(chunks, vec!["abc", "def"]);
    }

    #[test]
    fn test_wrapped_chunks_japanese_safety() {
        // 日本語＋禁則文字の境界で UTF-8 パニックしないこと
        let res = wrapped_chunks("あいうえお、かきくけこ「さしすせそ」", 2);
        assert!(!res.is_empty());
    }
}
