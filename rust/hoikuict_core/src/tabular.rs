//! CSV / XLSX の読み書きユーティリティ（Phase R5: R5-01〜R5-05, R5-23）。
//!
//! 対応元: `open-hoikuict/data_transfer_service.py`, `open-hoikuict/ninka_transfer_service.py`
//! - `_read_csv_matrix`（R5-01）
//! - `build_csv_content`（R5-02）
//! - `_xlsx_column_name` / `_xlsx_column_index`（R5-03）
//! - `_read_xlsx_matrix` + Zip ボム対策（R5-04）
//! - `build_xlsx_content`（R5-05）
//! - `rewrite_xlsx_cells`（R5-23）

use std::collections::{BTreeMap, HashMap};
use std::io::{Cursor, Read, Write};

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use encoding_rs::SHIFT_JIS;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::pyfunction;
use pyo3::PyResult;
use serde_json::Value;
use zip::read::ZipArchive;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const MAX_XLSX_ENTRIES: usize = 500;
const MAX_XLSX_ENTRY_BYTES: usize = 10 * 1024 * 1024;
const MAX_XLSX_TOTAL_BYTES: u64 = 20 * 1024 * 1024;
/// Excel の正規最大列数（XFD = 16384 列）。これを超える列参照は不正として拒否する。
const MAX_XLSX_COLS: usize = 16_384;
/// Excel の正規最大行数。
const MAX_XLSX_ROWS: usize = 1_048_576;
/// 1 シートで確保を許すセル総数（空欄の埋め草を含む）。疎な列参照によるメモリ枯渇を防ぐ。
const MAX_XLSX_TOTAL_CELLS: usize = 2_000_000;

// ============================================================================
// R5-01: read_csv_matrix
// ============================================================================

/// UTF-8 BOM / CP932 自動判別の RFC4180 CSV 行列パーサ（Python `_read_csv_matrix` 等価）。
pub fn read_csv_matrix(content: &[u8]) -> Result<Vec<Vec<String>>, String> {
    let text = decode_text(content)?;
    Ok(parse_csv_text(&text))
}

/// UTF-8（BOM あり）→ UTF-8 → 失敗時 CP932 の順でデコードする。
fn decode_text(content: &[u8]) -> Result<String, String> {
    if let Some(rest) = content.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        if let Ok(s) = std::str::from_utf8(rest) {
            return Ok(s.to_string());
        }
    }
    match std::str::from_utf8(content) {
        Ok(s) => Ok(s.to_string()),
        Err(_) => {
            let (cow, _, had_errors) = SHIFT_JIS.decode(content);
            if had_errors {
                return Err(
                    "CSV テキストの文字コードを判定できません（UTF-8 / CP932 のいずれでもありません）。"
                        .to_string(),
                );
            }
            Ok(cow.into_owned())
        }
    }
}

/// RFC4180 互換の CSV パーサ（Python csv.reader と同じ挙動）。
fn parse_csv_text(text: &str) -> Vec<Vec<String>> {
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
                if field.is_empty() && row.is_empty() {
                    rows.push(Vec::new());
                } else {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
            }
            '\n' => {
                if field.is_empty() && row.is_empty() {
                    rows.push(Vec::new());
                } else {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
            }
            _ => field.push(c),
        }
    }
    if in_quotes || !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

// ============================================================================
// R5-02: build_csv_bytes
// ============================================================================

/// 行列を BOM 付き UTF-8 CSV バイト列へ変換（Python `build_csv_content` 等価）。
pub fn build_csv_bytes(rows: &[Vec<String>]) -> Vec<u8> {
    let mut out = String::with_capacity(rows.len() * 32 + 3);
    out.push('\u{feff}');
    for row in rows {
        let line = row
            .iter()
            .map(|cell| csv_quote_field(&sanitize_cell(cell)))
            .collect::<Vec<_>>()
            .join(",");
        out.push_str(&line);
        out.push_str("\r\n");
    }
    out.into_bytes()
}

/// Python `common.csv_utils.sanitize_csv_cell` と等価なセル無害化。
/// `^[\s]*[=+\-@\t\r]` に一致し、数値リテラルでない文字列の先頭に `'` を付与する。
pub(crate) fn sanitize_cell(value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    let is_trigger = |c: char| matches!(c, '=' | '+' | '-' | '@' | '\t' | '\r');
    let first_non_other_ws = value
        .chars()
        .find(|&c| !c.is_whitespace() || c == '\t' || c == '\r');
    let matches_prefix = first_non_other_ws.map_or(false, is_trigger);
    if !matches_prefix {
        return value.to_string();
    }
    let cleaned = value.replace(',', "");
    if cleaned.trim().parse::<f64>().is_ok() {
        return value.to_string();
    }
    format!("'{value}")
}

/// CSV フィールドをクォート（カンマ・ダブルクォート・改行を含む場合）。
/// Python `csv.writer`（QUOTE_MINIMAL / lineterminator="\r\n"）と同じ規則。
pub(crate) fn csv_quote_field(cell: &str) -> String {
    if cell.contains(',') || cell.contains('"') || cell.contains('\n') || cell.contains('\r') {
        format!("\"{}\"", cell.replace('"', "\"\""))
    } else {
        cell.to_string()
    }
}

// ============================================================================
// R5-03: xlsx_column_name / xlsx_column_index / split_cell_ref
// ============================================================================

/// Excel 列名（A, B, ..., Z, AA, ...）を 0 ベースのインデックスに変換。
pub fn xlsx_column_name(index: usize) -> String {
    let mut name = String::new();
    let mut current = index + 1;
    while current > 0 {
        current -= 1;
        let c = char::from(b'A' + (current % 26) as u8);
        name.insert(0, c);
        current /= 26;
    }
    name
}

/// Excel セル参照（例: "A1", "BC12"）から 0 ベース列インデックスを取得。
pub fn xlsx_column_index(cell_ref: &str) -> usize {
    let mut index = 0usize;
    for ch in cell_ref.chars() {
        if !ch.is_ascii_alphabetic() {
            break;
        }
        let upper = ch.to_ascii_uppercase();
        // 極端に長い列名でもオーバーフローさせない（飽和演算）。
        // 上限超過の判定は呼び出し側（`MAX_XLSX_COLS`）で行う。
        index = index
            .saturating_mul(26)
            .saturating_add(upper as usize - b'A' as usize + 1);
    }
    index.saturating_sub(1)
}

/// 行を `col_idx` まで空欄で埋める。列数・セル総数の上限を超える場合はエラー。
fn pad_row_to_col(
    row: &mut Vec<String>,
    col_idx: usize,
    total_cells: &mut usize,
) -> Result<(), String> {
    if col_idx >= MAX_XLSX_COLS {
        return Err("Excel ファイルの列数が許容上限を超えています。".to_string());
    }
    let needed = (col_idx + 1).saturating_sub(row.len());
    if needed > 0 {
        *total_cells = total_cells.saturating_add(needed);
        if *total_cells > MAX_XLSX_TOTAL_CELLS {
            return Err("Excel ファイルのセル数が許容上限を超えています。".to_string());
        }
        row.resize(col_idx + 1, String::new());
    }
    Ok(())
}

/// 行を 1 つ追加する。行数の上限を超える場合はエラー。
fn push_row_checked(
    rows: &mut Vec<Vec<String>>,
    row: Vec<String>,
) -> Result<(), String> {
    if rows.len() >= MAX_XLSX_ROWS {
        return Err("Excel ファイルの行数が許容上限を超えています。".to_string());
    }
    rows.push(row);
    Ok(())
}

/// セル参照から (列インデックス, 行番号) を分解。
pub fn split_cell_ref(cell_ref: &str) -> (usize, usize) {
    let split_pos = cell_ref
        .char_indices()
        .find(|(_, c)| c.is_ascii_digit())
        .map(|(idx, _)| idx)
        .unwrap_or(cell_ref.len());
    let col_str = &cell_ref[..split_pos];
    let row_str = &cell_ref[split_pos..];
    let col = xlsx_column_index(col_str);
    let row: usize = row_str.parse().unwrap_or(0);
    (col, row)
}

/// セル参照の妥当性を検証し、(列名大文字, 行番号) を返す。
fn parse_valid_cell_ref(cell_ref: &str) -> Result<(String, usize), String> {
    let upper = cell_ref.to_ascii_uppercase();
    let split_pos = upper
        .char_indices()
        .find(|(_, c)| c.is_ascii_digit())
        .map(|(idx, _)| idx);
    let Some(pos) = split_pos else {
        return Err(format!("セル参照が不正です: {cell_ref}"));
    };
    let col_part = &upper[..pos];
    let row_part = &upper[pos..];
    if col_part.is_empty()
        || !col_part.chars().all(|c| c.is_ascii_uppercase())
        || row_part.is_empty()
        || row_part.starts_with('0')
        || !row_part.chars().all(|c| c.is_ascii_digit())
    {
        return Err(format!("セル参照が不正です: {cell_ref}"));
    }
    let row_num: usize = row_part
        .parse()
        .map_err(|_| format!("セル参照が不正です: {cell_ref}"))?;
    Ok((col_part.to_string(), row_num))
}

// ============================================================================
// XML ヘルパー（UTF-8 安全・名前空間非依存）
// ============================================================================

fn escape_xml_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

fn escape_xml_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

fn unescape_xml(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp_idx) = rest.find('&') {
        out.push_str(&rest[..amp_idx]);
        let after_amp = &rest[amp_idx..];
        if let Some(semi_idx) = after_amp.find(';') {
            let entity = &after_amp[1..semi_idx];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => entity[1..]
                    .parse::<u32>()
                    .ok()
                    .and_then(char::from_u32),
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &after_amp[semi_idx + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &rest[amp_idx + 1..];
    }
    out.push_str(rest);
    out
}

#[derive(Debug, Clone)]
enum XmlToken<'a> {
    StartTag {
        local_name: &'a str,
        attrs_str: &'a str,
        self_closing: bool,
    },
    EndTag {
        local_name: &'a str,
    },
    Text(&'a str),
}

fn strip_ns(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// 簡易 XML トークナイザ（UTF-8 char 境界安全）。
fn tokenize_xml<'a>(xml: &'a str) -> Vec<XmlToken<'a>> {
    let mut tokens = Vec::new();
    let mut pos = 0usize;
    let bytes = xml.as_bytes();
    while pos < bytes.len() {
        let Some(lt_rel) = xml[pos..].find('<') else {
            let text = &xml[pos..];
            if !text.is_empty() {
                tokens.push(XmlToken::Text(text));
            }
            break;
        };
        if lt_rel > 0 {
            tokens.push(XmlToken::Text(&xml[pos..pos + lt_rel]));
        }
        let tag_start = pos + lt_rel;
        if xml[tag_start..].starts_with("<!--") {
            if let Some(end_rel) = xml[tag_start + 4..].find("-->") {
                pos = tag_start + 4 + end_rel + 3;
                continue;
            } else {
                break;
            }
        }
        if xml[tag_start..].starts_with("<?") {
            if let Some(end_rel) = xml[tag_start + 2..].find("?>") {
                pos = tag_start + 2 + end_rel + 2;
                continue;
            } else {
                break;
            }
        }
        if xml[tag_start..].starts_with("<![CDATA[") {
            if let Some(end_rel) = xml[tag_start + 9..].find("]]>") {
                tokens.push(XmlToken::Text(&xml[tag_start + 9..tag_start + 9 + end_rel]));
                pos = tag_start + 9 + end_rel + 3;
                continue;
            } else {
                break;
            }
        }
        let Some(gt_rel) = find_tag_close(&xml[tag_start + 1..]) else {
            break;
        };
        let inner = &xml[tag_start + 1..tag_start + 1 + gt_rel];
        pos = tag_start + 1 + gt_rel + 1;

        let trimmed = inner.trim();
        if let Some(end_name) = trimmed.strip_prefix('/') {
            let name = end_name.split_whitespace().next().unwrap_or("");
            tokens.push(XmlToken::EndTag {
                local_name: strip_ns(name),
            });
        } else {
            let (body, self_closing) = if let Some(stripped) = trimmed.strip_suffix('/') {
                (stripped.trim_end(), true)
            } else {
                (trimmed, false)
            };
            let split_at = body
                .char_indices()
                .find(|(_, c)| c.is_whitespace())
                .map(|(i, _)| i)
                .unwrap_or(body.len());
            let raw_name = &body[..split_at];
            let attrs_str = body[split_at..].trim();
            tokens.push(XmlToken::StartTag {
                local_name: strip_ns(raw_name),
                attrs_str,
                self_closing,
            });
        }
    }
    tokens
}

/// クォート内の `>` を無視してタグ終端 `>` のバイトオフセットを返す。
fn find_tag_close(s: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (idx, ch) in s.char_indices() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == '>' => return Some(idx),
            None => {}
        }
    }
    None
}

/// 属性文字列から属性値（名前空間プレフィックス無視可）を取得する。
fn get_xml_attr(attrs_str: &str, target: &str) -> Option<String> {
    let mut rest = attrs_str.trim();
    while !rest.is_empty() {
        let Some(eq_idx) = rest.find('=') else {
            break;
        };
        let raw_key = rest[..eq_idx].trim();
        let after_eq = rest[eq_idx + 1..].trim_start();
        let Some(quote_char) = after_eq.chars().next().filter(|&c| c == '"' || c == '\'') else {
            break;
        };
        let val_start = quote_char.len_utf8();
        let Some(val_end) = after_eq[val_start..].find(quote_char) else {
            break;
        };
        let raw_val = &after_eq[val_start..val_start + val_end];
        if raw_key == target || strip_ns(raw_key) == target {
            return Some(unescape_xml(raw_val));
        }
        rest = after_eq[val_start + val_end + quote_char.len_utf8()..].trim_start();
    }
    None
}

// ============================================================================
// R5-04: read_xlsx_matrix + Zip ボム対策
// ============================================================================

fn read_zip_member_bounded<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    path: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let mut file = archive
        .by_name(path)
        .map_err(|_| format!("Excel 内のファイルが見つかりません: {path}"))?;
    if file.size() > max_bytes as u64 {
        return Err("Excel ファイルのサイズが許容上限を超えています。".to_string());
    }
    let mut buf = Vec::new();
    file.by_ref()
        .take((max_bytes + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("Excel 読み込みエラー: {e}"))?;
    if buf.len() > max_bytes {
        return Err("Excel ファイルの展開サイズが許容上限を超えています。".to_string());
    }
    Ok(buf)
}

fn read_shared_strings<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
) -> Result<Vec<String>, String> {
    let has_shared = (0..archive.len()).any(|i| {
        archive
            .by_index(i)
            .map(|f| f.name() == "xl/sharedStrings.xml")
            .unwrap_or(false)
    });
    if !has_shared {
        return Ok(Vec::new());
    }
    let raw = read_zip_member_bounded(archive, "xl/sharedStrings.xml", MAX_XLSX_ENTRY_BYTES)?;
    let xml = String::from_utf8(raw).map_err(|_| "sharedStrings.xml の文字コードが不正です。".to_string())?;

    let mut strings = Vec::new();
    let mut in_si = false;
    let mut in_t = false;
    let mut current_si = String::new();

    for token in tokenize_xml(&xml) {
        match token {
            XmlToken::StartTag {
                local_name,
                self_closing,
                ..
            } => {
                if local_name == "si" && !self_closing {
                    in_si = true;
                    current_si.clear();
                } else if local_name == "si" && self_closing {
                    strings.push(String::new());
                } else if in_si && local_name == "t" && !self_closing {
                    in_t = true;
                }
            }
            XmlToken::EndTag { local_name } => {
                if local_name == "t" {
                    in_t = false;
                } else if local_name == "si" && in_si {
                    in_si = false;
                    strings.push(std::mem::take(&mut current_si));
                }
            }
            XmlToken::Text(t) => {
                if in_si && in_t {
                    current_si.push_str(&unescape_xml(t));
                }
            }
        }
    }
    Ok(strings)
}

/// Zip ボム対策：展開サイズ上限ガード付きの XLSX 行列パーサ（Python `_read_xlsx_matrix` 等価）。
/// 1 シートのみ対応。計算結果のない数式は拒否。
pub fn read_xlsx_matrix(content: &[u8]) -> Result<Vec<Vec<String>>, String> {
    let mut archive = ZipArchive::new(Cursor::new(content))
        .map_err(|_| "Excel ファイルを読み込めません。".to_string())?;

    if archive.len() > MAX_XLSX_ENTRIES {
        return Err("Excel ファイルのエントリ数が許容上限を超えています。".to_string());
    }

    let mut total_uncompressed = 0u64;
    let mut sheet_paths: Vec<String> = Vec::new();
    for i in 0..archive.len() {
        let file = archive
            .by_index(i)
            .map_err(|e| format!("ZIP エントリ読み込みエラー: {e}"))?;
        total_uncompressed = total_uncompressed.saturating_add(file.size());
        if total_uncompressed > MAX_XLSX_TOTAL_BYTES {
            return Err("Excel ファイルの展開合計サイズが許容上限を超えています。".to_string());
        }
        let name = file.name();
        if name.starts_with("xl/worksheets/") && name.ends_with(".xml") {
            sheet_paths.push(name.to_string());
        }
    }
    sheet_paths.sort();
    if sheet_paths.len() != 1 {
        return Err("Excel ファイルは 1 シートのみ対応しています。".to_string());
    }

    let shared_strings = read_shared_strings(&mut archive)?;
    let sheet_raw = read_zip_member_bounded(&mut archive, &sheet_paths[0], MAX_XLSX_ENTRY_BYTES)?;
    let sheet_xml =
        String::from_utf8(sheet_raw).map_err(|_| "シート XML の文字コードが不正です。".to_string())?;

    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut total_cells: usize = 0;
    let mut in_sheet_data = false;
    let mut in_row = false;
    let mut current_row: Vec<String> = Vec::new();

    let mut in_cell = false;
    let mut cell_ref = String::new();
    let mut cell_type = String::new();
    let mut has_formula = false;
    let mut has_value_node = false;
    let mut in_v = false;
    let mut in_t = false;
    let mut v_text = String::new();
    let mut inline_text = String::new();

    for token in tokenize_xml(&sheet_xml) {
        match token {
            XmlToken::StartTag {
                local_name,
                attrs_str,
                self_closing,
            } => {
                if local_name == "sheetData" {
                    if !self_closing {
                        in_sheet_data = true;
                    }
                    continue;
                }
                if !in_sheet_data {
                    continue;
                }
                if local_name == "row" {
                    if self_closing {
                        push_row_checked(&mut rows, Vec::new())?;
                    } else {
                        in_row = true;
                        current_row.clear();
                    }
                } else if in_row && local_name == "c" {
                    cell_ref = get_xml_attr(attrs_str, "r").unwrap_or_default();
                    cell_type = get_xml_attr(attrs_str, "t").unwrap_or_default();
                    has_formula = false;
                    has_value_node = false;
                    v_text.clear();
                    inline_text.clear();
                    if self_closing {
                        let col_idx = xlsx_column_index(&cell_ref);
                        pad_row_to_col(&mut current_row, col_idx, &mut total_cells)?;
                    } else {
                        in_cell = true;
                    }
                } else if in_cell && local_name == "f" {
                    has_formula = true;
                } else if in_cell && local_name == "v" {
                    has_value_node = true;
                    if !self_closing {
                        in_v = true;
                    }
                } else if in_cell && local_name == "t" && !self_closing {
                    in_t = true;
                }
            }
            XmlToken::EndTag { local_name } => {
                if local_name == "sheetData" {
                    in_sheet_data = false;
                } else if local_name == "row" && in_row {
                    in_row = false;
                    push_row_checked(&mut rows, std::mem::take(&mut current_row))?;
                } else if local_name == "c" && in_cell {
                    in_cell = false;
                    in_v = false;
                    in_t = false;
                    if has_formula && !has_value_node {
                        return Err(format!(
                            "{cell_ref} に計算結果のない数式があります。Excelで再計算・保存してから取り込んでください。"
                        ));
                    }
                    let col_idx = xlsx_column_index(&cell_ref);
                    pad_row_to_col(&mut current_row, col_idx, &mut total_cells)?;
                    let resolved = if cell_type == "inlineStr" {
                        std::mem::take(&mut inline_text)
                    } else if !has_value_node {
                        String::new()
                    } else if cell_type == "s" {
                        v_text
                            .trim()
                            .parse::<usize>()
                            .ok()
                            .and_then(|idx| shared_strings.get(idx).cloned())
                            .unwrap_or_default()
                    } else if cell_type == "b" {
                        if v_text.trim() == "1" {
                            "true".to_string()
                        } else {
                            "false".to_string()
                        }
                    } else {
                        std::mem::take(&mut v_text)
                    };
                    current_row[col_idx] = resolved;
                } else if local_name == "v" {
                    in_v = false;
                } else if local_name == "t" {
                    in_t = false;
                }
            }
            XmlToken::Text(t) => {
                if in_cell && in_v {
                    v_text.push_str(&unescape_xml(t));
                } else if in_cell && in_t && cell_type == "inlineStr" {
                    inline_text.push_str(&unescape_xml(t));
                }
            }
        }
    }

    Ok(rows)
}

// ============================================================================
// R5-05: build_xlsx_bytes
// ============================================================================

/// 行列を単一シート .xlsx バイト列へ変換（Python `build_xlsx_content` 等価）。
pub fn build_xlsx_bytes(rows: &[Vec<String>], sheet_name: &str) -> Result<Vec<u8>, String> {
    let truncated: String = sheet_name.chars().take(31).collect();
    let safe_sheet_name = if truncated.is_empty() {
        "Sheet1".to_string()
    } else {
        truncated
    };

    let mut row_xml_parts = String::new();
    for (row_idx, row) in rows.iter().enumerate() {
        let row_num = row_idx + 1;
        row_xml_parts.push_str(&format!("<row r=\"{row_num}\">"));
        for (col_idx, cell) in row.iter().enumerate() {
            let cell_ref = format!("{}{}", xlsx_column_name(col_idx), row_num);
            let escaped = escape_xml_text(cell);
            row_xml_parts.push_str(&format!(
                "<c r=\"{cell_ref}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{escaped}</t></is></c>"
            ));
        }
        row_xml_parts.push_str("</row>");
    }

    let sheet_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">\
         <sheetData>{row_xml_parts}</sheetData></worksheet>"
    );

    let content_types_xml = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
        <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
        <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
        <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
        <Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>\
        <Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>\
        </Types>";

    let rels_xml = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
        <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
        <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/>\
        </Relationships>";

    let workbook_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" \
         xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">\
         <sheets><sheet name=\"{}\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>",
        escape_xml_attr(&safe_sheet_name)
    );

    let workbook_rels_xml = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
        <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
        <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/>\
        </Relationships>";

    let mut zip_buf = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut zip_buf);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, body) in [
            ("[Content_Types].xml", content_types_xml.as_bytes()),
            ("_rels/.rels", rels_xml.as_bytes()),
            ("xl/workbook.xml", workbook_xml.as_bytes()),
            ("xl/_rels/workbook.xml.rels", workbook_rels_xml.as_bytes()),
            ("xl/worksheets/sheet1.xml", sheet_xml.as_bytes()),
        ] {
            writer
                .start_file(name, options)
                .map_err(|e| format!("ZIP 書き込みエラー: {e}"))?;
            writer
                .write_all(body)
                .map_err(|e| format!("ZIP 書き込みエラー: {e}"))?;
        }
        writer.finish().map_err(|e| format!("ZIP 完了エラー: {e}"))?;
    }
    Ok(zip_buf.into_inner())
}

// ============================================================================
// R5-23: rewrite_xlsx_cells
// ============================================================================

fn resolve_part_path(base_part: &str, target: &str) -> String {
    if let Some(stripped) = target.strip_prefix('/') {
        return stripped.to_string();
    }
    let base_dir = base_part.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let mut parts: Vec<&str> = if base_dir.is_empty() {
        Vec::new()
    } else {
        base_dir.split('/').collect()
    };
    for seg in target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn sheet_paths_by_name<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
) -> Result<HashMap<String, String>, String> {
    let wb_raw = read_zip_member_bounded(archive, "xl/workbook.xml", MAX_XLSX_ENTRY_BYTES)
        .map_err(|_| "Excel ブック構造を読み込めません。".to_string())?;
    let rels_raw =
        read_zip_member_bounded(archive, "xl/_rels/workbook.xml.rels", MAX_XLSX_ENTRY_BYTES)
            .map_err(|_| "Excel ブック構造を読み込めません。".to_string())?;

    let wb_xml =
        String::from_utf8(wb_raw).map_err(|_| "Excel ブック構造を読み込めません。".to_string())?;
    let rels_xml =
        String::from_utf8(rels_raw).map_err(|_| "Excel ブック構造を読み込めません。".to_string())?;

    let mut rel_targets = HashMap::new();
    for token in tokenize_xml(&rels_xml) {
        if let XmlToken::StartTag {
            local_name: "Relationship",
            attrs_str,
            ..
        } = token
        {
            if let (Some(id), Some(target)) =
                (get_xml_attr(attrs_str, "Id"), get_xml_attr(attrs_str, "Target"))
            {
                rel_targets.insert(id, resolve_part_path("xl/workbook.xml", &target));
            }
        }
    }

    let mut sheet_paths = HashMap::new();
    for token in tokenize_xml(&wb_xml) {
        if let XmlToken::StartTag {
            local_name: "sheet",
            attrs_str,
            ..
        } = token
        {
            if let (Some(name), Some(rid)) =
                (get_xml_attr(attrs_str, "name"), get_xml_attr(attrs_str, "id"))
            {
                if let Some(target) = rel_targets.get(&rid) {
                    sheet_paths.insert(name, target.clone());
                }
            }
        }
    }
    Ok(sheet_paths)
}

fn format_number_value(val: &serde_json::Number) -> String {
    if let Some(i) = val.as_i64() {
        return i.to_string();
    }
    if let Some(u) = val.as_u64() {
        return u.to_string();
    }
    if let Some(f) = val.as_f64() {
        if f.fract() == 0.0 && f.abs() < (i64::MAX as f64) {
            return (f as i64).to_string();
        }
        return f.to_string();
    }
    val.to_string()
}

fn build_cell_xml(cell_ref: &str, existing_attrs: Option<&str>, formula_xml: &str, value: &Value) -> String {
    let mut attrs = Vec::new();
    let mut has_r = false;
    if let Some(raw_attrs) = existing_attrs {
        let mut rest = raw_attrs.trim();
        while !rest.is_empty() {
            let Some(eq_idx) = rest.find('=') else {
                break;
            };
            let key = rest[..eq_idx].trim();
            let after_eq = rest[eq_idx + 1..].trim_start();
            let Some(q) = after_eq.chars().next().filter(|&c| c == '"' || c == '\'') else {
                break;
            };
            let val_start = q.len_utf8();
            let Some(val_end) = after_eq[val_start..].find(q) else {
                break;
            };
            let val = &after_eq[val_start..val_start + val_end];
            if key != "t" {
                if key == "r" {
                    has_r = true;
                }
                attrs.push(format!("{key}={q}{val}{q}"));
            }
            rest = after_eq[val_start + val_end + q.len_utf8()..].trim_start();
        }
    }
    if !has_r {
        attrs.insert(0, format!("r=\"{cell_ref}\""));
    }

    let (t_attr, body_xml) = match value {
        Value::Null => (None, String::new()),
        Value::String(s) if s.is_empty() => (None, String::new()),
        Value::Number(n) => (None, format!("<v>{}</v>", format_number_value(n))),
        Value::String(s) => (
            Some("t=\"inlineStr\""),
            format!("<is><t>{}</t></is>", escape_xml_text(s)),
        ),
        Value::Bool(b) => (
            Some("t=\"inlineStr\""),
            format!("<is><t>{b}</t></is>"),
        ),
        other => (
            Some("t=\"inlineStr\""),
            format!("<is><t>{}</t></is>", escape_xml_text(&other.to_string())),
        ),
    };

    if let Some(t) = t_attr {
        attrs.push(t.to_string());
    }

    let attr_str = attrs.join(" ");
    if formula_xml.is_empty() && body_xml.is_empty() {
        format!("<c {attr_str}/>")
    } else {
        format!("<c {attr_str}>{formula_xml}{body_xml}</c>")
    }
}

/// `<row>` の範囲（開始バイト..終了バイト）と `<c>` の位置を特定しながらシート XML を更新する。
fn update_sheet_xml(sheet_xml: &str, updates: &BTreeMap<String, Value>) -> Result<String, String> {
    // (row_num, col_idx, cell_ref, value)
    let mut by_row: BTreeMap<usize, Vec<(usize, String, Value)>> = BTreeMap::new();
    for (cell_ref, val) in updates {
        let (col_name, row_num) = parse_valid_cell_ref(cell_ref)?;
        let col_idx = xlsx_column_index(&col_name);
        by_row
            .entry(row_num)
            .or_default()
            .push((col_idx, cell_ref.to_ascii_uppercase(), val.clone()));
    }
    for cells in by_row.values_mut() {
        cells.sort_by_key(|(col_idx, _, _)| *col_idx);
    }

    let Some(sd_open_start) = sheet_xml.find("<sheetData") else {
        return Err("sheetData 要素が見つかりません。".to_string());
    };
    let Some(sd_open_rel_end) = find_tag_close(&sheet_xml[sd_open_start..]) else {
        return Err("sheetData 要素が不正です。".to_string());
    };
    let sd_open_end = sd_open_start + sd_open_rel_end + 1;

    let (sd_inner, sd_close_start, sd_is_self_closing) =
        if sheet_xml[sd_open_start..sd_open_end].ends_with("/>") {
            ("", sd_open_end, true)
        } else {
            let Some(close_rel) = sheet_xml[sd_open_end..].find("</sheetData>") else {
                return Err("sheetData 終了タグが見つかりません。".to_string());
            };
            let close_start = sd_open_end + close_rel;
            (&sheet_xml[sd_open_end..close_start], close_start, false)
        };

    // 既存の <row ...>...</row> を走査
    let mut out_rows = String::with_capacity(sd_inner.len() + 256);
    let mut pos = 0usize;
    let mut pending_rows = by_row.into_iter().peekable();

    while pos < sd_inner.len() {
        let Some(row_rel) = sd_inner[pos..].find("<row") else {
            out_rows.push_str(&sd_inner[pos..]);
            break;
        };
        out_rows.push_str(&sd_inner[pos..pos + row_rel]);
        let row_start = pos + row_rel;
        let Some(gt_rel) = find_tag_close(&sd_inner[row_start..]) else {
            out_rows.push_str(&sd_inner[row_start..]);
            break;
        };
        let row_tag_end = row_start + gt_rel + 1;
        let row_tag = &sd_inner[row_start..row_tag_end];
        let row_self_closing = row_tag.ends_with("/>");

        let (row_full_end, row_inner) = if row_self_closing {
            (row_tag_end, "")
        } else {
            let Some(end_rel) = sd_inner[row_tag_end..].find("</row>") else {
                out_rows.push_str(&sd_inner[row_start..]);
                break;
            };
            (
                row_tag_end + end_rel + "</row>".len(),
                &sd_inner[row_tag_end..row_tag_end + end_rel],
            )
        };

        let existing_row_num = get_xml_attr(
            row_tag
                .trim_start_matches("<row")
                .trim_end_matches("/>")
                .trim_end_matches('>'),
            "r",
        )
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);

        // existing_row_num より小さい新規行を先に挿入
        while let Some((target_row, _)) = pending_rows.peek() {
            if *target_row < existing_row_num {
                let (r_num, cells) = pending_rows.next().unwrap();
                out_rows.push_str(&render_new_row(r_num, &cells));
            } else {
                break;
            }
        }

        if pending_rows.peek().map(|(r, _)| *r) == Some(existing_row_num) {
            let (_, cells) = pending_rows.next().unwrap();
            let updated_inner = update_row_cells(row_inner, &cells);
            let open_tag = if row_self_closing {
                format!("{}>", row_tag.trim_end_matches("/>"))
            } else {
                row_tag.to_string()
            };
            out_rows.push_str(&open_tag);
            out_rows.push_str(&updated_inner);
            out_rows.push_str("</row>");
        } else {
            out_rows.push_str(&sd_inner[row_start..row_full_end]);
        }

        pos = row_full_end;
    }

    // 残りの新規行を末尾に挿入
    for (r_num, cells) in pending_rows {
        out_rows.push_str(&render_new_row(r_num, &cells));
    }

    if sd_is_self_closing {
        let open_tag = format!("{}>", sheet_xml[sd_open_start..sd_open_end].trim_end_matches("/>"));
        Ok(format!(
            "{}{}{}</sheetData>{}",
            &sheet_xml[..sd_open_start],
            open_tag,
            out_rows,
            &sheet_xml[sd_open_end..]
        ))
    } else {
        Ok(format!(
            "{}{}{}",
            &sheet_xml[..sd_open_end],
            out_rows,
            &sheet_xml[sd_close_start..]
        ))
    }
}

fn render_new_row(row_num: usize, cells: &[(usize, String, Value)]) -> String {
    let mut out = format!("<row r=\"{row_num}\">");
    for (_, cell_ref, val) in cells {
        out.push_str(&build_cell_xml(cell_ref, None, "", val));
    }
    out.push_str("</row>");
    out
}

fn update_row_cells(row_inner: &str, updates: &[(usize, String, Value)]) -> String {
    let mut out = String::with_capacity(row_inner.len() + 128);
    let mut pos = 0usize;
    let mut pending = updates.iter().peekable();

    while pos < row_inner.len() {
        let Some(c_rel) = row_inner[pos..].find("<c") else {
            out.push_str(&row_inner[pos..]);
            break;
        };
        // `<c` の直後が空白または `>` または `/` でなければ別タグ
        let after_c = &row_inner[pos + c_rel + 2..];
        let is_c_tag = after_c
            .chars()
            .next()
            .map_or(false, |ch| ch.is_whitespace() || ch == '>' || ch == '/');
        if !is_c_tag {
            out.push_str(&row_inner[pos..pos + c_rel + 2]);
            pos += c_rel + 2;
            continue;
        }

        out.push_str(&row_inner[pos..pos + c_rel]);
        let c_start = pos + c_rel;
        let Some(gt_rel) = find_tag_close(&row_inner[c_start..]) else {
            out.push_str(&row_inner[c_start..]);
            break;
        };
        let c_tag_end = c_start + gt_rel + 1;
        let c_tag = &row_inner[c_start..c_tag_end];
        let c_self_closing = c_tag.ends_with("/>");

        let (c_full_end, c_inner) = if c_self_closing {
            (c_tag_end, "")
        } else {
            let Some(end_rel) = row_inner[c_tag_end..].find("</c>") else {
                out.push_str(&row_inner[c_start..]);
                break;
            };
            (
                c_tag_end + end_rel + "</c>".len(),
                &row_inner[c_tag_end..c_tag_end + end_rel],
            )
        };

        let attrs_part = c_tag
            .trim_start_matches("<c")
            .trim_end_matches("/>")
            .trim_end_matches('>')
            .trim();
        let existing_ref = get_xml_attr(attrs_part, "r").unwrap_or_default();
        let existing_col = if existing_ref.is_empty() {
            usize::MAX
        } else {
            xlsx_column_index(&existing_ref)
        };

        while let Some((target_col, target_ref, target_val)) = pending.peek() {
            if *target_col < existing_col {
                out.push_str(&build_cell_xml(target_ref, None, "", target_val));
                pending.next();
            } else {
                break;
            }
        }

        if pending.peek().map(|(_, r, _)| r.as_str()) == Some(existing_ref.to_ascii_uppercase().as_str()) {
            let (_, target_ref, target_val) = pending.next().unwrap();
            let formula_xml = extract_formula_xml(c_inner);
            out.push_str(&build_cell_xml(
                target_ref,
                Some(attrs_part),
                &formula_xml,
                target_val,
            ));
        } else {
            out.push_str(&row_inner[c_start..c_full_end]);
        }

        pos = c_full_end;
    }

    for (_, target_ref, target_val) in pending {
        out.push_str(&build_cell_xml(target_ref, None, "", target_val));
    }

    out
}

fn extract_formula_xml(cell_inner: &str) -> String {
    let Some(f_start) = cell_inner.find("<f") else {
        return String::new();
    };
    let Some(gt_rel) = find_tag_close(&cell_inner[f_start..]) else {
        return String::new();
    };
    let f_tag_end = f_start + gt_rel + 1;
    if cell_inner[f_start..f_tag_end].ends_with("/>") {
        return cell_inner[f_start..f_tag_end].to_string();
    }
    if let Some(end_rel) = cell_inner[f_tag_end..].find("</f>") {
        return cell_inner[f_start..f_tag_end + end_rel + "</f>".len()].to_string();
    }
    String::new()
}

/// テンプレート .xlsx のセル値を差し替え（Python `_rewrite_xlsx` 等価）。
/// `updates_json` は `{ "シート名": { "A1": 値, ... }, ... }` 形式の JSON。
pub fn rewrite_xlsx_cells(template_bytes: &[u8], updates_json: &str) -> Result<Vec<u8>, String> {
    let updates: BTreeMap<String, BTreeMap<String, Value>> =
        serde_json::from_str(updates_json).map_err(|e| format!("JSON パースエラー: {e}"))?;

    let mut archive = ZipArchive::new(Cursor::new(template_bytes))
        .map_err(|_| "Excel ファイルを読み込めません。".to_string())?;

    // Zip ボム対策：エントリ数と（自己申告の）展開合計サイズを先に検査する。
    if archive.len() > MAX_XLSX_ENTRIES {
        return Err("Excel ファイルのエントリ数が許容上限を超えています。".to_string());
    }
    let mut declared_total = 0u64;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| format!("ZIP エントリ読み込みエラー: {e}"))?;
        declared_total = declared_total.saturating_add(entry.size());
        if declared_total > MAX_XLSX_TOTAL_BYTES {
            return Err("Excel ファイルの展開合計サイズが許容上限を超えています。".to_string());
        }
    }

    let sheet_paths = sheet_paths_by_name(&mut archive)?;
    let missing_sheets: Vec<&str> = updates
        .keys()
        .filter(|name| !sheet_paths.contains_key(name.as_str()))
        .map(|s| s.as_str())
        .collect();
    if !missing_sheets.is_empty() {
        return Err(format!(
            "認可施設帳票の必須シートが見つかりません: {}",
            missing_sheets.join(", ")
        ));
    }

    let mut rewritten_parts: HashMap<String, Vec<u8>> = HashMap::new();
    for (sheet_name, cell_updates) in &updates {
        let part_path = &sheet_paths[sheet_name];
        let raw = read_zip_member_bounded(&mut archive, part_path, MAX_XLSX_ENTRY_BYTES)?;
        let xml = String::from_utf8(raw).map_err(|_| "シート XML の文字コードが不正です。".to_string())?;
        let updated_xml = update_sheet_xml(&xml, cell_updates)?;
        rewritten_parts.insert(part_path.clone(), updated_xml.into_bytes());
    }

    // 実際に読み出したバイト数の累積も上限で打ち切る（ヘッダ偽装対策）。
    let mut actual_total: u64 = rewritten_parts.values().map(|v| v.len() as u64).sum();
    let mut new_zip = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut new_zip);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        for i in 0..archive.len() {
            let mut file = archive
                .by_index(i)
                .map_err(|e| format!("ZIP エントリ読み込みエラー: {e}"))?;
            let name = file.name().to_string();
            writer
                .start_file(&name, options)
                .map_err(|e| format!("ZIP 書き込みエラー: {e}"))?;
            if let Some(updated_bytes) = rewritten_parts.get(&name) {
                writer
                    .write_all(updated_bytes)
                    .map_err(|e| format!("ZIP 書き込みエラー: {e}"))?;
            } else {
                let mut buf = Vec::new();
                file.by_ref()
                    .take((MAX_XLSX_ENTRY_BYTES + 1) as u64)
                    .read_to_end(&mut buf)
                    .map_err(|e| format!("エントリ読み込みエラー: {e}"))?;
                if buf.len() > MAX_XLSX_ENTRY_BYTES {
                    return Err("Excel ファイルの展開サイズが許容上限を超えています。".to_string());
                }
                actual_total = actual_total.saturating_add(buf.len() as u64);
                if actual_total > MAX_XLSX_TOTAL_BYTES {
                    return Err("Excel ファイルの展開合計サイズが許容上限を超えています。".to_string());
                }
                writer
                    .write_all(&buf)
                    .map_err(|e| format!("ZIP 書き込みエラー: {e}"))?;
            }
        }
        writer.finish().map_err(|e| format!("ZIP 完了エラー: {e}"))?;
    }

    Ok(new_zip.into_inner())
}

// ============================================================================
// PyO3 ラッパー関数（lib.rs から呼ばれる）
// ============================================================================

#[pyfunction]
pub fn tabular_read_csv_matrix_json(content_b64: &str) -> PyResult<String> {
    let content = BASE64_STANDARD
        .decode(content_b64)
        .map_err(|e| PyValueError::new_err(format!("base64 デコードエラー: {e}")))?;
    let rows = read_csv_matrix(&content).map_err(PyValueError::new_err)?;
    serde_json::to_string(&rows).map_err(|e| PyValueError::new_err(e.to_string()))
}

#[pyfunction]
pub fn tabular_build_csv_bytes(rows_json: &str) -> PyResult<String> {
    let rows: Vec<Vec<String>> = serde_json::from_str(rows_json)
        .map_err(|e| PyValueError::new_err(format!("invalid rows JSON: {e}")))?;
    Ok(BASE64_STANDARD.encode(build_csv_bytes(&rows)))
}

#[pyfunction]
pub fn tabular_read_xlsx_matrix_json(content_b64: &str) -> PyResult<String> {
    let content = BASE64_STANDARD
        .decode(content_b64)
        .map_err(|e| PyValueError::new_err(format!("base64 デコードエラー: {e}")))?;
    let rows = read_xlsx_matrix(&content).map_err(PyValueError::new_err)?;
    serde_json::to_string(&rows).map_err(|e| PyValueError::new_err(e.to_string()))
}

#[pyfunction]
pub fn tabular_build_xlsx_bytes(rows_json: &str, sheet_name: &str) -> PyResult<String> {
    let rows: Vec<Vec<String>> = serde_json::from_str(rows_json)
        .map_err(|e| PyValueError::new_err(format!("invalid rows JSON: {e}")))?;
    let bytes = build_xlsx_bytes(&rows, sheet_name).map_err(PyValueError::new_err)?;
    Ok(BASE64_STANDARD.encode(bytes))
}

#[pyfunction]
pub fn tabular_rewrite_xlsx_cells(template_bytes: &[u8], updates_json: &str) -> PyResult<Vec<u8>> {
    rewrite_xlsx_cells(template_bytes, updates_json).map_err(PyValueError::new_err)
}

// ============================================================================
// 単体テスト
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_csv_matrix_basic() {
        let rows = read_csv_matrix(b"a,b\nc,d").unwrap();
        assert_eq!(rows, vec![vec!["a", "b"], vec!["c", "d"]]);
    }

    #[test]
    fn read_csv_matrix_bom() {
        let rows = read_csv_matrix(b"\xef\xbb\xbfa,b\nc,d").unwrap();
        assert_eq!(rows, vec![vec!["a", "b"], vec!["c", "d"]]);
    }

    #[test]
    fn read_csv_matrix_quoted() {
        let rows = read_csv_matrix(b"a,\"b,c\"\nd,e").unwrap();
        assert_eq!(rows, vec![vec!["a", "b,c"], vec!["d", "e"]]);
    }

    #[test]
    fn build_csv_bytes_basic() {
        let rows = vec![
            vec!["=cmd".to_string(), "-100".to_string()],
            vec!["c".to_string(), "d".to_string()],
        ];
        let bytes = build_csv_bytes(&rows);
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.starts_with('\u{feff}'));
        assert!(text.contains("'=cmd,-100\r\n"));
    }

    #[test]
    fn xlsx_column_name_test() {
        assert_eq!(xlsx_column_name(0), "A");
        assert_eq!(xlsx_column_name(25), "Z");
        assert_eq!(xlsx_column_name(26), "AA");
        assert_eq!(xlsx_column_name(701), "ZZ");
        assert_eq!(xlsx_column_name(702), "AAA");
    }

    #[test]
    fn xlsx_column_index_test() {
        assert_eq!(xlsx_column_index("A1"), 0);
        assert_eq!(xlsx_column_index("Z9"), 25);
        assert_eq!(xlsx_column_index("AA10"), 26);
    }

    #[test]
    fn split_cell_ref_test() {
        let (col, row) = split_cell_ref("BC12");
        assert_eq!(col, xlsx_column_index("BC"));
        assert_eq!(row, 12);
    }

    #[test]
    fn read_xlsx_matrix_roundtrip() {
        let rows = vec![
            vec!["名前".to_string(), "備考".to_string()],
            vec!["田中".to_string(), "<特殊> & \"引用\"".to_string()],
        ];
        let bytes = build_xlsx_bytes(&rows, "テスト").unwrap();
        let parsed = read_xlsx_matrix(&bytes).unwrap();
        assert_eq!(parsed, rows);
    }

    #[test]
    fn read_xlsx_matrix_rejects_non_zip() {
        let err = read_xlsx_matrix(b"not a zip").unwrap_err();
        assert!(err.contains("読み込めません"));
    }

    #[test]
    fn build_xlsx_bytes_basic() {
        let rows = vec![vec!["a".to_string(), "b".to_string()]];
        let bytes = build_xlsx_bytes(&rows, "あ".repeat(40).as_str()).unwrap();
        assert!(!bytes.is_empty());
        let mut archive = ZipArchive::new(Cursor::new(&bytes)).unwrap();
        let mut wb = String::new();
        archive.by_name("xl/workbook.xml").unwrap().read_to_string(&mut wb).unwrap();
        assert!(wb.contains(&format!("name=\"{}\"", "あ".repeat(31))));
    }

    #[test]
    fn rewrite_xlsx_cells_basic() {
        let rows = vec![
            vec!["名前".to_string(), "値".to_string()],
            vec!["田中".to_string(), "100".to_string()],
        ];
        let template = build_xlsx_bytes(&rows, "Sheet1").unwrap();

        let updates = r#"{"Sheet1": {"A2": "佐藤", "B2": 200, "C3": "新規"}}"#;
        let result = rewrite_xlsx_cells(&template, updates).unwrap();
        let parsed = read_xlsx_matrix(&result).unwrap();
        assert_eq!(parsed[1], vec!["佐藤", "200"]);
        assert_eq!(parsed[2], vec!["", "", "新規"]);
    }

    #[test]
    fn rewrite_xlsx_cells_missing_sheet() {
        let rows = vec![vec!["a".to_string()]];
        let template = build_xlsx_bytes(&rows, "Sheet1").unwrap();
        let err = rewrite_xlsx_cells(&template, r#"{"存在しない": {"A1": "x"}}"#).unwrap_err();
        assert!(err.contains("必須シートが見つかりません"));
    }

    #[test]
    fn rewrite_xlsx_cells_invalid_json() {
        let rows = vec![vec!["a".to_string()]];
        let template = build_xlsx_bytes(&rows, "Sheet1").unwrap();
        let err = rewrite_xlsx_cells(&template, "not json").unwrap_err();
        assert!(err.contains("JSON パースエラー"));
    }

    /// 指定した sheetData 本文だけを持つ最小の .xlsx を作る（ガードのテスト用）。
    fn xlsx_with_sheet_data(sheet_data: &str) -> Vec<u8> {
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
             <worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">\
             <sheetData>{sheet_data}</sheetData></worksheet>"
        );
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            writer.start_file("xl/worksheets/sheet1.xml", options).unwrap();
            writer.write_all(xml.as_bytes()).unwrap();
            writer.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn xlsx_column_index_does_not_overflow_on_long_names() {
        // 15 文字以上でも panic / ラップアラウンドせず、上限を超える値になる
        let idx = xlsx_column_index(&format!("{}1", "Z".repeat(40)));
        assert!(idx >= MAX_XLSX_COLS);
    }

    #[test]
    fn read_xlsx_matrix_rejects_sparse_huge_column() {
        // 数十バイトのセル 1 個で数 GB の確保が走っていたケース
        let bytes = xlsx_with_sheet_data(r#"<row r="1"><c r="ZZZZZZ1"/></row>"#);
        let err = read_xlsx_matrix(&bytes).unwrap_err();
        assert!(err.contains("列数が許容上限"));
    }

    #[test]
    fn read_xlsx_matrix_rejects_overflowing_column_name() {
        let bytes = xlsx_with_sheet_data(&format!(
            r#"<row r="1"><c r="{}1" t="inlineStr"><is><t>x</t></is></c></row>"#,
            "A".repeat(40)
        ));
        let err = read_xlsx_matrix(&bytes).unwrap_err();
        assert!(err.contains("列数が許容上限"));
    }

    #[test]
    fn read_xlsx_matrix_accepts_last_excel_column() {
        // XFD（16384 列目）は正規の最大列なので許可される
        let bytes = xlsx_with_sheet_data(
            r#"<row r="1"><c r="XFD1" t="inlineStr"><is><t>end</t></is></c></row>"#,
        );
        let rows = read_xlsx_matrix(&bytes).unwrap();
        assert_eq!(rows[0].len(), MAX_XLSX_COLS);
        assert_eq!(rows[0][MAX_XLSX_COLS - 1], "end");
    }

    #[test]
    fn read_xlsx_matrix_rejects_too_many_total_cells() {
        // 各行の XFD セルだけでも 1 行 16384 セル確保になる。行を並べて総数上限を超えさせる。
        let mut sheet = String::new();
        for r in 1..=200 {
            sheet.push_str(&format!(r#"<row r="{r}"><c r="XFD{r}"/></row>"#));
        }
        let bytes = xlsx_with_sheet_data(&sheet);
        let err = read_xlsx_matrix(&bytes).unwrap_err();
        assert!(err.contains("セル数が許容上限"));
    }

    #[test]
    fn rewrite_xlsx_cells_rejects_oversized_passthrough_entry() {
        // 宣言サイズは小さくても、実際に展開すると上限を超えるエントリは拒否される
        let rows = vec![vec!["a".to_string()]];
        let template = build_xlsx_bytes(&rows, "Sheet1").unwrap();
        let mut archive = ZipArchive::new(Cursor::new(&template)).unwrap();
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            for i in 0..archive.len() {
                let mut f = archive.by_index(i).unwrap();
                let name = f.name().to_string();
                let mut buf = Vec::new();
                f.read_to_end(&mut buf).unwrap();
                writer.start_file(&name, options).unwrap();
                writer.write_all(&buf).unwrap();
            }
            writer.start_file("xl/media/huge.bin", options).unwrap();
            // 高圧縮（全ゼロ）で上限（10MB）を超える
            let chunk = vec![0u8; 1024 * 1024];
            for _ in 0..(MAX_XLSX_ENTRY_BYTES / (1024 * 1024) + 2) {
                writer.write_all(&chunk).unwrap();
            }
            writer.finish().unwrap();
        }
        let bomb = cursor.into_inner();
        let err = rewrite_xlsx_cells(&bomb, r#"{"Sheet1": {"A1": "x"}}"#).unwrap_err();
        assert!(err.contains("許容上限"));
    }
}
