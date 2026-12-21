use encoding_rs::SHIFT_JIS;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Serialize)]
pub struct ParsedResultRecord {
    pub customer_number: String,
    pub amount: i64,
    pub result_code: String,
}

#[derive(Debug, Serialize)]
pub struct ParsedTrailer {
    pub total_count: i64,
    pub total_amount: i64,
    pub paid_count: i64,
    pub paid_amount: i64,
    pub failed_count: i64,
    pub failed_amount: i64,
}

pub fn format_n(raw: &str, length: usize) -> Result<String, String> {
    if raw.is_empty() || !raw.chars().all(|c| c.is_ascii_digit()) {
        // Python's "".isdigit() is False; None -> "" -> raises ZenginError
        return Err("N項目には数字のみ指定できます".to_string());
    }
    if raw.len() > length {
        return Err("N項目の桁数を超過しています".to_string());
    }
    let pad = length - raw.len();
    let mut out = String::with_capacity(length);
    for _ in 0..pad {
        out.push('0');
    }
    out.push_str(raw);
    Ok(out)
}

pub fn is_allowed_zengin_c_char(c: char) -> bool {
    matches!(c, '0'..='9' | 'A'..='Z' | ' ' | '-' | '.' | '(' | ')' | '/' | '\u{FF61}'..='\u{FF9F}')
}

pub fn validate_zengin_c_chars(raw: &str) -> Result<(), String> {
    if !raw.chars().all(is_allowed_zengin_c_char) {
        return Err("C項目に許容されない文字が含まれています".to_string());
    }
    Ok(())
}

fn encode_cp932_strict(s: &str) -> Result<Vec<u8>, String> {
    let (cow, _, had_errors) = SHIFT_JIS.encode(s);
    if had_errors {
        return Err("CP932エンコードできない文字が含まれています".to_string());
    }
    Ok(cow.into_owned())
}

pub fn format_c(raw: &str, length: usize) -> Result<String, String> {
    validate_zengin_c_chars(raw)?;
    let encoded = encode_cp932_strict(raw)?;
    if encoded.len() > length {
        return Err("C項目のバイト数を超過しています".to_string());
    }
    let pad = length - encoded.len();
    let mut formatted = String::with_capacity(raw.len() + pad);
    formatted.push_str(raw);
    for _ in 0..pad {
        formatted.push(' ');
    }
    let check = encode_cp932_strict(&formatted)?;
    if check.len() != length {
        return Err("C項目の整形後バイト数が不正です".to_string());
    }
    Ok(formatted)
}

pub fn validate_record(record: &str) -> Result<Vec<u8>, String> {
    let encoded = encode_cp932_strict(record)?;
    if encoded.len() != 120 {
        return Err("レコード長が120バイトではありません".to_string());
    }
    Ok(encoded)
}

pub fn build_file_bytes(records: &[String], line_separator: &str) -> Result<Vec<u8>, String> {
    if line_separator != "CRLF" && line_separator != "NONE" {
        return Err("未対応の改行設定です".to_string());
    }
    let sep_len = if line_separator == "CRLF" { 2 } else { 0 };
    let mut out = Vec::with_capacity(records.len() * (120 + sep_len));
    for record in records {
        let encoded = validate_record(record)?;
        out.extend_from_slice(&encoded);
        if line_separator == "CRLF" {
            out.extend_from_slice(b"\r\n");
        }
    }
    Ok(out)
}

pub fn calculate_content_hash(file_bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(file_bytes);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{:02x}", b);
    }
    hex
}

pub fn create_customer_number(facility_code: &str, family_id: i64) -> Result<String, String> {
    if facility_code.len() != 3 || !facility_code.chars().all(|c| c.is_ascii_digit()) {
        return Err("施設コードは3桁数字で指定してください".to_string());
    }
    let fam_str = family_id.to_string();
    let mut out = String::with_capacity(20);
    out.push_str(facility_code);
    if fam_str.len() < 17 {
        for _ in 0..(17 - fam_str.len()) {
            out.push('0');
        }
    }
    out.push_str(&fam_str);
    Ok(out)
}

pub fn normalize_result_records(file_bytes: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    let has_crlf = file_bytes.windows(2).any(|w| w == b"\r\n");
    if has_crlf {
        let mut parts: Vec<Vec<u8>> = Vec::new();
        let mut start = 0;
        let mut i = 0;
        while i + 1 < file_bytes.len() {
            if &file_bytes[i..i + 2] == b"\r\n" {
                parts.push(file_bytes[start..i].to_vec());
                i += 2;
                start = i;
            } else {
                i += 1;
            }
        }
        if start <= file_bytes.len() {
            let tail = &file_bytes[start..];
            if !tail.is_empty() {
                parts.push(tail.to_vec());
            }
        }
        for part in &parts {
            if part.contains(&b'\r') || part.contains(&b'\n') {
                return Err("不正な改行が含まれています".to_string());
            }
            if part.len() != 120 {
                return Err("CRLF除去後のレコード長が120バイトではありません".to_string());
            }
        }
        return Ok(parts);
    }

    if file_bytes.contains(&b'\r') || file_bytes.contains(&b'\n') {
        return Err("CRのみ、LFのみの結果ファイルは不正です".to_string());
    }
    if file_bytes.len() % 120 != 0 {
        return Err("結果ファイル長が120バイトの倍数ではありません".to_string());
    }
    Ok(file_bytes.chunks_exact(120).map(|c| c.to_vec()).collect())
}

pub fn parse_data_result_record(record: &str) -> Result<ParsedResultRecord, (bool, String)> {
    let chars: Vec<char> = record.chars().collect();
    if chars.first().copied() != Some('2') {
        return Err((false, "データレコードではありません".to_string()));
    }
    let result_code: String = chars.get(111..112).map(|s| s.iter().collect()).unwrap_or_default();
    if !matches!(result_code.as_str(), "0" | "1" | "2" | "3" | "4" | "8" | "9") {
        return Err((false, format!("未知の結果コードです: {result_code}")));
    }
    let amt_str: String = chars.get(80..90).map(|s| s.iter().collect()).unwrap_or_default();
    let amount: i64 = amt_str
        .trim()
        .parse()
        .map_err(|_| (true, "データレコードの引落金額が数値ではありません".to_string()))?;
    let customer_number: String = chars.get(91..111).map(|s| s.iter().collect()).unwrap_or_default();
    Ok(ParsedResultRecord {
        customer_number,
        amount,
        result_code,
    })
}

pub fn parse_trailer(record: &str) -> Result<ParsedTrailer, (bool, String)> {
    let chars: Vec<char> = record.chars().collect();
    if chars.first().copied() != Some('8') {
        return Err((false, "トレーラーレコードではありません".to_string()));
    }
    let parse_slice = |a: usize, b: usize| -> Result<i64, (bool, String)> {
        let s: String = chars.get(a..b).map(|x| x.iter().collect()).unwrap_or_default();
        s.trim()
            .parse::<i64>()
            .map_err(|_| (true, "トレーラーレコードの数値項目が不正です".to_string()))
    };
    Ok(ParsedTrailer {
        total_count: parse_slice(1, 7)?,
        total_amount: parse_slice(7, 19)?,
        paid_count: parse_slice(19, 25)?,
        paid_amount: parse_slice(25, 37)?,
        failed_count: parse_slice(37, 43)?,
        failed_amount: parse_slice(43, 55)?,
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct BuildHeaderRecordInput {
    pub file_encoding: Option<String>,
    pub code_type: Option<String>,
    pub collector_code: String,
    pub collector_name_kana: String,
    pub withdrawal_date: String,
    pub withdrawal_bank_code: String,
    pub withdrawal_bank_name_kana: Option<String>,
    pub withdrawal_branch_code: String,
    pub withdrawal_branch_name_kana: Option<String>,
    pub collector_account_type: String,
    pub collector_account_number: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct BuildDataRecordInput {
    pub bank_code: String,
    pub bank_name_kana: Option<String>,
    pub branch_code: String,
    pub branch_name_kana: Option<String>,
    pub account_type: String,
    pub account_number: String,
    pub account_holder_kana: String,
    pub amount: i64,
    pub new_code: String,
    pub customer_number: String,
}

pub fn build_header_record(input: &BuildHeaderRecordInput) -> Result<String, String> {
    let code_type = input.code_type.as_deref().unwrap_or("0");
    let bank_name_kana = input.withdrawal_bank_name_kana.as_deref().unwrap_or("");
    let branch_name_kana = input.withdrawal_branch_name_kana.as_deref().unwrap_or("");

    // 振替日はMMDD形式の4桁数字
    if input.withdrawal_date.len() != 4 || !input.withdrawal_date.chars().all(|c| c.is_ascii_digit()) {
        return Err("振替日はMMDD形式の4桁数字で指定してください".to_string());
    }

    let mut record = String::with_capacity(120);
    record.push_str("1");
    record.push_str(&format_n("91", 2)?);
    record.push_str(&format_n(code_type, 1)?);
    record.push_str(&format_n(&input.collector_code, 10)?);
    record.push_str(&format_c(&input.collector_name_kana, 40)?);
    record.push_str(&input.withdrawal_date);
    record.push_str(&format_n(&input.withdrawal_bank_code, 4)?);
    record.push_str(&format_c(bank_name_kana, 15)?);
    record.push_str(&format_n(&input.withdrawal_branch_code, 3)?);
    record.push_str(&format_c(branch_name_kana, 15)?);
    record.push_str(&format_n(&input.collector_account_type, 1)?);
    record.push_str(&format_n(&input.collector_account_number, 7)?);
    record.push_str(&format_c("", 17)?);

    let encoded = encode_cp932_strict(&record)?;
    if encoded.len() != 120 {
        return Err(format!(
            "ヘッダーレコード長が120バイトではありません: {}バイト",
            encoded.len()
        ));
    }

    Ok(record)
}

pub fn build_data_record(input: &BuildDataRecordInput) -> Result<String, String> {
    let bank_name_kana = input.bank_name_kana.as_deref().unwrap_or("");
    let branch_name_kana = input.branch_name_kana.as_deref().unwrap_or("");

    let mut record = String::with_capacity(120);
    record.push_str("2");
    record.push_str(&format_n(&input.bank_code, 4)?);
    record.push_str(&format_c(bank_name_kana, 15)?);
    record.push_str(&format_n(&input.branch_code, 3)?);
    record.push_str(&format_c(branch_name_kana, 15)?);
    record.push_str(&format_c("", 4)?);
    record.push_str(&format_n(&input.account_type, 1)?);
    record.push_str(&format_n(&input.account_number, 7)?);
    record.push_str(&format_c(&input.account_holder_kana, 30)?);
    record.push_str(&format_n(&input.amount.to_string(), 10)?);
    record.push_str(&format_n(&input.new_code, 1)?);
    record.push_str(&format_n(&input.customer_number, 20)?);
    record.push_str(&format_n("0", 1)?);
    record.push_str(&format_c("", 8)?);

    let encoded = encode_cp932_strict(&record)?;
    if encoded.len() != 120 {
        return Err(format!(
            "データレコード長が120バイトではありません: {}バイト",
            encoded.len()
        ));
    }

    Ok(record)
}

#[pyfunction]
pub fn zengin_build_header_record_json(payload_json: &str) -> PyResult<String> {
    let input: BuildHeaderRecordInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    build_header_record(&input).map_err(PyValueError::new_err)
}

#[pyfunction]
pub fn zengin_build_data_record_json(payload_json: &str) -> PyResult<String> {
    let input: BuildDataRecordInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    build_data_record(&input).map_err(PyValueError::new_err)
}

#[cfg(test)]
mod zengin_record_tests {
    use super::*;

    fn valid_header_input() -> BuildHeaderRecordInput {
        BuildHeaderRecordInput {
            file_encoding: Some("cp932".to_string()),
            code_type: Some("0".to_string()),
            collector_code: "0001234567".to_string(),
            collector_name_kana: "HOIKUEN".to_string(),
            withdrawal_date: "0315".to_string(),
            withdrawal_bank_code: "0001".to_string(),
            withdrawal_bank_name_kana: Some("GINKO".to_string()),
            withdrawal_branch_code: "001".to_string(),
            withdrawal_branch_name_kana: Some("SHITEITEN".to_string()),
            collector_account_type: "1".to_string(),
            collector_account_number: "0012345".to_string(),
        }
    }

    fn valid_data_input() -> BuildDataRecordInput {
        BuildDataRecordInput {
            bank_code: "0001".to_string(),
            bank_name_kana: Some("GINKO".to_string()),
            branch_code: "001".to_string(),
            branch_name_kana: Some("SHITEITEN".to_string()),
            account_type: "1".to_string(),
            account_number: "0012345".to_string(),
            account_holder_kana: "TANAKA TARO".to_string(),
            amount: 12345,
            new_code: "0".to_string(),
            customer_number: "0001000000000000123".to_string(),
        }
    }

    #[test]
    fn build_header_record_valid() {
        let input = valid_header_input();
        let record = build_header_record(&input).expect("ヘッダーレコード構築が成功すべき");
        assert_eq!(record.len(), 120, "ヘッダーレコードは120文字であるべき");
        assert_eq!(&record[0..1], "1", "レコード種別は1であるべき");
        assert_eq!(&record[1..3], "91", "サービスコードは91であるべき");
    }

    #[test]
    fn build_header_record_encoded_is_120_bytes() {
        let input = valid_header_input();
        let record = build_header_record(&input).expect("ヘッダーレコード構築が成功すべき");
        let encoded = encode_cp932_strict(&record).expect("CP932エンコードが成功すべき");
        assert_eq!(encoded.len(), 120, "ヘッダーレコードは120バイトであるべき");
    }

    #[test]
    fn build_header_record_invalid_withdrawal_date() {
        let mut input = valid_header_input();
        input.withdrawal_date = "315".to_string(); // 3桁
        let result = build_header_record(&input);
        assert!(result.is_err(), "3桁の振替日はエラーであるべき");
    }

    #[test]
    fn build_header_record_collector_code_too_long() {
        let mut input = valid_header_input();
        input.collector_code = "00012345678".to_string(); // 11桁（10桁超過）
        let result = build_header_record(&input);
        assert!(result.is_err(), "10桁超過の収納機関コードはエラーであるべき");
    }

    #[test]
    fn build_header_record_empty_collector_name_kana() {
        let mut input = valid_header_input();
        input.collector_name_kana = "".to_string();
        // 空のC項目はパディングで埋められるため成功すべき
        let record = build_header_record(&input).expect("空の収納機関名カナは成功すべき");
        assert_eq!(record.len(), 120);
    }

    #[test]
    fn build_data_record_valid() {
        let input = valid_data_input();
        let record = build_data_record(&input).expect("データレコード構築が成功すべき");
        assert_eq!(record.len(), 120, "データレコードは120文字であるべき");
        assert_eq!(&record[0..1], "2", "レコード種別は2であるべき");
    }

    #[test]
    fn build_data_record_encoded_is_120_bytes() {
        let input = valid_data_input();
        let record = build_data_record(&input).expect("データレコード構築が成功すべき");
        let encoded = encode_cp932_strict(&record).expect("CP932エンコードが成功すべき");
        assert_eq!(encoded.len(), 120, "データレコードは120バイトであるべき");
    }

    #[test]
    fn build_data_record_invalid_bank_code() {
        let mut input = valid_data_input();
        input.bank_code = "abcd".to_string(); // 数字ではない
        let result = build_data_record(&input);
        assert!(result.is_err(), "数字以外の銀行コードはエラーであるべき");
    }

    #[test]
    fn build_data_record_amount_too_long() {
        let mut input = valid_data_input();
        input.amount = 123456789012; // 12桁（10桁超過）
        let result = build_data_record(&input);
        assert!(result.is_err(), "10桁超過の金額はエラーであるべき");
    }

    #[test]
    fn build_header_record_fullwidth_kana_rejected() {
        let mut input = valid_header_input();
        input.collector_name_kana = "保育園".to_string(); // 全角カナは全銀フォーマットで非許容
        let result = build_header_record(&input);
        assert!(result.is_err(), "全角カナはC項目でエラーであるべき");
        let err = result.unwrap_err();
        assert!(err.contains("許容されない文字"), "エラーメッセージに許容されない文字を含むべき: {err}");
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct BuildTrailerInput {
    pub total_count: i64,
    pub total_amount: i64,
    pub paid_count: i64,
    pub paid_amount: i64,
    pub failed_count: i64,
    pub failed_amount: i64,
}

pub fn build_trailer(input: &BuildTrailerInput) -> Result<String, String> {
    let mut record = String::with_capacity(120);
    record.push_str("8");
    record.push_str(&format_n(&input.total_count.to_string(), 6)?);
    record.push_str(&format_n(&input.total_amount.to_string(), 12)?);
    record.push_str(&format_n(&input.paid_count.to_string(), 6)?);
    record.push_str(&format_n(&input.paid_amount.to_string(), 12)?);
    record.push_str(&format_n(&input.failed_count.to_string(), 6)?);
    record.push_str(&format_n(&input.failed_amount.to_string(), 12)?);
    record.push_str(&format_c("", 65)?);

    let encoded = encode_cp932_strict(&record)?;
    if encoded.len() != 120 {
        return Err(format!(
            "トレーラーレコード長が120バイトではありません: {}バイト",
            encoded.len()
        ));
    }

    Ok(record)
}

pub fn build_end() -> Result<String, String> {
    let mut record = String::with_capacity(120);
    record.push_str("9");
    record.push_str(&format_c("", 119)?);

    let encoded = encode_cp932_strict(&record)?;
    if encoded.len() != 120 {
        return Err(format!(
            "終了レコード長が120バイトではありません: {}バイト",
            encoded.len()
        ));
    }

    Ok(record)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ResultRecordInput {
    pub customer_number: String,
    pub amount: i64,
    pub result_code: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ValidateResultTrailerInput {
    pub trailer_total_count: i64,
    pub trailer_total_amount: i64,
    pub trailer_paid_count: i64,
    pub trailer_paid_amount: i64,
    pub trailer_failed_count: i64,
    pub trailer_failed_amount: i64,
    pub export_total_count: i64,
    pub export_total_amount: i64,
    pub records: Vec<ResultRecordInput>,
}

pub fn validate_result_trailer(input: &ValidateResultTrailerInput) -> Result<Vec<String>, String> {
    let mut errors: Vec<String> = Vec::new();

    let paid: Vec<&ResultRecordInput> = input
        .records
        .iter()
        .filter(|r| r.result_code == "0")
        .collect();
    let failed: Vec<&ResultRecordInput> = input
        .records
        .iter()
        .filter(|r| r.result_code != "0")
        .collect();

    let total_count_expected: i64 = input.records.len() as i64;
    let total_amount_expected: i64 = input.records.iter().map(|r| r.amount).sum();
    let paid_count_expected: i64 = paid.len() as i64;
    let paid_amount_expected: i64 = paid.iter().map(|r| r.amount).sum();
    let failed_count_expected: i64 = failed.len() as i64;
    let failed_amount_expected: i64 = failed.iter().map(|r| r.amount).sum();

    let checks: &[(&str, i64, i64)] = &[
        (
            "total_count",
            input.trailer_total_count,
            total_count_expected,
        ),
        (
            "total_amount",
            input.trailer_total_amount,
            total_amount_expected,
        ),
        (
            "paid_count",
            input.trailer_paid_count,
            paid_count_expected,
        ),
        (
            "paid_amount",
            input.trailer_paid_amount,
            paid_amount_expected,
        ),
        (
            "failed_count",
            input.trailer_failed_count,
            failed_count_expected,
        ),
        (
            "failed_amount",
            input.trailer_failed_amount,
            failed_amount_expected,
        ),
    ];

    for (key, trailer_value, expected) in checks {
        if trailer_value != expected {
            errors.push(format!("トレーラー{}がデータレコード集計と一致しません", key));
        }
    }

    if input.export_total_count != total_count_expected {
        errors.push("結果ファイルのデータ件数が出力明細件数と一致しません".to_string());
    }
    if input.export_total_amount != total_amount_expected {
        errors.push("結果ファイルの合計金額が出力合計金額と一致しません".to_string());
    }

    Ok(errors)
}

#[pyfunction]
pub fn zengin_build_trailer_json(payload_json: &str) -> PyResult<String> {
    let input: BuildTrailerInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    build_trailer(&input).map_err(PyValueError::new_err)
}

#[pyfunction]
pub fn zengin_build_end_json(_payload_json: &str) -> PyResult<String> {
    build_end().map_err(PyValueError::new_err)
}

#[pyfunction]
pub fn zengin_validate_result_trailer_json(payload_json: &str) -> PyResult<String> {
    let input: ValidateResultTrailerInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    let errors = validate_result_trailer(&input).map_err(PyValueError::new_err)?;
    serde_json::to_string(&errors).map_err(|e| PyValueError::new_err(e.to_string()))
}

#[cfg(test)]
mod zengin_trailer_tests {
    use super::*;

    fn valid_trailer_input() -> BuildTrailerInput {
        BuildTrailerInput {
            total_count: 3,
            total_amount: 123450,
            paid_count: 2,
            paid_amount: 82300,
            failed_count: 1,
            failed_amount: 41150,
        }
    }

    #[test]
    fn build_trailer_valid() {
        let input = valid_trailer_input();
        let record = build_trailer(&input).expect("トレーラーレコード構築が成功すべき");
        assert_eq!(record.len(), 120, "トレーラーレコードは120文字であるべき");
        assert_eq!(&record[0..1], "8", "レコード種別は8であるべき");
    }

    #[test]
    fn build_trailer_encoded_is_120_bytes() {
        let input = valid_trailer_input();
        let record = build_trailer(&input).expect("トレーラーレコード構築が成功すべき");
        let encoded = encode_cp932_strict(&record).expect("CP932エンコードが成功すべき");
        assert_eq!(encoded.len(), 120, "トレーラーレコードは120バイトであるべき");
    }

    #[test]
    fn build_end_valid() {
        let record = build_end().expect("終了レコード構築が成功すべき");
        assert_eq!(record.len(), 120, "終了レコードは120文字であるべき");
        assert_eq!(&record[0..1], "9", "レコード種別は9であるべき");
    }

    #[test]
    fn build_end_encoded_is_120_bytes() {
        let record = build_end().expect("終了レコード構築が成功すべき");
        let encoded = encode_cp932_strict(&record).expect("CP932エンコードが成功すべき");
        assert_eq!(encoded.len(), 120, "終了レコードは120バイトであるべき");
    }

    #[test]
    fn validate_result_trailer_all_match() {
        let input = ValidateResultTrailerInput {
            trailer_total_count: 3,
            trailer_total_amount: 123450,
            trailer_paid_count: 2,
            trailer_paid_amount: 82300,
            trailer_failed_count: 1,
            trailer_failed_amount: 41150,
            export_total_count: 3,
            export_total_amount: 123450,
            records: vec![
                ResultRecordInput {
                    customer_number: "0001000000000000001".to_string(),
                    amount: 50000,
                    result_code: "0".to_string(),
                },
                ResultRecordInput {
                    customer_number: "0001000000000000002".to_string(),
                    amount: 32300,
                    result_code: "0".to_string(),
                },
                ResultRecordInput {
                    customer_number: "0001000000000000003".to_string(),
                    amount: 41150,
                    result_code: "1".to_string(),
                },
            ],
        };
        let errors = validate_result_trailer(&input).expect("検証が成功すべき");
        assert!(errors.is_empty(), "すべて一致する場合はエラーがないべき: {:?}", errors);
    }

    #[test]
    fn validate_result_trailer_total_count_mismatch() {
        let mut input = ValidateResultTrailerInput {
            trailer_total_count: 5, // 実際は3件
            trailer_total_amount: 123450,
            trailer_paid_count: 2,
            trailer_paid_amount: 82300,
            trailer_failed_count: 1,
            trailer_failed_amount: 41150,
            export_total_count: 3,
            export_total_amount: 123450,
            records: vec![
                ResultRecordInput {
                    customer_number: "0001000000000000001".to_string(),
                    amount: 50000,
                    result_code: "0".to_string(),
                },
                ResultRecordInput {
                    customer_number: "0001000000000000002".to_string(),
                    amount: 32300,
                    result_code: "0".to_string(),
                },
                ResultRecordInput {
                    customer_number: "0001000000000000003".to_string(),
                    amount: 41150,
                    result_code: "1".to_string(),
                },
            ],
        };
        let errors = validate_result_trailer(&input).expect("検証が成功すべき");
        assert!(!errors.is_empty(), "total_count 不一致時にエラーがあるべき");
        assert!(
            errors.iter().any(|e| e.contains("total_count")),
            "total_count エラーメッセージを含むべき: {:?}",
            errors
        );
    }

    #[test]
    fn validate_result_trailer_export_count_mismatch() {
        let mut input = ValidateResultTrailerInput {
            trailer_total_count: 3,
            trailer_total_amount: 123450,
            trailer_paid_count: 2,
            trailer_paid_amount: 82300,
            trailer_failed_count: 1,
            trailer_failed_amount: 41150,
            export_total_count: 5, // 実際は3件
            export_total_amount: 123450,
            records: vec![
                ResultRecordInput {
                    customer_number: "0001000000000000001".to_string(),
                    amount: 50000,
                    result_code: "0".to_string(),
                },
                ResultRecordInput {
                    customer_number: "0001000000000000002".to_string(),
                    amount: 32300,
                    result_code: "0".to_string(),
                },
                ResultRecordInput {
                    customer_number: "0001000000000000003".to_string(),
                    amount: 41150,
                    result_code: "1".to_string(),
                },
            ],
        };
        let errors = validate_result_trailer(&input).expect("検証が成功すべき");
        assert!(!errors.is_empty(), "export_total_count 不一致時にエラーがあるべき");
        assert!(
            errors.iter().any(|e| e.contains("出力明細件数")),
            "出力明細件数エラーメッセージを含むべき: {:?}",
            errors
        );
    }

    #[test]
    fn validate_result_trailer_export_amount_mismatch() {
        let mut input = ValidateResultTrailerInput {
            trailer_total_count: 3,
            trailer_total_amount: 123450,
            trailer_paid_count: 2,
            trailer_paid_amount: 82300,
            trailer_failed_count: 1,
            trailer_failed_amount: 41150,
            export_total_count: 3,
            export_total_amount: 999999, // 実際は123450
            records: vec![
                ResultRecordInput {
                    customer_number: "0001000000000000001".to_string(),
                    amount: 50000,
                    result_code: "0".to_string(),
                },
                ResultRecordInput {
                    customer_number: "0001000000000000002".to_string(),
                    amount: 32300,
                    result_code: "0".to_string(),
                },
                ResultRecordInput {
                    customer_number: "0001000000000000003".to_string(),
                    amount: 41150,
                    result_code: "1".to_string(),
                },
            ],
        };
        let errors = validate_result_trailer(&input).expect("検証が成功すべき");
        assert!(!errors.is_empty(), "export_total_amount 不一致時にエラーがあるべき");
        assert!(
            errors.iter().any(|e| e.contains("合計金額")),
            "合計金額エラーメッセージを含むべき: {:?}",
            errors
        );
    }

    #[test]
    fn validate_result_trailer_empty_records() {
        let input = ValidateResultTrailerInput {
            trailer_total_count: 0,
            trailer_total_amount: 0,
            trailer_paid_count: 0,
            trailer_paid_amount: 0,
            trailer_failed_count: 0,
            trailer_failed_amount: 0,
            export_total_count: 0,
            export_total_amount: 0,
            records: vec![],
        };
        let errors = validate_result_trailer(&input).expect("検証が成功すべき");
        assert!(errors.is_empty(), "空レコードで一致する場合はエラーがないべき: {:?}", errors);
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ValidateProfileInput {
    pub payment_method: String,
    pub direct_debit_status: String,
    pub bank_code: String,
    pub branch_code: String,
    pub account_type: String,
    pub account_number: String,
    pub account_holder_kana: String,
    pub customer_number: String,
    pub new_code: String,
}

pub fn validate_profile_for_zengin(input: &ValidateProfileInput) -> Result<Vec<String>, String> {
    let mut errors: Vec<String> = Vec::new();

    if input.payment_method != "direct_debit" && input.payment_method != "口座振替" {
        errors.push("支払方法が口座振替ではありません".to_string());
    }
    if input.direct_debit_status != "active" {
        errors.push("口座振替状態がactiveではありません".to_string());
    }
    if let Err(e) = format_n(&input.bank_code, 4) {
        errors.push(format!("銀行コード: {e}"));
    }
    if let Err(e) = format_n(&input.branch_code, 3) {
        errors.push(format!("支店コード: {e}"));
    }
    if !matches!(input.account_type.as_str(), "1" | "2" | "3" | "9") {
        errors.push("保護者側の預金種目が不正です".to_string());
    }
    if let Err(e) = format_n(&input.account_number, 7) {
        errors.push(format!("口座番号: {e}"));
    }
    if let Err(e) = format_c(&input.account_holder_kana, 30) {
        errors.push(format!("口座名義カナ: {e}"));
    }
    if let Err(e) = format_n(&input.customer_number, 20) {
        errors.push(format!("顧客番号: {e}"));
    }
    if !matches!(input.new_code.as_str(), "0" | "1" | "2") {
        errors.push("新規コードが不正です".to_string());
    }

    Ok(errors)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ComputeReopenDeltaInput {
    pub current_count: i64,
    pub current_amount: i64,
    pub estimated_count: i64,
    pub estimated_amount: i64,
    pub changed_claims: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct ComputeReopenDeltaOutput {
    pub level: String,
    pub current_amount: i64,
    pub current_count: i64,
    pub estimated_amount: i64,
    pub estimated_count: i64,
    pub delta_amount: i64,
    pub delta_count: i64,
    pub changed_claims: i64,
}

pub fn compute_reopen_delta(input: &ComputeReopenDeltaInput) -> ComputeReopenDeltaOutput {
    let delta_amount = input.estimated_amount - input.current_amount;
    let delta_count = input.estimated_count - input.current_count;
    let level = if delta_amount == 0 && delta_count == 0 && input.changed_claims == 0 {
        "L0".to_string()
    } else {
        "L1".to_string()
    };

    ComputeReopenDeltaOutput {
        level,
        current_amount: input.current_amount,
        current_count: input.current_count,
        estimated_amount: input.estimated_amount,
        estimated_count: input.estimated_count,
        delta_amount,
        delta_count,
        changed_claims: input.changed_claims,
    }
}

#[pyfunction]
pub fn zengin_validate_profile_for_zengin_json(payload_json: &str) -> PyResult<String> {
    let input: ValidateProfileInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    let errors = validate_profile_for_zengin(&input).map_err(PyValueError::new_err)?;
    serde_json::to_string(&errors).map_err(|e| PyValueError::new_err(e.to_string()))
}

#[pyfunction]
pub fn zengin_compute_reopen_delta_json(payload_json: &str) -> PyResult<String> {
    let input: ComputeReopenDeltaInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    let output = compute_reopen_delta(&input);
    serde_json::to_string(&output).map_err(|e| PyValueError::new_err(e.to_string()))
}

#[cfg(test)]
mod zengin_profile_tests {
    use super::*;

    fn valid_profile_input() -> ValidateProfileInput {
        ValidateProfileInput {
            payment_method: "direct_debit".to_string(),
            direct_debit_status: "active".to_string(),
            bank_code: "0001".to_string(),
            branch_code: "001".to_string(),
            account_type: "1".to_string(),
            account_number: "0012345".to_string(),
            account_holder_kana: "TANAKA TARO".to_string(),
            customer_number: "0001000000000000001".to_string(),
            new_code: "0".to_string(),
        }
    }

    #[test]
    fn validate_profile_for_zengin_valid() {
        let input = valid_profile_input();
        let errors = validate_profile_for_zengin(&input).expect("プロファイル検証が成功すべき");
        assert!(errors.is_empty(), "有効なプロファイルはエラーがないべき: {:?}", errors);
    }

    #[test]
    fn validate_profile_for_zengin_invalid_payment_method() {
        let mut input = valid_profile_input();
        input.payment_method = "cash".to_string();
        let errors = validate_profile_for_zengin(&input).expect("プロファイル検証が成功すべき");
        assert!(!errors.is_empty(), "不正な支払方法はエラーがあるべき");
    }

    #[test]
    fn validate_profile_for_zengin_invalid_account_type() {
        let mut input = valid_profile_input();
        input.account_type = "5".to_string();
        let errors = validate_profile_for_zengin(&input).expect("プロファイル検証が成功すべき");
        assert!(!errors.is_empty(), "不正な預金種目はエラーがあるべき");
        assert!(
            errors.iter().any(|e| e.contains("預金種目")),
            "預金種目エラーメッセージを含むべき: {:?}",
            errors
        );
    }

    #[test]
    fn validate_profile_for_zengin_invalid_new_code() {
        let mut input = valid_profile_input();
        input.new_code = "9".to_string();
        let errors = validate_profile_for_zengin(&input).expect("プロファイル検証が成功すべき");
        assert!(!errors.is_empty(), "不正な新規コードはエラーがあるべき");
    }

    #[test]
    fn validate_profile_for_zengin_bank_code_too_long() {
        let mut input = valid_profile_input();
        input.bank_code = "00001".to_string(); // 5桁（4桁超過）
        let errors = validate_profile_for_zengin(&input).expect("プロファイル検証が成功すべき");
        assert!(!errors.is_empty(), "銀行コード超過はエラーがあるべき");
    }

    #[test]
    fn compute_reopen_delta_l0() {
        let input = ComputeReopenDeltaInput {
            current_count: 3,
            current_amount: 123450,
            estimated_count: 3,
            estimated_amount: 123450,
            changed_claims: 0,
        };
        let output = compute_reopen_delta(&input);
        assert_eq!(output.level, "L0", "差分なしはL0であるべき");
        assert_eq!(output.delta_amount, 0);
        assert_eq!(output.delta_count, 0);
    }

    #[test]
    fn compute_reopen_delta_l1_amount_diff() {
        let input = ComputeReopenDeltaInput {
            current_count: 3,
            current_amount: 100000,
            estimated_count: 3,
            estimated_amount: 150000,
            changed_claims: 0,
        };
        let output = compute_reopen_delta(&input);
        assert_eq!(output.level, "L1", "金額差分ありはL1であるべき");
        assert_eq!(output.delta_amount, 50000);
    }

    #[test]
    fn compute_reopen_delta_l1_changed_claims() {
        let input = ComputeReopenDeltaInput {
            current_count: 3,
            current_amount: 100000,
            estimated_count: 3,
            estimated_amount: 100000,
            changed_claims: 1,
        };
        let output = compute_reopen_delta(&input);
        assert_eq!(output.level, "L1", "請求変更ありはL1であるべき");
    }

    #[test]
    fn compute_reopen_delta_negative_delta() {
        let input = ComputeReopenDeltaInput {
            current_count: 5,
            current_amount: 200000,
            estimated_count: 3,
            estimated_amount: 150000,
            changed_claims: 2,
        };
        let output = compute_reopen_delta(&input);
        assert_eq!(output.delta_amount, -50000);
        assert_eq!(output.delta_count, -2);
        assert_eq!(output.level, "L1");
    }
}
