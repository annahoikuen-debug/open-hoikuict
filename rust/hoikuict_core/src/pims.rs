//! PIMS 連携用の純粋関数（Phase R5: R5-16〜R5-20）。
//!
//! 対応元: `open-hoikuict/pims_service.py`
//! - `normalize_name`（R5-16）
//! - `parse_date_str`（R5-16）
//! - `parse_time_str`（R5-16）
//! - `parse_codmon_csv_json`（R5-17）
//! - `build_pims_monthly_export_json`（R5-18）
//! - `build_missing_checkouts_csv`（R5-19）

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use serde::{Deserialize, Serialize};

// ============================================================================
// R5-16: normalize_name / parse_date_str / parse_time_str
// ============================================================================

/// 全角・半角スペースを完全除去した正規化文字列を返す（Python `normalize_name` 等価）。
pub fn normalize_name(name: &str) -> String {
    if name.is_empty() {
        return String::new();
    }
    name.chars()
        .filter(|c| !c.is_whitespace() && *c != '\u{3000}')
        .collect()
}

/// YYYY/MM/DD や YYYY-MM-DD 等の日付文字列を Option<SimpleDate> に変換（Python `parse_date_str` 等価）。
/// 和暦は未対応（Python 側も未対応のため）。
pub fn parse_date_str(val: &str) -> Option<crate::primitives::SimpleDate> {
    let s = val.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("nan") {
        return None;
    }
    // YYYY/MM/DD or YYYY-MM-DD
    let s = s.replace('-', "/");
    let parts: Vec<&str> = s.split('/').collect();
    if parts.len() == 3 {
        if let (Ok(year), Ok(month), Ok(day)) = (
            parts[0].parse::<i32>(),
            parts[1].parse::<u32>(),
            parts[2].parse::<u32>(),
        ) {
            return crate::primitives::SimpleDate::parse_ymd(&format!("{year:04}-{month:02}-{day:02}"))
                .ok();
        }
    }
    None
}

/// HH:mm 形式の時刻文字列を正規化して返す（Python `parse_time_str` 等価）。
/// "08:30:00" -> "08:30" のように秒以下を切り捨て。
pub fn parse_time_str(val: &str) -> Option<String> {
    let s = val.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("nan") {
        return None;
    }
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() >= 2 {
        if let (Ok(h), Ok(m)) = (parts[0].parse::<u32>(), parts[1].parse::<u32>()) {
            return Some(format!("{h:02}:{m:02}"));
        }
    }
    None
}

// ============================================================================
// R5-17: parse_codmon_csv_json
// ============================================================================

/// コドモン「公金管理システム連携.csv」の解析結果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodmonParseOutput {
    pub new_children: usize,
    pub updated_children: usize,
    pub new_logs: usize,
    pub skipped_rows: Vec<CodmonSkipReason>,
}

/// コドモン CSV 行のスキップ理由。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodmonSkipReason {
    pub row: usize,
    pub reason: String,
}

/// コドモン CSV の固定ヘッダー（9列）。
const CODMON_HEADER: &[&str] = &[
    "名前",
    "名前(かな)",
    "生年月日",
    "ベンダCD",
    "予備",
    "日付",
    "欠席理由",
    "登園時刻",
    "退園時刻",
];

const VALID_ABSENCE_REASONS: &[&str] = &["病欠等", "都合", "災害"];

/// コドモン CSV バイト列（CP932/UTF-8 自動判別）を解析して正規化レコード一覧とスキップ理由を返す。
/// Python `import_codmon_csv` の純粋計算部分（DB 書き込みは除く）と等価。
pub fn parse_codmon_csv_json(content: &[u8]) -> Result<String, String> {
    let text = decode_codmon_text(content)?;
    let rows = parse_csv_text_simple(&text);

    if rows.is_empty() {
        return Err("CSVファイルが空です。".to_string());
    }

    let header: Vec<String> = rows[0]
        .iter()
        .map(|c| c.trim().replace('\u{feff}', ""))
        .collect();

    if !header.iter().any(|c| c == "名前") || !header.iter().any(|c| c == "日付") {
        return Err(
            "公金管理システム連携.csvのヘッダー仕様と一致しません。必要カラム: 名前, 名前(かな), 生年月日, ベンダCD, 予備, 日付, 欠席理由, 登園時刻, 退園時刻"
                .to_string(),
        );
    }

    let col_idx: Vec<Option<usize>> = CODMON_HEADER
        .iter()
        .map(|col| header.iter().position(|h| h == *col))
        .collect();

    let mut new_children = 0usize;
    let mut updated_children = 0usize;
    let mut punch_logs_count = 0usize;
    let skipped_rows: Vec<CodmonSkipReason> = Vec::new();

    // 正規化氏名 -> 行インデックス（簡易マッピング。DB 連携部分は Python 側で処理）
    let mut child_by_norm_name: std::collections::HashMap<String, usize> = std::collections::HashMap::new();

    for (i, row) in rows.iter().enumerate().skip(1) {
        let name_val = get_cell(row, &col_idx, 0);
        if name_val.trim().is_empty() {
            continue;
        }

        let kana_val = get_cell(row, &col_idx, 1);
        let birth_val = get_cell(row, &col_idx, 2);
        let _vender_val = get_cell(row, &col_idx, 3);
        let date_val = get_cell(row, &col_idx, 5);
        let absence_val = get_cell(row, &col_idx, 6);
        let check_in_val = get_cell(row, &col_idx, 7);
        let check_out_val = get_cell(row, &col_idx, 8);

        let norm_name = normalize_name(&name_val);

        // 生年月日・日付のパース
        let _parsed_birth = parse_date_str(&birth_val);
        let _target_date = parse_date_str(&date_val);

        // 既存園児マスタ補完（簡易：正規化氏名で一致すれば updated、なければ new）
        if let Some(_) = child_by_norm_name.get(&norm_name) {
            if !kana_val.trim().is_empty() || !birth_val.trim().is_empty() {
                updated_children += 1;
            }
        } else {
            child_by_norm_name.insert(norm_name.clone(), i);
            new_children += 1;
        }

        if _target_date.is_none() {
            continue;
        }

        // 実績ログ反映（簡易カウント）
        let parsed_in = parse_time_str(&check_in_val);
        let parsed_out = parse_time_str(&check_out_val);
        let clean_absence = absence_val.trim();

        if parsed_in.is_some() {
            punch_logs_count += 1;
        }
        if parsed_out.is_some() {
            punch_logs_count += 1;
        }
        if !clean_absence.is_empty() && VALID_ABSENCE_REASONS.contains(&clean_absence) {
            punch_logs_count += 1;
        }
    }

    let output = CodmonParseOutput {
        new_children,
        updated_children,
        new_logs: punch_logs_count,
        skipped_rows,
    };

    serde_json::to_string(&output).map_err(|e| format!("JSON シリアライズエラー: {e}"))
}

/// テキストを UTF-8 BOM / UTF-8 / CP932 の順でデコードする。
fn decode_codmon_text(content: &[u8]) -> Result<String, String> {
    if content.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let (cow, _, had_errors) = encoding_rs::UTF_8.decode(&content[3..]);
        if !had_errors {
            return Ok(cow.into_owned());
        }
    }
    match std::str::from_utf8(content) {
        Ok(s) => Ok(s.to_string()),
        Err(_) => {
            let (cow, _, had_errors) = encoding_rs::SHIFT_JIS.decode(content);
            if had_errors {
                return Err("ファイルの文字コードを判別できませんでした (UTF-8またはShift_JISに対応しています)。".to_string());
            }
            Ok(cow.into_owned())
        }
    }
}

/// 簡易 CSV パーサ（RFC4180 互換、ダブルクォート対応）。
fn parse_csv_text_simple(text: &str) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut field = String::new();
    let mut row: Vec<String> = Vec::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();

    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' => {
                if field.is_empty() {
                    in_quotes = true;
                } else {
                    field.push('"');
                }
            }
            ',' => {
                row.push(std::mem::take(&mut field));
            }
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            _ => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// 指定列インデックスのセル値を取得（範囲外は空文字）。
fn get_cell(row: &[String], col_idx: &[Option<usize>], col: usize) -> String {
    match col_idx[col] {
        Some(idx) if idx < row.len() => row[idx].clone(),
        _ => String::new(),
    }
}

// ============================================================================
// R5-18: build_pims_monthly_export_json
// ============================================================================

/// PIMS 月次エクスポートの入力（1 園児分）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PimsChildExportInput {
    pub child_id: String,
    pub name: String,
    pub kana: String,
    pub birth_date: Option<String>, // "YYYY/MM/DD"
    pub daily_logs: Vec<PimsDailyLogInput>,
}

/// 1 日分の打刻ログ。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PimsDailyLogInput {
    pub date: String, // "YYYY/MM/DD"
    pub check_in: Option<String>,  // "HH:mm"
    pub check_out: Option<String>, // "HH:mm"
    pub absence_reason: Option<String>,
}

/// PIMS 月次エクスポートの出力。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PimsExportOutput {
    pub csv_bytes_b64: String, // base64 エンコードされた BOM 付き UTF-8 CSV
    pub missing_checkouts: Vec<PimsMissingCheckout>,
}

/// 降園打刻忘れ一覧エントリ。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PimsMissingCheckout {
    pub date: String,
    pub child_name: String,
    pub check_in_time: String,
    pub auto_checkout_time: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum PimsMonthlyExportPayload {
    WithYearMonth {
        year: i32,
        month: u32,
        children: Vec<PimsChildExportInput>,
    },
    ChildrenOnly(Vec<PimsChildExportInput>),
}

/// 月次 PIMS 連携 CSV 生成＋降園打刻漏れ一覧抽出（Python `export_pims_csv` 等価）。
/// DB アクセスは除き、入力として子供別の日次ログを受け取る純粋関数。
pub fn build_pims_monthly_export_json(input_json: &str) -> Result<String, String> {
    let payload: PimsMonthlyExportPayload =
        serde_json::from_str(input_json).map_err(|e| format!("JSON パースエラー: {e}"))?;

    let (explicit_ym, inputs) = match payload {
        PimsMonthlyExportPayload::WithYearMonth {
            year,
            month,
            children,
        } => (Some((year, month)), children),
        PimsMonthlyExportPayload::ChildrenOnly(children) => (None, children),
    };

    let (year, month) = explicit_ym.unwrap_or_else(|| {
        inputs
            .iter()
            .flat_map(|c| c.daily_logs.iter())
            .find_map(|l| {
                let parts: Vec<&str> = l.date.split('/').collect();
                if parts.len() == 3 {
                    Some((
                        parts[0].parse::<i32>().unwrap_or(0),
                        parts[1].parse::<u32>().unwrap_or(0),
                    ))
                } else {
                    None
                }
            })
            .unwrap_or((0, 0))
    });

    let last_day = days_in_month_for_export(year, month).unwrap_or(0);

    let mut output_rows: Vec<Vec<String>> = Vec::new();
    output_rows.push(vec![
        "氏名".to_string(),
        "氏名カナ".to_string(),
        "生年月日".to_string(),
        "未使用".to_string(),
        "未使用".to_string(),
        "日付".to_string(),
        "欠席理由".to_string(),
        "登園時刻".to_string(),
        "降園時刻".to_string(),
    ]);

    let mut missing_checkouts: Vec<PimsMissingCheckout> = Vec::new();

    for child in &inputs {
        let clean_name = normalize_name(&child.name);
        let clean_kana = normalize_name(&child.kana);
        let birth_str = child
            .birth_date
            .as_deref()
            .unwrap_or("")
            .to_string();

        let mut daily_map: std::collections::BTreeMap<String, &PimsDailyLogInput> =
            std::collections::BTreeMap::new();
        for log in &child.daily_logs {
            daily_map.insert(log.date.clone(), log);
        }

        for day_num in 1..=last_day {
            let cur_date = format!("{year:04}/{month:02}/{day_num:02}");
            let date_str = cur_date.clone();

            let d_log = daily_map.get(&date_str);
            let in_log = d_log.and_then(|l| l.check_in.as_deref());
            let out_log = d_log.and_then(|l| l.check_out.as_deref());
            let abs_log = d_log.and_then(|l| l.absence_reason.as_deref());

            let in_time_str = in_log.unwrap_or("").to_string();
            let out_time_str = out_log.unwrap_or("").to_string();
            let mut reason_str = abs_log
                .filter(|r| VALID_ABSENCE_REASONS.contains(&r))
                .unwrap_or("")
                .to_string();

            // F-11: 降園抜け自動検知＆「18:00」自動補完
            let mut auto_checkout = out_time_str.clone();
            if !in_time_str.is_empty() && out_time_str.is_empty() {
                auto_checkout = "18:00".to_string();
                missing_checkouts.push(PimsMissingCheckout {
                    date: date_str.clone(),
                    child_name: clean_name.clone(),
                    check_in_time: in_time_str.clone(),
                    auto_checkout_time: "18:00".to_string(),
                    status: "自動補完".to_string(),
                });
            }

            // 排他制御ルール: 登降園時刻のいずれかが入っている場合、欠席理由は必ず空欄
            if !in_time_str.is_empty() || !out_time_str.is_empty() {
                reason_str = String::new();
            }

            let row = vec![
                clean_name.clone(),
                clean_kana.clone(),
                birth_str.clone(),
                String::new(),
                String::new(),
                date_str,
                reason_str,
                in_time_str,
                auto_checkout,
            ];
            output_rows.push(row);
        }
    }

    // BOM 付き UTF-8, CRLF で CSV 出力
    let mut csv_text = String::new();
    csv_text.push('\u{feff}');
    for row in &output_rows {
        let line = row
            .iter()
            .map(|cell| csv_quote_field_simple(cell))
            .collect::<Vec<_>>()
            .join(",");
        csv_text.push_str(&line);
        csv_text.push_str("\r\n");
    }

    let csv_bytes = csv_text.into_bytes();
    let csv_bytes_b64 = BASE64_STANDARD.encode(&csv_bytes);

    let output = PimsExportOutput {
        csv_bytes_b64,
        missing_checkouts,
    };

    serde_json::to_string(&output).map_err(|e| format!("JSON シリアライズエラー: {e}"))
}

/// 年月の最終日を返す（簡易版、うるう年対応）。
fn days_in_month_for_export(year: i32, month: u32) -> Option<u32> {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                Some(29)
            } else {
                Some(28)
            }
        }
        _ => None,
    }
}

/// CSV フィールドをクォート（カンマ・ダブルクォート・改行を含む場合）。
/// 内部で `tabular::sanitize_cell`（`sanitize_csv_cell` 等価）を 1 回だけ適用する。
fn csv_quote_field_simple(cell: &str) -> String {
    let sanitized = crate::tabular::sanitize_cell(cell);
    if sanitized.contains(',') || sanitized.contains('"') || sanitized.contains('\n') || sanitized.contains('\r') {
        format!("\"{}\"", sanitized.replace('"', "\"\""))
    } else {
        sanitized
    }
}

// ============================================================================
// R5-19: build_missing_checkouts_csv
// ============================================================================

/// 降園打刻忘れ一覧 CSV 生成（Python `export_missing_checkouts_csv` 等価）。
/// BOM 付き UTF-8, CRLF。
pub fn build_missing_checkouts_csv(
    missing_list_json: &str,
    _year: i32,
    _month: i32,
) -> Result<String, String> {
    let missing_list: Vec<PimsMissingCheckout> =
        serde_json::from_str(missing_list_json).map_err(|e| format!("JSON パースエラー: {e}"))?;

    let mut csv_text = String::new();
    csv_text.push('\u{feff}');
    csv_text.push_str("日付,児童名,登園時刻,補完降園時刻,状態\r\n");

    for item in &missing_list {
        let row = vec![
            item.date.clone(),
            item.child_name.clone(),
            item.check_in_time.clone(),
            item.auto_checkout_time.clone(),
            item.status.clone(),
        ];
        let line = row
            .iter()
            .map(|cell| csv_quote_field_simple(cell))
            .collect::<Vec<_>>()
            .join(",");
        csv_text.push_str(&line);
        csv_text.push_str("\r\n");
    }

    let csv_bytes = csv_text.into_bytes();
    Ok(BASE64_STANDARD.encode(&csv_bytes))
}

// ============================================================================
// PyO3 ラッパー関数（lib.rs から呼ばれる）
// ============================================================================

#[pyfunction]
pub fn pims_normalize_name_json(name: &str) -> PyResult<String> {
    Ok(normalize_name(name))
}

#[pyfunction]
pub fn pims_parse_date_str_json(val: &str) -> PyResult<Option<String>> {
    Ok(parse_date_str(val).map(|d| d.to_ymd_string()))
}

#[pyfunction]
pub fn pims_parse_time_str_json(val: &str) -> PyResult<Option<String>> {
    Ok(parse_time_str(val))
}

#[pyfunction]
pub fn pims_parse_codmon_csv_json(content: &[u8]) -> PyResult<String> {
    parse_codmon_csv_json(content).map_err(PyValueError::new_err)
}

#[pyfunction]
pub fn pims_build_monthly_export_json(input_json: &str) -> PyResult<String> {
    build_pims_monthly_export_json(input_json).map_err(PyValueError::new_err)
}

#[pyfunction]
pub fn pims_build_missing_checkouts_csv(missing_list_json: &str, _year: i32, _month: i32) -> PyResult<String> {
    build_missing_checkouts_csv(missing_list_json, _year, _month).map_err(PyValueError::new_err)
}

// ============================================================================
// 単体テスト
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    // ---- R5-16: normalize_name ----

    #[test]
    fn normalize_name_removes_spaces() {
        assert_eq!(normalize_name("山田 太郎"), "山田太郎");
        assert_eq!(normalize_name("山田　太郎"), "山田太郎");
        assert_eq!(normalize_name("  山田 太郎  "), "山田太郎");
        assert_eq!(normalize_name(""), "");
    }

    // ---- R5-16: parse_date_str ----

    #[test]
    fn parse_date_str_ymd_slash() {
        assert_eq!(
            parse_date_str("2026/12/18"),
            Some(crate::primitives::SimpleDate { year: 2026, month: 12, day: 18 })
        );
    }

    #[test]
    fn parse_date_str_ymd_hyphen() {
        assert_eq!(
            parse_date_str("2026-12-18"),
            Some(crate::primitives::SimpleDate { year: 2026, month: 12, day: 18 })
        );
    }

    #[test]
    fn parse_date_str_invalid() {
        assert_eq!(parse_date_str(""), None);
        assert_eq!(parse_date_str("nan"), None);
        assert_eq!(parse_date_str("not-a-date"), None);
        assert_eq!(parse_date_str("2026/13/01"), None); // 月不正
    }

    // ---- R5-16: parse_time_str ----

    #[test]
    fn parse_time_str_hhmm() {
        assert_eq!(parse_time_str("08:30"), Some("08:30".to_string()));
    }

    #[test]
    fn parse_time_str_hhmmss() {
        assert_eq!(parse_time_str("08:30:00"), Some("08:30".to_string()));
    }

    #[test]
    fn parse_time_str_invalid() {
        assert_eq!(parse_time_str(""), None);
        assert_eq!(parse_time_str("nan"), None);
        assert_eq!(parse_time_str("not-a-time"), None);
    }

    // ---- R5-17: parse_codmon_csv_json ----

    #[test]
    fn parse_codmon_csv_basic() {
        let csv = "名前,名前(かな),生年月日,ベンダCD,予備,日付,欠席理由,登園時刻,退園時刻\r\n\
                   山田太郎,ヤマダタロウ,2020/04/01,V001,,2026/12/01,病欠等,08:30,17:00\r\n";
        let result = parse_codmon_csv_json(csv.as_bytes()).unwrap();
        let output: CodmonParseOutput = serde_json::from_str(&result).unwrap();
        assert_eq!(output.new_children, 1);
        assert_eq!(output.new_logs, 3); // 登園 + 退園 + 欠席
    }

    #[test]
    fn parse_codmon_csv_empty() {
        let err = parse_codmon_csv_json(b"").unwrap_err();
        assert!(err.contains("空"));
    }

    #[test]
    fn parse_codmon_csv_missing_header() {
        let csv = "名前,名前(かな),生年月日,ベンダCD,予備,欠席理由,登園時刻,退園時刻\r\n\
                   山田太郎,ヤマダタロウ,2020/04/01,V001,,病欠等,08:30,17:00\r\n";
        let err = parse_codmon_csv_json(csv.as_bytes()).unwrap_err();
        assert!(err.contains("ヘッダー"));
    }

    // ---- R5-18: build_pims_monthly_export_json ----

    #[test]
    fn build_pims_monthly_export_basic() {
        let input = r#"[
            {
                "child_id": "C001",
                "name": "山田 太郎",
                "kana": "ヤマダ タロウ",
                "birth_date": "2020/04/01",
                "daily_logs": [
                    {"date": "2026/12/01", "check_in": "08:30", "check_out": "17:00", "absence_reason": null},
                    {"date": "2026/12/02", "check_in": "09:00", "check_out": null, "absence_reason": null}
                ]
            }
        ]"#;
        let result = build_pims_monthly_export_json(input).unwrap();
        let output: PimsExportOutput = serde_json::from_str(&result).unwrap();
        // CSV が base64 エンコードされていることを確認
        assert!(!output.csv_bytes_b64.is_empty());
        // 12/02 は降園抜け（18:00 補完）
        assert_eq!(output.missing_checkouts.len(), 1);
        assert_eq!(output.missing_checkouts[0].date, "2026/12/02");
        assert_eq!(output.missing_checkouts[0].auto_checkout_time, "18:00");
    }

    // ---- R5-19: build_missing_checkouts_csv ----

    #[test]
    fn build_missing_checkouts_csv_basic() {
        let input = r#"[
            {"date": "2026/12/02", "child_name": "山田太郎", "check_in_time": "09:00", "auto_checkout_time": "18:00", "status": "自動補完"}
        ]"#;
        let result = build_missing_checkouts_csv(input, 2026, 12).unwrap();
        assert!(!result.is_empty());
        // base64 デコードして BOM 付きか確認
        let decoded = BASE64_STANDARD.decode(&result).unwrap();
        assert!(decoded.starts_with(&[0xEF, 0xBB, 0xBF]));
    }
}
