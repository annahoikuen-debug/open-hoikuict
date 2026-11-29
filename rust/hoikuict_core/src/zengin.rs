use encoding_rs::SHIFT_JIS;
use serde::Serialize;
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
