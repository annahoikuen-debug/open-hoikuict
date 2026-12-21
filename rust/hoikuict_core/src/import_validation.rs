//! データ移行インポートのバリデーション Rust 集約（Phase R5: R5-08〜R5-10）。
//!
//! 対応元: `open-hoikuict/data_transfer_service.py`
//! - `_normalize_header` / `_normalize_cell`（R5-08）
//! - `_parse_int` / `_parse_date` / `_parse_bool` / `_parse_child_status` / `_parse_parent_status`（R5-08）
//! - `_parse_registration_name_fields` / `_row_key` / `_check_duplicate_key`（R5-09）
//! - `parse_import_file` 相当の行列検証 `validate_dataset_import_rows`（R5-10）

use serde::Deserialize;
use serde::Serialize;

use pyo3::PyResult;
use pyo3::prelude::pyfunction;

// ============================================================================
// データセット定義（Python DATASETS の純粋部分）
// ============================================================================

/// データセットの必須/任意ヘッダ（Python DATASETS と同じ並び）。
pub struct DatasetSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub headers: &'static [&'static str],
    pub optional_headers: &'static [&'static str],
}

pub const DATASET_SPECS: &[DatasetSpec] = &[
    DatasetSpec {
        id: "staff_users",
        label: "職員",
        // Python: staff_csv.STAFF_HEADERS = ("ID", "表示名", "メールアドレス", "表示順")
        headers: &["ID", "表示名", "メールアドレス", "表示順"],
        optional_headers: &[],
    },
    DatasetSpec {
        id: "classrooms",
        label: "クラス",
        headers: &["ID", "クラス名", "表示順"],
        optional_headers: &[],
    },
    DatasetSpec {
        id: "families",
        label: "家庭",
        headers: &["ID", "家庭名", "住所", "電話番号"],
        optional_headers: &["保護者氏名", "保護者メールアドレス", "続柄", "主連絡先"],
    },
    DatasetSpec {
        id: "children",
        label: "園児",
        headers: &[
            "ID", "姓", "名", "姓カナ", "名カナ", "生年月日", "入園日", "退園日", "在園状態",
            "クラス名", "家庭ID", "家庭名", "住所", "電話番号",
        ],
        optional_headers: &["照合用氏名", "照合用氏名種別", "性別"],
    },
    DatasetSpec {
        id: "parent_accounts",
        label: "保護者アカウント",
        headers: &[
            "ID", "表示名", "メールアドレス", "電話番号", "住所", "勤務先", "勤務先住所",
            "勤務先電話番号", "家庭ID", "家庭名", "状態",
        ],
        optional_headers: &["照合用氏名", "照合用氏名種別"],
    },
    DatasetSpec {
        id: "parent_child_links",
        label: "保護者・園児紐づけ",
        headers: &[
            "ID", "保護者ID", "保護者メールアドレス", "園児ID", "園児姓カナ", "園児名カナ",
            "園児生年月日", "続柄", "主連絡先",
        ],
        optional_headers: &[],
    },
];

pub fn find_dataset_spec(dataset: &str) -> Option<&'static DatasetSpec> {
    DATASET_SPECS.iter().find(|spec| spec.id == dataset)
}

// ============================================================================
// R5-08: 正規化・型パーサ
// ============================================================================

/// ヘッダ正規化（Python `_normalize_header` 等価）。
/// BOM 除去 + 前後空白除去。
pub fn normalize_header(value: Option<&str>) -> String {
    let raw = value.unwrap_or("");
    // BOM (\u{feff}) を取り除く
    let cleaned: String = raw.chars().filter(|&c| c != '\u{feff}').collect();
    cleaned.trim().to_string()
}

/// セル正規化（Python `_normalize_cell` 等価）。
/// None → ""、前後空白除去、`\d+\.0` → 整数表記へ。
pub fn normalize_cell(value: Option<&str>) -> String {
    let raw = match value {
        None => return String::new(),
        Some(v) => v,
    };
    let text = raw.trim();
    if is_decimal_zero_suffix(text) {
        // "\d+\.0" → 整数部分
        return text[..text.len() - 2].to_string();
    }
    text.to_string()
}

fn is_decimal_zero_suffix(text: &str) -> bool {
    // ^\d+\.0$ と同値な判定
    let bytes = text.as_bytes();
    if bytes.len() < 3 {
        return false;
    }
    if !bytes.ends_with(b".0") {
        return false;
    }
    bytes[..bytes.len() - 2]
        .iter()
        .all(|b| b.is_ascii_digit())
        && bytes[0].is_ascii_digit()
}

/// 数値パース結果（Python `_parse_int` 等価）。
/// error が Some なら検証エラー（column / message を格納）。
pub fn parse_import_int(
    value: &str,
    required: bool,
    default: Option<i64>,
) -> Result<Option<i64>, ImportError> {
    if value.is_empty() {
        if required {
            return Err(ImportError {
                column: String::new(),
                value: value.to_string(),
                message: "数値を入力してください。".to_string(),
            });
        }
        return Ok(default);
    }
    match value.parse::<i64>() {
        Ok(parsed) => Ok(Some(parsed)),
        Err(_) => Err(ImportError {
            column: String::new(),
            value: value.to_string(),
            message: "数値で入力してください。".to_string(),
        }),
    }
}

/// 日付パース（Python `_parse_date` 等価）。
/// YYYY-MM-DD / YYYY/MM/DD / Excel シリアル値（1..=100000、epoch 1899-12-30）対応。
pub fn parse_import_date(value: &str, required: bool) -> Result<Option<String>, ImportError> {
    if value.is_empty() {
        if required {
            return Err(ImportError {
                column: String::new(),
                value: value.to_string(),
                message: "日付を入力してください。".to_string(),
            });
        }
        return Ok(None);
    }
    let normalized = value.trim();
    if let Some(date) = parse_ymd_any_separators(normalized) {
        return Ok(Some(date));
    }
    match normalized.parse::<f64>() {
        Ok(numeric_value) => {
            if (1.0..=100000.0).contains(&numeric_value) {
                return Ok(Some(excel_serial_to_date_string(numeric_value as i64)));
            }
            Err(bad_date_error(value))
        }
        Err(_) => Err(bad_date_error(value)),
    }
}

fn bad_date_error(value: &str) -> ImportError {
    ImportError {
        column: String::new(),
        value: value.to_string(),
        message: "日付は YYYY-MM-DD 形式で入力してください。".to_string(),
    }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn is_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// strptime("%Y-%m-%d") / strptime("%Y/%m/%d") 相当の厳密パース。
/// - 年は 4 桁固定（"24-04-01" は不可）、月日は 1〜2 桁（"2024-4-1" は可）
/// - 区切りは両側同一（"2024-04/01" は不可）
/// - Python strptime 同様、余分な文字があれば失敗（"2024-04-011" は不可）
fn parse_ymd_any_separators(normalized: &str) -> Option<String> {
    for sep in ['-', '/'] {
        if let Some(parsed) = parse_ymd_with_separator(normalized, sep) {
            return Some(parsed);
        }
    }
    None
}

fn parse_ymd_with_separator(normalized: &str, sep: char) -> Option<String> {
    let parts: Vec<&str> = normalized.split(sep).collect();
    if parts.len() != 3 {
        return None;
    }
    let (y_str, m_str, d_str) = (parts[0], parts[1], parts[2]);
    let is_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if y_str.len() != 4 || !is_digits(y_str) {
        return None;
    }
    if m_str.len() > 2 || !is_digits(m_str) {
        return None;
    }
    if d_str.len() > 2 || !is_digits(d_str) {
        return None;
    }
    let year: i32 = y_str.parse().ok()?;
    let month: u32 = m_str.parse().ok()?;
    let day: u32 = d_str.parse().ok()?;
    if year < 1 || !(1..=12).contains(&month) {
        return None;
    }
    if day < 1 || day > days_in_month(year, month) {
        return None;
    }
    Some(format!("{year:04}-{month:02}-{day:02}"))
}

/// Excel シリアル値（float 日数）→ "YYYY-MM-DD"。
/// Python `datetime(1899, 12, 30) + timedelta(days=n)` と同一の真のグレゴリオ計算
/// （Excel 表示の 1900 うるう年バグは共有しない。1900-03-01 以降は Excel 表示と 1 日ずれる）。
pub fn excel_serial_to_date_string(serial: i64) -> String {
    let days = days_from_civil(1899, 12, 30) + serial;
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// 時間素数アルゴリズム（Howard Hinnant の days_from_civil / civil_from_days）。
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400; // [0, 399]
    let mp = (m + 9) % 12; // [0, 11]
    let doy = (153 * mp + 2) / 5 + d - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// 在園状態パース（Python `_parse_child_status` 等価）。
/// 戻り値: Ok(Some(label)) / Ok(None)（任意で空）/ Err(エラー)
pub fn parse_child_status(value: &str, required: bool) -> Result<Option<String>, ImportError> {
    const ERROR_MESSAGE: &str = "在園、卒園、退園のいずれかで入力してください。";
    if value.is_empty() {
        if required {
            return Err(ImportError {
                column: "在園状態".to_string(),
                value: value.to_string(),
                message: "在園状態を入力してください。".to_string(),
            });
        }
        return Ok(None);
    }
    match value.trim() {
        "enrolled" | "在園" => Ok(Some("enrolled".to_string())),
        "graduated" | "卒園" => Ok(Some("graduated".to_string())),
        "withdrawn" | "退園" => Ok(Some("withdrawn".to_string())),
        _ => Err(ImportError {
            column: "在園状態".to_string(),
            value: value.to_string(),
            message: ERROR_MESSAGE.to_string(),
        }),
    }
}

/// 保護者アカウント状態パース（Python `_parse_parent_status` 等価）。
pub fn parse_parent_status(value: &str, required: bool) -> Result<Option<String>, ImportError> {
    const ERROR_MESSAGE: &str = "有効または停止中で入力してください。";
    if value.is_empty() {
        if required {
            return Err(ImportError {
                column: "状態".to_string(),
                value: value.to_string(),
                message: "状態を入力してください。".to_string(),
            });
        }
        return Ok(None);
    }
    match value.trim() {
        "active" | "有効" => Ok(Some("active".to_string())),
        "inactive" | "停止中" | "停止" => Ok(Some("inactive".to_string())),
        _ => Err(ImportError {
            column: "状態".to_string(),
            value: value.to_string(),
            message: ERROR_MESSAGE.to_string(),
        }),
    }
}

/// 真偽値パース（Python `_parse_bool` 等価）。
pub fn parse_import_bool(value: &str, required: bool) -> Result<Option<bool>, ImportError> {
    const ERROR_MESSAGE: &str = "true または false で入力してください。";
    if value.is_empty() {
        if required {
            return Err(ImportError {
                column: String::new(),
                value: value.to_string(),
                message: ERROR_MESSAGE.to_string(),
            });
        }
        return Ok(None);
    }
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "y" | "はい" | "有" | "あり" => Ok(Some(true)),
        "false" | "0" | "no" | "n" | "いいえ" | "無" | "なし" => Ok(Some(false)),
        _ => Err(ImportError {
            column: String::new(),
            value: value.to_string(),
            message: ERROR_MESSAGE.to_string(),
        }),
    }
}

// ============================================================================
// R5-09: 氏名分割・自然キー・重複検査
// ============================================================================

/// 照合用氏名フィールド検証（Python `_parse_registration_name_fields` 等価）。
/// 戻り値: (name, Option<name_type>) とエラー一覧。
/// Python は (name, name_type) を常に返し、name_type は失敗時に None。
/// name は空文字のまま返るため、Rust では (String, Option<String>) で表現する。
pub fn parse_registration_name_fields(
    verification_name: &str,
    verification_name_type: &str,
) -> ((String, Option<String>), Vec<ImportError>) {
    let name = verification_name.trim().to_string();
    let name_type = verification_name_type.trim().to_ascii_lowercase();
    let mut errors: Vec<ImportError> = Vec::new();
    let has_name = !name.is_empty();
    let has_type = !name_type.is_empty();
    if has_name != has_type {
        errors.push(ImportError {
            column: "照合用氏名".to_string(),
            value: if name.is_empty() {
                name_type.clone()
            } else {
                name.clone()
            },
            message: "照合用氏名と照合用氏名種別は両方入力してください。".to_string(),
        });
        return ((name, None), errors);
    }
    if !has_name {
        return ((name, None), errors);
    }
    if name_type != "kana" && name_type != "latin" {
        errors.push(ImportError {
            column: "照合用氏名種別".to_string(),
            value: name_type.clone(),
            message: "kana または latin で入力してください。".to_string(),
        });
        return ((name, None), errors);
    }
    if name_type == "kana" && !name.chars().any(is_katakana) {
        errors.push(ImportError {
            column: "照合用氏名".to_string(),
            value: name.clone(),
            message: "kana の照合用氏名にはカタカナを入力してください。".to_string(),
        });
    }
    if name_type == "latin" && !name.chars().any(is_latin_letter) {
        errors.push(ImportError {
            column: "照合用氏名".to_string(),
            value: name.clone(),
            message: "latin の照合用氏名には英字を入力してください。".to_string(),
        });
    }
    ((name.clone(), Some(name_type)), errors)
}

/// Python `re.search(r"[ァ-ヶー]")` 相当。
fn is_katakana(c: char) -> bool {
    // ァ (U+30A1) 〜 ヶ (U+30F6) または ー (U+30FC)
    ('\u{30A1}'..='\u{30F6}').contains(&c) || c == '\u{30FC}'
}

/// Python `re.search(r"[A-Za-zÀ-ÖØ-öø-ÿ]")` 相当。
fn is_latin_letter(c: char) -> bool {
    c.is_ascii_alphabetic()
        || ('\u{00C0}'..='\u{00D6}').contains(&c)
        || ('\u{00D8}'..='\u{00F6}').contains(&c)
        || ('\u{00F8}'..='\u{00FF}').contains(&c)
}

/// データセット別自然キー生成（Python `_row_key` 等価）。
pub fn row_key(dataset: &str, item_id: &str, fallback: &str) -> String {
    if !item_id.is_empty() {
        return format!("{dataset}:id:{item_id}");
    }
    format!("{dataset}:key:{fallback}")
}

/// 重複キー検査（Python `_check_duplicate_key` 等価）。
/// キーが `:key:` 終端（自然キー）の場合は重複エラーを出さない。
pub fn check_duplicate_key(seen: &mut Vec<String>, key: &str) -> bool {
    if key.ends_with(":key:") {
        return false;
    }
    if seen.iter().any(|k| k == key) {
        return true; // 重複エラー
    }
    seen.push(key.to_string());
    false
}

// ============================================================================
// R5-10: validate_dataset_import_rows（parse_import_file の純粋部分）
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportError {
    /// 列名（空なら列指定なし）
    #[serde(rename = "column", default)]
    pub column: String,
    #[serde(rename = "value", default)]
    pub value: String,
    #[serde(rename = "message")]
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ValidateRowsOutput {
    /// 取り込み対象行 (row_number, {header: value})
    #[serde(rename = "rows")]
    pub rows: Vec<RowValues>,
    #[serde(rename = "skippedCount")]
    pub skipped_count: usize,
    #[serde(rename = "errors")]
    pub errors: Vec<RowError>,
    #[serde(rename = "warnings")]
    pub warnings: Vec<RowError>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RowValues {
    #[serde(rename = "rowNumber")]
    pub row_number: usize,
    #[serde(rename = "values")]
    pub values: Vec<(String, String)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RowError {
    #[serde(rename = "rowNumber")]
    pub row_number: usize,
    #[serde(rename = "column")]
    pub column: String,
    #[serde(rename = "value")]
    pub value: String,
    #[serde(rename = "message")]
    pub message: String,
}

fn to_row_error(row_number: usize, error: ImportError) -> RowError {
    RowError {
        row_number,
        column: error.column,
        value: error.value,
        message: error.message,
    }
}

// ============================================================================
// R5-13: 初期台帳（initial_ledger_import.py 相当）
// ============================================================================

/// Python `parse_excel_serial_date(serial, epoch1904)` 相当。
/// Excel シリアル値（1..=100000）を日付文字列 "YYYY-MM-DD" へ変換する。
/// - 1900 エポックかつ serial == 60 は Excel 1900 うるう年バグ補正でエラー
/// - Python: base = date(1904,1,1) if epoch1904 else date(1899, 12, 31 if value < 60 else 30)
///           return (base + timedelta(days=int(value))).isoformat()
pub fn ledger_parse_excel_serial_date(serial: f64, epoch1904: bool) -> Result<String, String> {
    if !serial.is_finite() || !(1.0..=100000.0).contains(&serial)
        || (!epoch1904 && serial == 60.0)
    {
        return Err("存在する日付を入力してください。".to_string());
    }
    if epoch1904 {
        let days = days_from_civil(1904, 1, 1) + serial as i64;
        let (y, m, d) = civil_from_days(days);
        return Ok(format!("{y:04}-{m:02}-{d:02}"));
    }
    if serial < 60.0 {
        let days = days_from_civil(1899, 12, 31) + serial as i64;
        let (y, m, d) = civil_from_days(days);
        Ok(format!("{y:04}-{m:02}-{d:02}"))
    } else {
        let days = days_from_civil(1899, 12, 30) + serial as i64;
        let (y, m, d) = civil_from_days(days);
        Ok(format!("{y:04}-{m:02}-{d:02}"))
    }
}

/// Python `parse_date(value, epoch1904)` 相当。
/// 数値（int/float、ただし bool 以外）ならシリアル変換、
/// 文字列なら (\d{4})[/.-](\d{1,2})[/.-](\d{1,2}) 完全一致。
/// bool は str(value) 扱い（"True"/"False"）として regex へ進む。
pub fn ledger_parse_date(value: &LedgerDateValue, epoch1904: bool) -> Result<String, String> {
    match value {
        LedgerDateValue::Number(n) => ledger_parse_excel_serial_date(*n, epoch1904),
        LedgerDateValue::Text(raw) => parse_ymd_western_python(raw.trim()),
        LedgerDateValue::Bool(b) => parse_ymd_western_python(if *b { "True" } else { "False" }),
    }
}

/// 数値・文字列・bool を受けられる表現。
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum LedgerDateValue {
    Number(f64),
    Text(String),
    Bool(bool),
}

/// Python `re.fullmatch(r"(\d{4})[/.-](\d{1,2})[/.-](\d{1,2})", value)` + `date(y, m, d)` 相当。
/// 区切りは両側で異なっていてもよい（文字クラス）。月日は 1〜2 桁。
/// エラーメッセージは Python date() の例外文字列を再現する:
/// - regex 不一致 → "日付は西暦で入力してください。"
/// - 月範囲外 → "month must be in 1..12"
/// - 日範囲外 → "day is out of range for month"
/// - 年 0 → "year 0 is out of range"
fn parse_ymd_western_python(raw: &str) -> Result<String, String> {
    let bytes = raw.as_bytes();
    // 手書きパーサ: (\d{4})[/.-](\d{1,2})[/.-](\d{1,2}) 完全一致
    let is_digit = |b: u8| b.is_ascii_digit();
    if bytes.len() < 6 || !is_digit(bytes[0]) || !is_digit(bytes[1]) || !is_digit(bytes[2]) || !is_digit(bytes[3]) {
        return Err("日付は西暦で入力してください。".to_string());
    }
    let year: i32 = raw[0..4].parse().map_err(|_| "日付は西暦で入力してください。".to_string())?;
    let sep1 = bytes[4];
    if !matches!(sep1, b'/' | b'.' | b'-') {
        return Err("日付は西暦で入力してください。".to_string());
    }
    let mut i = 5;
    let month_start = i;
    while i < bytes.len() && is_digit(bytes[i]) && i - month_start < 2 {
        i += 1;
    }
    let month_len = i - month_start;
    if month_len == 0 {
        return Err("日付は西暦で入力してください。".to_string());
    }
    let month: u32 = raw[month_start..i].parse().map_err(|_| "日付は西暦で入力してください。".to_string())?;
    let sep2 = if i < bytes.len() { bytes[i] } else { 0 };
    if !matches!(sep2, b'/' | b'.' | b'-') {
        return Err("日付は西暦で入力してください。".to_string());
    }
    i += 1;
    let day_start = i;
    while i < bytes.len() && is_digit(bytes[i]) && i - day_start < 2 {
        i += 1;
    }
    let day_len = i - day_start;
    if day_len == 0 || i != bytes.len() {
        return Err("日付は西暦で入力してください。".to_string());
    }
    let day: u32 = raw[day_start..i].parse().map_err(|_| "日付は西暦で入力してください。".to_string())?;

    // Python date(y, m, d) 相当の例外メッセージ再現
    if year < 1 || year > 9999 {
        return Err(format!("year {year} is out of range"));
    }
    if month < 1 || month > 12 {
        return Err("month must be in 1..12".to_string());
    }
    if day < 1 || day > days_in_month(year, month) {
        return Err("day is out of range for month".to_string());
    }
    Ok(format!("{year:04}-{month:02}-{day:02}"))
}

/// Python `clean_rows(source)` 相当。
/// - source は {header: value} の辞書配列（_line 付き、Python 側で読み込み済み）
/// - 戻り値は正規化済み行（_line, 全ヘッダ値）とエラー
pub struct LedgerCleanInput {
    pub headers: Vec<String>,
    pub rows: Vec<std::collections::BTreeMap<String, serde_json::Value>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LedgerCleanedRow {
    #[serde(rename = "_line")]
    pub line: i64,
    /// ヘッダ順に値を並べた配列（数値は f64、文字列は String）
    pub values: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LedgerCleanOutput {
    pub rows: Vec<LedgerCleanedRow>,
    #[serde(rename = "error")]
    pub error: Option<String>,
}

/// 初期台帳行クレンジング（Python `clean_rows` 等価）。
/// ヘッダ一覧は呼び出し側から受ける（static/initial-ledger-fields.json の key 一覧）。
pub fn ledger_clean_rows(
    headers: &[String],
    rows: &[std::collections::BTreeMap<String, serde_json::Value>],
) -> LedgerCleanOutput {
    if rows.len() > 1000 {
        return LedgerCleanOutput {
            rows: Vec::new(),
            error: Some("園児は1000行以内で指定してください。".to_string()),
        };
    }
    let mut out_rows: Vec<LedgerCleanedRow> = Vec::new();
    let mut seen_lines: std::collections::BTreeSet<i64> = std::collections::BTreeSet::new();
    for (index, raw) in rows.iter().enumerate() {
        // 未知キーのチェック（Python: set(raw) - set(HEADERS) - {"_line"}）
        let unknown: Vec<&String> = raw
            .keys()
            .filter(|k| k.as_str() != "_line" && !headers.iter().any(|h| h == *k))
            .collect();
        if !unknown.is_empty() {
            return LedgerCleanOutput {
                rows: Vec::new(),
                error: Some("入力項目が不正です。Excelを読み込み直してください。".to_string()),
            };
        }
        // _line チェック（Python: raw.get("_line", index + 5)、type(line) is not int で除外）
        let line_value = raw.get("_line");
        let line: i64 = match line_value {
            Some(serde_json::Value::Number(n)) => match n.as_i64() {
                Some(v) => v,
                None => {
                    return LedgerCleanOutput {
                        rows: Vec::new(),
                        error: Some("行番号が不正または重複しています。".to_string()),
                    }
                }
            },
            Some(_) => {
                return LedgerCleanOutput {
                    rows: Vec::new(),
                    error: Some("行番号が不正または重複しています。".to_string()),
                }
            }
            None => index as i64 + 5,
        };
        if !(5..=1048576).contains(&line) || seen_lines.contains(&line) {
            return LedgerCleanOutput {
                rows: Vec::new(),
                error: Some("行番号が不正または重複しています。".to_string()),
            };
        }
        seen_lines.insert(line);
        let mut values: Vec<serde_json::Value> = Vec::with_capacity(headers.len());
        for key in headers {
            let value = match raw.get(key) {
                Some(serde_json::Value::String(s)) => {
                    if s.chars().count() > 1000 {
                        return LedgerCleanOutput {
                            rows: Vec::new(),
                            error: Some(format!("{line}行目の{key}は1000文字以内で入力してください。")),
                        };
                    }
                    serde_json::Value::String(s.trim().to_string())
                }
                Some(serde_json::Value::Number(n)) => {
                    // bool は Number に含まれない（serde_json では別型）
                    if !n.is_f64() && !n.is_i64() && !n.is_u64() {
                        return LedgerCleanOutput {
                            rows: Vec::new(),
                            error: Some(format!("{line}行目の値が不正です。")),
                        };
                    }
                    serde_json::Value::Number(n.clone())
                }
                Some(serde_json::Value::Bool(_)) | Some(serde_json::Value::Null) | Some(serde_json::Value::Object(_)) | Some(serde_json::Value::Array(_)) => {
                    return LedgerCleanOutput {
                        rows: Vec::new(),
                        error: Some(format!("{line}行目の値が不正です。")),
                    }
                }
                None => serde_json::Value::String(String::new()),
            };
            values.push(value);
        }
        // 全ヘッダ値が空（空文字のみ）の行は除外（Python: any(row[k] != "" for k in HEADERS)）
        let all_empty = values.iter().all(|v| match v {
            serde_json::Value::String(s) => s.is_empty(),
            _ => false,
        });
        if !all_empty {
            out_rows.push(LedgerCleanedRow { line, values });
        }
    }
    LedgerCleanOutput {
        rows: out_rows,
        error: None,
    }
}

/// 行列バリデーション（Python `parse_import_file` の純粋部分と等価）。
/// - ヘッダ重複・必須列チェック
/// - セル正規化して全行を (row_number, {header: value}) へ
/// - 全値が空の行は skipped
/// - 未対応列は warnings
pub fn validate_dataset_import_rows(
    dataset: &str,
    matrix: &[Vec<String>],
) -> Result<ValidateRowsOutput, String> {
    let spec = find_dataset_spec(dataset)
        .ok_or_else(|| "未対応のデータ種別です。".to_string())?;

    let mut output = ValidateRowsOutput {
        rows: Vec::new(),
        skipped_count: 0,
        errors: Vec::new(),
        warnings: Vec::new(),
    };
    let Some(header_row) = matrix.first() else {
        output.errors.push(RowError {
            row_number: 1,
            column: "ファイル".to_string(),
            value: String::new(),
            message: "ファイルにデータがありません。".to_string(),
        });
        return Ok(output);
    };
    let headers: Vec<String> = header_row.iter().map(|h| normalize_header(Some(h))).collect();

    // 重複ヘッダ（Python: sorted(set(header for header in headers if header and headers.count(header) > 1))）
    let mut duplicate_headers: Vec<&String> = headers
        .iter()
        .filter(|h| !h.is_empty() && headers.iter().filter(|h2| *h2 == *h).count() > 1)
        .collect();
    duplicate_headers.sort();
    duplicate_headers.dedup();
    for header in duplicate_headers {
        output.errors.push(RowError {
            row_number: 1,
            column: header.clone(),
            value: String::new(),
            message: "列名が重複しています。".to_string(),
        });
    }
    // 必須列チェック
    for expected in spec.headers {
        if !headers.iter().any(|h| h == expected) {
            output.errors.push(RowError {
                row_number: 1,
                column: expected.to_string(),
                value: String::new(),
                message: "必須列がありません。".to_string(),
            });
        }
    }
    if !output.errors.is_empty() {
        return Ok(output);
    }

    let all_headers: Vec<&str> = spec
        .headers
        .iter()
        .chain(spec.optional_headers.iter())
        .copied()
        .collect();

    for (index, raw_row) in matrix.iter().enumerate().skip(1) {
        let row_number = index + 1; // 2 始まり
        // 正規化（存在しない列は ""）
        let normalized: Vec<String> = (0..headers.len())
            .map(|col| {
                normalize_cell(raw_row.get(col).map(|s| s.as_str()))
            })
            .collect();
        // 必須/任意列のみ抽出
        let expected_values: Vec<(String, String)> = all_headers
            .iter()
            .map(|header| {
                let value = headers
                    .iter()
                    .position(|h| h == header)
                    .and_then(|pos| normalized.get(pos))
                    .cloned()
                    .unwrap_or_default();
                (header.to_string(), value)
            })
            .collect();
        if expected_values.iter().all(|(_, v)| v.is_empty()) {
            output.skipped_count += 1;
            continue;
        }
        output.rows.push(RowValues {
            row_number,
            values: expected_values,
        });
    }

    // 未対応列 warnings（1 行目に 1 つずつ）
    for header in &headers {
        if !header.is_empty() && !all_headers.iter().any(|h| h == header) {
            output.warnings.push(RowError {
                row_number: 1,
                column: header.clone(),
                value: String::new(),
                message: "未対応の列は取り込みません。".to_string(),
            });
        }
    }
    Ok(output)
}

// ============================================================================
// PyO3 バインディング（R5-11）
// ============================================================================

#[pyfunction]
#[pyo3(name = "import_normalize_header_json")]
#[pyo3(signature = (value=None))]
pub fn import_normalize_header_json(value: Option<&str>) -> String {
    normalize_header(value)
}

#[pyfunction]
#[pyo3(name = "import_normalize_cell_json")]
#[pyo3(signature = (value=None))]
pub fn import_normalize_cell_json(value: Option<&str>) -> String {
    normalize_cell(value)
}

#[pyfunction]
#[pyo3(name = "import_parse_int_json")]
pub fn import_parse_int_json(payload_json: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct Payload {
        value: String,
        #[serde(default)]
        required: bool,
        #[serde(default)]
        default: Option<i64>,
    }
    let payload: Payload = serde_json::from_str(payload_json)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))?;
    match parse_import_int(&payload.value, payload.required, payload.default) {
        Ok(value) => serde_json::to_string(&serde_json::json!({ "ok": true, "value": value }))
            .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string())),
        Err(err) => serde_json::to_string(&serde_json::json!({ "ok": false, "error": err }))
            .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string())),
    }
}

#[pyfunction]
#[pyo3(name = "import_parse_date_json")]
pub fn import_parse_date_json(payload_json: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct Payload {
        value: String,
        #[serde(default)]
        required: bool,
    }
    let payload: Payload = serde_json::from_str(payload_json)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))?;
    match parse_import_date(&payload.value, payload.required) {
        Ok(value) => serde_json::to_string(&serde_json::json!({ "ok": true, "value": value }))
            .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string())),
        Err(err) => serde_json::to_string(&serde_json::json!({ "ok": false, "error": err }))
            .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string())),
    }
}

#[pyfunction]
#[pyo3(name = "import_parse_bool_json")]
pub fn import_parse_bool_json(payload_json: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct Payload {
        value: String,
        #[serde(default)]
        required: bool,
    }
    let payload: Payload = serde_json::from_str(payload_json)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))?;
    match parse_import_bool(&payload.value, payload.required) {
        Ok(value) => serde_json::to_string(&serde_json::json!({ "ok": true, "value": value }))
            .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string())),
        Err(err) => serde_json::to_string(&serde_json::json!({ "ok": false, "error": err }))
            .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string())),
    }
}

#[pyfunction]
#[pyo3(name = "import_parse_name_fields_json")]
pub fn import_parse_name_fields_json(payload_json: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct Payload {
        #[serde(rename = "verificationName", default)]
        verification_name: String,
        #[serde(rename = "verificationNameType", default)]
        verification_name_type: String,
    }
    let payload: Payload = serde_json::from_str(payload_json)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))?;
    let (parsed, errors) =
        parse_registration_name_fields(&payload.verification_name, &payload.verification_name_type);
    let out = serde_json::json!({
        "name": parsed.0,
        "nameType": parsed.1,
        "errors": errors,
    });
    serde_json::to_string(&out).map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))
}

#[pyfunction]
#[pyo3(name = "ledger_parse_excel_date_json")]
pub fn ledger_parse_excel_date_json(payload_json: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct Payload {
        value: LedgerDateValue,
        #[serde(default)]
        epoch1904: bool,
    }
    let payload: Payload = serde_json::from_str(payload_json)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))?;
    match ledger_parse_date(&payload.value, payload.epoch1904) {
        Ok(value) => serde_json::to_string(&serde_json::json!({ "ok": true, "value": value }))
            .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string())),
        Err(err) => serde_json::to_string(&serde_json::json!({ "ok": false, "error": err }))
            .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string())),
    }
}

#[pyfunction]
#[pyo3(name = "ledger_clean_rows_json")]
pub fn ledger_clean_rows_json(payload_json: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct Payload {
        headers: Vec<String>,
        rows: Vec<std::collections::BTreeMap<String, serde_json::Value>>,
    }
    let payload: Payload = serde_json::from_str(payload_json)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))?;
    let output = ledger_clean_rows(&payload.headers, &payload.rows);
    serde_json::to_string(&output).map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))
}

#[pyfunction]
#[pyo3(name = "import_validate_dataset_rows_json")]
pub fn import_validate_dataset_rows_json(payload_json: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct Payload {
        dataset: String,
        matrix: Vec<Vec<String>>,
    }
    let payload: Payload = serde_json::from_str(payload_json)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))?;
    match validate_dataset_import_rows(&payload.dataset, &payload.matrix) {
        Ok(output) => {
            serde_json::to_string(&output).map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))
        }
        Err(message) => Err(pyo3::exceptions::PyValueError::new_err(message)),
    }
}

// ============================================================================
// 単体テスト
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_header_strips_bom_and_whitespace() {
        assert_eq!(normalize_header(Some("\u{feff} ID ")), "ID");
        assert_eq!(normalize_header(Some("")), "");
        assert_eq!(normalize_header(None), "");
    }

    #[test]
    fn normalize_cell_strips_and_converts_decimal() {
        assert_eq!(normalize_cell(Some(" 42 ")), "42");
        assert_eq!(normalize_cell(Some("42.0")), "42");
        assert_eq!(normalize_cell(Some("42.5")), "42.5");
        assert_eq!(normalize_cell(Some("")), "");
        assert_eq!(normalize_cell(None), "");
        assert_eq!(normalize_cell(Some("1.00")), "1.00"); // \d+\.0 は 1桁小数のみ
    }

    #[test]
    fn parse_import_int_variants() {
        assert_eq!(parse_import_int("42", false, None).unwrap(), Some(42));
        assert_eq!(parse_import_int("", false, Some(7)).unwrap(), Some(7));
        assert_eq!(parse_import_int("", true, None).unwrap_err().message, "数値を入力してください。");
        assert_eq!(parse_import_int("abc", false, None).unwrap_err().message, "数値で入力してください。");
    }

    #[test]
    fn parse_import_date_variants() {
        assert_eq!(
            parse_import_date("2024-04-01", false).unwrap(),
            Some("2024-04-01".to_string())
        );
        assert_eq!(
            parse_import_date("2024/04/01", false).unwrap(),
            Some("2024-04-01".to_string())
        );
        // strptime はゼロ埋めなし 1〜2 桁月日を受理
        assert_eq!(
            parse_import_date("2024-4-1", false).unwrap(),
            Some("2024-04-01".to_string())
        );
        // Excel シリアル 1 → 1899-12-31（datetime(1899,12,30) + 1day）
        assert_eq!(
            parse_import_date("1", false).unwrap(),
            Some("1899-12-31".to_string())
        );
        // 2024-01-01 の Excel シリアルは 45292
        assert_eq!(
            parse_import_date("45292", false).unwrap(),
            Some("2024-01-01".to_string())
        );
        assert!(parse_import_date("", true).is_err());
        assert!(parse_import_date("abc", false).is_err());
        assert!(parse_import_date("100001", false).is_err());
        assert!(parse_import_date("2024-13-01", false).is_err());
        assert!(parse_import_date("2024-02-30", false).is_err());
        // strptime の厳密性: 年 4 桁固定 / 余分な文字は不可 / 区切り混在不可
        assert!(parse_import_date("24-04-01", false).is_err());
        assert!(parse_import_date("2024-04-011", false).is_err());
        assert!(parse_import_date("2024-04/01", false).is_err());
    }

    #[test]
    fn parse_import_bool_variants() {
        assert_eq!(parse_import_bool("true", false).unwrap(), Some(true));
        assert_eq!(parse_import_bool("はい", false).unwrap(), Some(true));
        assert_eq!(parse_import_bool("いいえ", false).unwrap(), Some(false));
        assert_eq!(parse_import_bool("0", false).unwrap(), Some(false));
        assert!(parse_import_bool("maybe", false).is_err());
    }

    #[test]
    fn parse_child_status_variants() {
        assert_eq!(parse_child_status("在園", false).unwrap(), Some("enrolled".to_string()));
        assert_eq!(parse_child_status("graduated", false).unwrap(), Some("graduated".to_string()));
        assert_eq!(parse_child_status("退園", false).unwrap(), Some("withdrawn".to_string()));
        assert!(parse_child_status("unknown", false).is_err());
        assert!(parse_child_status("", true).is_err());
        assert_eq!(parse_child_status("", false).unwrap(), None);
    }

    #[test]
    fn parse_parent_status_variants() {
        assert_eq!(parse_parent_status("有効", false).unwrap(), Some("active".to_string()));
        assert_eq!(parse_parent_status("停止中", false).unwrap(), Some("inactive".to_string()));
        assert_eq!(parse_parent_status("停止", false).unwrap(), Some("inactive".to_string()));
        assert!(parse_parent_status("unknown", false).is_err());
    }

    #[test]
    fn registration_name_fields_valid() {
        let (parsed, errors) = parse_registration_name_fields("タナカ タロウ", "kana");
        assert!(errors.is_empty());
        assert_eq!(
            parsed,
            (
                "タナカ タロウ".to_string(),
                Some("kana".to_string())
            )
        );
        // 両方空は Python 同様 ("", None)、エラーなし
        let (parsed, errors) = parse_registration_name_fields("", "");
        assert!(errors.is_empty());
        assert_eq!(parsed, ("".to_string(), None));
    }

    #[test]
    fn registration_name_fields_mismatch_errors() {
        let (_, errors) = parse_registration_name_fields("タナカ", "");
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].message, "照合用氏名と照合用氏名種別は両方入力してください。");
    }

    #[test]
    fn registration_name_fields_kana_requires_katakana() {
        let (_, errors) = parse_registration_name_fields("tanaka", "kana");
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].message, "kana の照合用氏名にはカタカナを入力してください。");
        // ー のみでもカタカナ扱い
        let (parsed, errors) = parse_registration_name_fields("ー", "kana");
        assert!(errors.is_empty());
        assert_eq!(parsed.1, Some("kana".to_string()));
    }

    #[test]
    fn registration_name_fields_latin_requires_letters() {
        let (_, errors) = parse_registration_name_fields("12345", "latin");
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].message, "latin の照合用氏名には英字を入力してください。");
        // アクセント付き英字は OK
        let (parsed, errors) = parse_registration_name_fields("José", "latin");
        assert!(errors.is_empty());
        assert_eq!(parsed.1, Some("latin".to_string()));
    }

    #[test]
    fn registration_name_fields_invalid_type() {
        let (_, errors) = parse_registration_name_fields("タナカ", "romaji");
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].message, "kana または latin で入力してください。");
    }

    #[test]
    fn row_key_prefers_id() {
        assert_eq!(row_key("children", "12", "fallback"), "children:id:12");
        assert_eq!(row_key("children", "", "a|b"), "children:key:a|b");
    }

    #[test]
    fn duplicate_key_detection() {
        let mut seen = Vec::new();
        assert!(row_key("classrooms", "1", "x").ends_with(":id:1"));
        assert!(!check_duplicate_key(&mut seen, "classrooms:id:1"));
        assert!(check_duplicate_key(&mut seen, "classrooms:id:1"));
        // 自然キーは重複判定しない
        assert!(!check_duplicate_key(&mut seen, "classrooms:key:"));
        assert!(!check_duplicate_key(&mut seen, "classrooms:key:"));
    }

    #[test]
    fn validate_rows_rejects_missing_required_headers() {
        let matrix = vec![vec!["ID".to_string(), "クラス名".to_string()]];
        let out = validate_dataset_import_rows("classrooms", &matrix).unwrap();
        assert!(out
            .errors
            .iter()
            .any(|e| e.message == "必須列がありません。" && e.column == "表示順"));
    }

    #[test]
    fn validate_rows_flags_duplicate_headers() {
        let matrix = vec![
            vec!["ID".to_string(), "クラス名".to_string(), "表示順".to_string(), "クラス名".to_string()],
            vec!["1".to_string(), "ひまわり".to_string(), "1".to_string(), "ばら".to_string()],
        ];
        let out = validate_dataset_import_rows("classrooms", &matrix).unwrap();
        assert!(out
            .errors
            .iter()
            .any(|e| e.message == "列名が重複しています。" && e.column == "クラス名"));
    }

    #[test]
    fn validate_rows_normalizes_and_skips_empty() {
        let matrix = vec![
            vec!["ID".to_string(), "クラス名".to_string(), "表示順".to_string(), "備考".to_string()],
            vec!["1.0".to_string(), " ひまわり ".to_string(), "2.0".to_string(), "".to_string()],
            vec!["".to_string(), "".to_string(), "".to_string(), "".to_string()],
        ];
        let out = validate_dataset_import_rows("classrooms", &matrix).unwrap();
        assert_eq!(out.rows.len(), 1);
        assert_eq!(out.skipped_count, 1);
        let row = &out.rows[0];
        assert_eq!(row.row_number, 2);
        let id_value = row
            .values
            .iter()
            .find(|(h, _)| h == "ID")
            .map(|(_, v)| v.clone())
            .unwrap();
        assert_eq!(id_value, "1");
        // 未対応列 warning
        assert!(out.warnings.iter().any(|w| w.column == "備考"));
    }

    #[test]
    fn validate_rows_unknown_dataset_errors() {
        let matrix = vec![vec!["ID".to_string()]];
        let err = validate_dataset_import_rows("unknown", &matrix).unwrap_err();
        assert_eq!(err, "未対応のデータ種別です。");
    }

    #[test]
    fn excel_serial_matches_python_epoch() {
        // datetime(1899,12,30) + 1day = 1899-12-31
        assert_eq!(excel_serial_to_date_string(1), "1899-12-31");
        // 60 日目は 1900-02-28（Python は真のグレゴリオ計算）
        assert_eq!(excel_serial_to_date_string(60), "1900-02-28");
        // 61 日目は 1900-03-01
        assert_eq!(excel_serial_to_date_string(61), "1900-03-01");
        // 2026-12-18 は 46374
        assert_eq!(excel_serial_to_date_string(46374), "2026-12-18");
    }

    #[test]
    fn ledger_parse_excel_serial_matches_python() {
        // Python: base = date(1899, 12, 31 if value < 60 else 30); base + int(value) days
        assert_eq!(ledger_parse_excel_serial_date(1.0, false).unwrap(), "1900-01-01");
        assert_eq!(ledger_parse_excel_serial_date(59.0, false).unwrap(), "1900-02-28");
        // 60 は 1900 うるう年バグ補正でエラー
        assert_eq!(
            ledger_parse_excel_serial_date(60.0, false).unwrap_err(),
            "存在する日付を入力してください。"
        );
        assert_eq!(ledger_parse_excel_serial_date(61.0, false).unwrap(), "1900-03-01");
        // epoch1904: date(1904,1,1) + value days（Python timedelta と同じ）
        assert_eq!(ledger_parse_excel_serial_date(1.0, true).unwrap(), "1904-01-02");
        assert_eq!(ledger_parse_excel_serial_date(60.0, true).unwrap(), "1904-03-01");
        // 範囲外はエラー
        assert!(ledger_parse_excel_serial_date(0.0, false).is_err());
        assert!(ledger_parse_excel_serial_date(100001.0, false).is_err());
        assert!(ledger_parse_excel_serial_date(f64::NAN, false).is_err());
    }

    #[test]
    fn ledger_parse_date_variants() {
        // 文字列は (\d{4})[/.-](\d{1,2})[/.-](\d{1,2}) 完全一致（区切り混在可）
        assert_eq!(
            ledger_parse_date(&LedgerDateValue::Text("2024-04-01".into()), false).unwrap(),
            "2024-04-01"
        );
        assert_eq!(
            ledger_parse_date(&LedgerDateValue::Text("2024/4/1".into()), false).unwrap(),
            "2024-04-01"
        );
        assert_eq!(
            ledger_parse_date(&LedgerDateValue::Text("2024.04.01".into()), false).unwrap(),
            "2024-04-01"
        );
        // 区切り混在は Python 文字クラス [/.-] 上 OK
        assert_eq!(
            ledger_parse_date(&LedgerDateValue::Text("2024-04/01".into()), false).unwrap(),
            "2024-04-01"
        );
        assert!(ledger_parse_date(&LedgerDateValue::Text("24-04-01".into()), false).is_err());
        // 存在日チェックは Python date() の例外メッセージを再現
        assert_eq!(
            ledger_parse_date(&LedgerDateValue::Text("2024-02-30".into()), false).unwrap_err(),
            "day is out of range for month"
        );
        assert_eq!(
            ledger_parse_date(&LedgerDateValue::Text("2023-02-29".into()), false).unwrap_err(),
            "day is out of range for month"
        );
        assert_eq!(
            ledger_parse_date(&LedgerDateValue::Text("2024-13-01".into()), false).unwrap_err(),
            "month must be in 1..12"
        );
        // 数値はシリアル変換
        assert_eq!(
            ledger_parse_date(&LedgerDateValue::Number(45292.0), false).unwrap(),
            "2024-01-01"
        );
    }

    #[test]
    fn ledger_clean_rows_matches_python() {
        let headers: Vec<String> = ["姓", "名", "生年月日"].iter().map(|s| s.to_string()).collect();
        let row1 = BTreeMap::from([
            ("姓".to_string(), serde_json::json!(" 佐藤 ")),
            ("名".to_string(), serde_json::json!("太郎")),
            ("生年月日".to_string(), serde_json::json!("2021-04-01")),
            ("_line".to_string(), serde_json::json!(5)),
        ]);
        let out = ledger_clean_rows(&headers, &[row1]);
        assert!(out.error.is_none());
        assert_eq!(out.rows.len(), 1);
        assert_eq!(out.rows[0].line, 5);
        assert_eq!(out.rows[0].values[0], serde_json::json!("佐藤"));

        // 全空行は除外
        let empty = BTreeMap::from([
            ("姓".to_string(), serde_json::json!("")),
            ("名".to_string(), serde_json::json!("")),
            ("生年月日".to_string(), serde_json::json!("")),
        ]);
        let out = ledger_clean_rows(&headers, &[empty]);
        assert!(out.error.is_none());
        assert!(out.rows.is_empty());

        // 未知キーはエラー
        let bad = BTreeMap::from([
            ("姓".to_string(), serde_json::json!("a")),
            ("名".to_string(), serde_json::json!("b")),
            ("生年月日".to_string(), serde_json::json!("")),
            ("メモ".to_string(), serde_json::json!("x")),
        ]);
        let out = ledger_clean_rows(&headers, &[bad]);
        assert_eq!(out.error.as_deref(), Some("入力項目が不正です。Excelを読み込み直してください。"));

        // 行番号重複はエラー
        let dup1 = BTreeMap::from([
            ("姓".to_string(), serde_json::json!("a")),
            ("名".to_string(), serde_json::json!("b")),
            ("生年月日".to_string(), serde_json::json!("")),
            ("_line".to_string(), serde_json::json!(5)),
        ]);
        let dup2 = dup1.clone();
        let out = ledger_clean_rows(&headers, &[dup1, dup2]);
        assert_eq!(out.error.as_deref(), Some("行番号が不正または重複しています。"));

        // bool はエラー
        let bool_row = BTreeMap::from([
            ("姓".to_string(), serde_json::json!(true)),
            ("名".to_string(), serde_json::json!("b")),
            ("生年月日".to_string(), serde_json::json!("")),
        ]);
        let out = ledger_clean_rows(&headers, &[bool_row]);
        assert!(out.error.as_deref().unwrap_or("").contains("値が不正です。"));
    }

    use std::collections::BTreeMap;
}
