"""import_validation（Rust）と data_transfer_service（Python）の等価テスト（Phase R5: R5-11）。

ヘッダ・セル正規化、型パーサ（int / date / bool）、照合用氏名フィールド、
行列バリデーション（parse_import_file 相当）について、
Rust と Python の結果が一致することを検証する。
"""

from __future__ import annotations

import json
import sys
from datetime import datetime, timedelta
from pathlib import Path

import pytest

OPENICT_ROOT = Path(__file__).resolve().parents[2]
if str(OPENICT_ROOT) not in sys.path:
    sys.path.insert(0, str(OPENICT_ROOT))

from data_transfer_service import (  # noqa: E402
    DATASETS,
    ImportPreviewResult,
    TransferMessage,
    _normalize_cell,
    _normalize_header,
    _parse_bool,
    _parse_date,
    _parse_int,
    _parse_registration_name_fields,
)

try:  # pragma: no cover - 環境依存
    import hoikuict_core  # type: ignore

    HAS_RUST = hasattr(hoikuict_core, "import_validate_dataset_rows_json")
except ImportError:  # pragma: no cover
    hoikuict_core = None  # type: ignore
    HAS_RUST = False

requires_rust = pytest.mark.skipif(
    not HAS_RUST, reason="hoikuict_core (Rust) に import_validation 関数がありません"
)


# ---------------------------------------------------------------------------
# Python 側ヘルパー（ImportPreviewResult へのエラー追記を結果 dict 化）
# ---------------------------------------------------------------------------


def _py_result() -> ImportPreviewResult:
    return ImportPreviewResult(dataset="x", dataset_label="x", filename="x.xlsx")


def _pack(out) -> tuple:
    """(errors, value) を 1 つの比較用タプルにする。

    Rust 単体関数は column 名を保持しないため、比較は (value, message) のみ。
    （column は validate_dataset_import_rows / _plan_* 側で付与される）
    """
    errors, value = out
    if errors:
        return ("error", [(e.value, e.message) for e in errors])
    return ("value", value)


def _py_parse_int(value: str, *, required: bool = False, default: int | None = None):
    result = _py_result()
    parsed = _parse_int(value, 1, "列", result, required=required, default=default)
    return _pack((result.errors, parsed))


def _py_parse_date(value: str, *, required: bool = False):
    result = _py_result()
    parsed = _parse_date(value, 1, "列", result, required=required)
    if parsed is not None:
        parsed = parsed.isoformat()
    return _pack((result.errors, parsed))


def _py_parse_bool(value: str, *, required: bool = False):
    result = _py_result()
    parsed = _parse_bool(value, 1, "列", result, required=required)
    return _pack((result.errors, parsed))


# ---------------------------------------------------------------------------
# Rust 側ヘルパー
# ---------------------------------------------------------------------------


def _rust_err_tuple(out: dict) -> tuple:
    """{"ok": false, "error": {column, value, message}} を ("error", [(val, msg)]) 化。"""
    err = out["error"]
    return ("error", [(err.get("value", ""), err["message"])])


def _rust_parse_int(value: str, *, required: bool = False, default: int | None = None):
    payload: dict = {"value": value, "required": required}
    if default is not None:
        payload["default"] = default
    out = json.loads(hoikuict_core.import_parse_int_json(json.dumps(payload)))
    if not out["ok"]:
        return _rust_err_tuple(out)
    return ("value", out["value"])


def _rust_parse_date(value: str, *, required: bool = False):
    out = json.loads(
        hoikuict_core.import_parse_date_json(
            json.dumps({"value": value, "required": required})
        )
    )
    if not out["ok"]:
        return _rust_err_tuple(out)
    return ("value", out["value"])


def _rust_parse_bool(value: str, *, required: bool = False):
    out = json.loads(
        hoikuict_core.import_parse_bool_json(
            json.dumps({"value": value, "required": required})
        )
    )
    if not out["ok"]:
        return _rust_err_tuple(out)
    return ("value", out["value"])


def _rust_validate_rows(dataset: str, matrix: list[list[str]]) -> dict:
    return json.loads(
        hoikuict_core.import_validate_dataset_rows_json(
            json.dumps({"dataset": dataset, "matrix": matrix}, ensure_ascii=False)
        )
    )


def _rust_name_fields(verification_name: str, verification_name_type: str) -> dict:
    return json.loads(
        hoikuict_core.import_parse_name_fields_json(
            json.dumps(
                {
                    "verificationName": verification_name,
                    "verificationNameType": verification_name_type,
                },
                ensure_ascii=False,
            )
        )
    )


# ---------------------------------------------------------------------------
# 正規化（R5-08）
# ---------------------------------------------------------------------------


@requires_rust
class TestNormalizeEquivalence:
    """_normalize_header / _normalize_cell の等価性。"""

    @pytest.mark.parametrize(
        "raw",
        ["ID", "\ufeff ID ", "  クラス名  ", "", "表示順"],
    )
    def test_header_normalization_matches(self, raw: str) -> None:
        assert hoikuict_core.import_normalize_header_json(raw) == _normalize_header(raw)

    @pytest.mark.parametrize(
        "raw",
        ["42", " 42 ", "42.0", "42.5", "1.00", "", None, "ひまわり"],
    )
    def test_cell_normalization_matches(self, raw) -> None:
        assert hoikuict_core.import_normalize_cell_json(raw) == _normalize_cell(raw)


# ---------------------------------------------------------------------------
# 型パーサ（R5-08）
# ---------------------------------------------------------------------------


@requires_rust
class TestParseIntEquivalence:
    """_parse_int の等価性。"""

    @pytest.mark.parametrize(
        "value,required,default",
        [
            ("42", False, None),
            ("42", True, None),
            ("", False, None),
            ("", False, 7),
            ("", True, None),
            ("abc", False, None),
            ("abc", True, None),
            ("-5", False, None),
            ("3.14", False, None),
        ],
    )
    def test_int_parsing_matches(self, value: str, required: bool, default) -> None:
        assert _rust_parse_int(
            value, required=required, default=default
        ) == _py_parse_int(value, required=required, default=default)


@requires_rust
class TestParseDateEquivalence:
    """_parse_date の等価性。"""

    @pytest.mark.parametrize(
        "value,required",
        [
            ("2024-04-01", False),
            ("2024/04/01", False),
            ("2024-4-1", False),
            ("1", False),
            ("45292", False),
            ("100000", False),
            ("100001", False),
            ("0", False),
            ("abc", False),
            ("", False),
            ("", True),
            ("2024-13-01", False),
            ("2024-02-30", False),
            ("24-04-01", False),
            ("2024-04-011", False),
            ("2024-04/01", False),
            ("2024-02-29", False),  # うるう年は可
            ("2023-02-29", False),  # 平年の 2/29 は不可
        ],
    )
    def test_date_parsing_matches(self, value: str, required: bool) -> None:
        assert _rust_parse_date(value, required=required) == _py_parse_date(
            value, required=required
        )

    def test_excel_serial_boundary_matches_python(self) -> None:
        """シリアル境界（1 と 100000）で Python と同一日付。"""
        for serial in (1, 100000):
            py_out = _py_parse_date(str(serial))
            rust_out = _rust_parse_date(str(serial))
            assert py_out == rust_out
            if py_out[0] == "value":
                expected = (
                    (datetime(1899, 12, 30) + timedelta(days=serial)).date().isoformat()
                )
                assert py_out[1] == expected


@requires_rust
class TestParseBoolEquivalence:
    """_parse_bool の等価性。"""

    @pytest.mark.parametrize(
        "value,required",
        [
            ("true", False),
            ("TRUE", False),
            ("1", False),
            ("yes", False),
            ("y", False),
            ("はい", False),
            ("有", False),
            ("あり", False),
            ("false", False),
            ("0", False),
            ("no", False),
            ("いいえ", False),
            ("無", False),
            ("なし", False),
            ("", False),
            ("", True),
            ("maybe", False),
            ("unko", False),
        ],
    )
    def test_bool_parsing_matches(self, value: str, required: bool) -> None:
        assert _rust_parse_bool(value, required=required) == _py_parse_bool(
            value, required=required
        )


@requires_rust
class TestNameFieldsEquivalence:
    """_parse_registration_name_fields の等価性。"""

    @pytest.mark.parametrize(
        "name,name_type",
        [
            ("タナカ タロウ", "kana"),
            ("tanaka", "kana"),
            ("タナカ", ""),
            ("", "kana"),
            ("", ""),
            ("TANAKA", "latin"),
            ("ＴＡＮＡＫＡ", "latin"),
            ("タナカ", "latin"),
            ("タナカ タロウ", "KANA"),
        ],
    )
    def test_name_fields_match_python(self, name: str, name_type: str) -> None:
        """Rust と Python で (name, nameType, errors) が一致。

        Python 側は (row, row_number, result) を取り、errors には列名
        「照合用氏名」または「照合用氏名種別」が入る。Rust 側は
        (verificationName, verificationNameType) を受けて同等の検証をする。
        """
        result = _py_result()
        py_name, py_name_type = _parse_registration_name_fields(
            {"照合用氏名": name, "照合用氏名種別": name_type}, 1, result
        )
        rust = _rust_name_fields(name, name_type)

        py_errors = [(e.value, e.message) for e in result.errors]
        rust_errors = [(e.get("value", ""), e["message"]) for e in rust["errors"]]
        assert py_errors == rust_errors
        assert (py_name, py_name_type) == (rust["name"], rust["nameType"])


# ---------------------------------------------------------------------------
# 行列バリデーション（R5-10、parse_import_file 相当）
# ---------------------------------------------------------------------------


@requires_rust
class TestValidateDatasetRowsEquivalence:
    """parse_import_file の行列処理部分と validate_dataset_import_rows の等価性。"""

    def _py_parse_matrix(self, dataset: str, matrix: list[list[str]]):
        """Python parse_import_file から行列処理部分だけを抽出したリファレンス実装。

        （parse_import_file は bytes を受けるため、matrix から直接同等処理を再現）
        """
        definition = DATASETS[dataset]
        headers = [_normalize_header(item) for item in matrix[0]]
        errors: list[TransferMessage] = []
        duplicate_headers = sorted(
            {header for header in headers if header and headers.count(header) > 1}
        )
        for header in duplicate_headers:
            errors.append(TransferMessage(1, header, "", "列名が重複しています。"))
        for expected_header in definition.headers:
            if expected_header not in headers:
                errors.append(
                    TransferMessage(1, expected_header, "", "必須列がありません。")
                )
        if errors:
            return {"rows": [], "skipped_count": 0, "errors": errors, "warnings": []}

        rows: list[tuple[int, dict[str, str]]] = []
        skipped_count = 0
        for row_number, raw_row in enumerate(matrix[1:], start=2):
            values = {
                header: _normalize_cell(raw_row[index] if index < len(raw_row) else "")
                for index, header in enumerate(headers)
            }
            expected_values = {
                header: values.get(header, "") for header in definition.all_headers
            }
            if not any(expected_values.values()):
                skipped_count += 1
                continue
            rows.append((row_number, expected_values))

        warnings = [
            TransferMessage(1, header, "", "未対応の列は取り込みません。")
            for header in headers
            if header and header not in definition.all_headers
        ]
        return {
            "rows": rows,
            "skipped_count": skipped_count,
            "errors": errors,
            "warnings": warnings,
        }

    @pytest.mark.parametrize(
        "dataset",
        [
            "staff_users",
            "classrooms",
            "families",
            "children",
            "parent_accounts",
            "parent_child_links",
        ],
    )
    def test_matrix_matches_python(self, rust_core, dataset: str) -> None:
        """6 データセットの基本行列で Rust と Python の抽出結果が一致。"""
        matrix = {
            "staff_users": [
                # Python staff_csv.STAFF_HEADERS = ("ID", "表示名", "メールアドレス", "表示順")
                ["ID", "表示名", "メールアドレス", "表示順", "備考"],
                ["1.0", " 佐藤太郎 ", " a@example.com ", "2.0", "x"],
                ["", "", "", "", ""],
                ["2", "鈴木次郎", "b@example.com", "1", ""],
            ],
            "classrooms": [
                ["ID", "クラス名", "備考"],
                ["1.0", " ひまわり ", "x"],
                ["", "", ""],
                ["2", "たんぽぽ", ""],
            ],
            "families": [
                ["ID", "家庭名", "備考"],
                ["1.0", " 佐藤家 ", "x"],
                ["", "", ""],
                ["2", "鈴木家", ""],
            ],
            "children": [
                [
                    "ID",
                    "姓",
                    "名",
                    "姓カナ",
                    "名カナ",
                    "生年月日",
                    "入園日",
                    "退園日",
                    "在園状態",
                    "クラス名",
                    "家庭ID",
                    "家庭名",
                    "住所",
                    "電話番号",
                    "備考",
                ],
                [
                    "1.0",
                    " 園児 ",
                    "花子",
                    "エンジ",
                    "ハナコ",
                    "2021-04-01",
                    "2024-04-01",
                    "",
                    "enrolled",
                    " ひまわり ",
                    "1.0",
                    "佐藤家",
                    "",
                    "",
                    "x",
                ],
                ["", "", "", "", "", "", "", "", "", "", "", "", "", "", ""],
                [
                    "2",
                    "園児",
                    "太郎",
                    "エンジ",
                    "タロウ",
                    "2020-04-01",
                    "2023-04-01",
                    "",
                    "enrolled",
                    "たんぽぽ",
                    "2",
                    "鈴木家",
                    "",
                    "",
                    "",
                ],
            ],
            "parent_accounts": [
                [
                    "ID",
                    "表示名",
                    "メールアドレス",
                    "電話番号",
                    "住所",
                    "勤務先",
                    "勤務先住所",
                    "勤務先電話番号",
                    "家庭ID",
                    "家庭名",
                    "状態",
                    "備考",
                ],
                [
                    "1.0",
                    " 佐藤太郎 ",
                    " a@example.com ",
                    "090-0000-0000",
                    "",
                    "",
                    "",
                    "",
                    "1.0",
                    "佐藤家",
                    "active",
                    "x",
                ],
                ["", "", "", "", "", "", "", "", "", "", "", ""],
                [
                    "2",
                    "鈴木次郎",
                    "b@example.com",
                    "",
                    "",
                    "",
                    "",
                    "",
                    "2",
                    "鈴木家",
                    "active",
                    "",
                ],
            ],
            "parent_child_links": [
                [
                    "ID",
                    "保護者ID",
                    "保護者メールアドレス",
                    "園児ID",
                    "園児姓カナ",
                    "園児名カナ",
                    "園児生年月日",
                    "続柄",
                    "主連絡先",
                    "備考",
                ],
                [
                    "1.0",
                    "1.0",
                    " a@example.com ",
                    "1.0",
                    "エンジ",
                    "ハナコ",
                    "2021-04-01",
                    "母",
                    "true",
                    "x",
                ],
                ["", "", "", "", "", "", "", "", "", ""],
                [
                    "2",
                    "2",
                    "b@example.com",
                    "2",
                    "エンジ",
                    "タロウ",
                    "2020-04-01",
                    "父",
                    "false",
                    "",
                ],
            ],
        }[dataset]

        py_out = self._py_parse_matrix(dataset, matrix)
        rust_out = _rust_validate_rows(dataset, matrix)

        assert [(n, dict(d)) for n, d in py_out["rows"]] == [
            (r["rowNumber"], dict(r["values"])) for r in rust_out["rows"]
        ]
        assert py_out["skipped_count"] == rust_out["skippedCount"]
        assert [(e.column, e.message) for e in py_out["errors"]] == [
            (e["column"], e["message"]) for e in rust_out["errors"]
        ]
        assert [(w.column, w.message) for w in py_out["warnings"]] == [
            (w["column"], w["message"]) for w in rust_out["warnings"]
        ]

    def test_duplicate_headers_error(self, rust_core) -> None:
        matrix = [
            ["ID", "ID", "クラス名"],
            ["1", "2", "ひまわり"],
        ]
        py_out = self._py_parse_matrix("classrooms", matrix)
        rust_out = _rust_validate_rows("classrooms", matrix)
        assert py_out["errors"]
        assert [(e.column, e.message) for e in py_out["errors"]] == [
            (e["column"], e["message"]) for e in rust_out["errors"]
        ]
        assert rust_out["rows"] == []

    def test_missing_required_headers_error(self, rust_core) -> None:
        matrix = [
            ["クラス名"],
            ["ひまわり"],
        ]
        py_out = self._py_parse_matrix("classrooms", matrix)
        rust_out = _rust_validate_rows("classrooms", matrix)
        assert py_out["errors"]
        assert [e.column for e in py_out["errors"]] == [
            e["column"] for e in rust_out["errors"]
        ]

    def test_short_row_padding_matches(self, rust_core) -> None:
        """行が短い場合の空文字パディング一致。"""
        matrix = [
            ["ID", "クラス名", "表示順"],
            ["1", "ひまわり"],
        ]
        py_out = self._py_parse_matrix("classrooms", matrix)
        rust_out = _rust_validate_rows("classrooms", matrix)
        assert [(n, dict(d)) for n, d in py_out["rows"]] == [
            (r["rowNumber"], dict(r["values"])) for r in rust_out["rows"]
        ]

    def test_unknown_column_warning_matches(self, rust_core) -> None:
        matrix = [
            ["ID", "クラス名", "表示順", "メモ"],
            ["1", "ひまわり", "1", "note"],
        ]
        py_out = self._py_parse_matrix("classrooms", matrix)
        rust_out = _rust_validate_rows("classrooms", matrix)
        assert [w.column for w in py_out["warnings"]] == [
            w["column"] for w in rust_out["warnings"]
        ]

    def test_empty_matrix_returns_no_data_error(self, rust_core) -> None:
        """空行列は Python parse_import_file と同一文言のエラーを errors[0] で返す。

        （Python は parse_import_file で bytes→matrix 変換後に空チェックする。
        Rust は行列検証の入口で同一文言のエラーを返す。）
        """
        out = _rust_validate_rows("classrooms", [])
        assert out["rows"] == []
        assert [(e["column"], e["message"]) for e in out["errors"]] == [
            ("ファイル", "ファイルにデータがありません。")
        ]

    def test_empty_headers_row_errors(self, rust_core) -> None:
        """ヘッダ行のみ空文字の行列は必須列エラーになる（Python と同じ判定）。"""
        out = _rust_validate_rows("classrooms", [[""]])
        assert out["rows"] == []
        assert [e["column"] for e in out["errors"]] == ["ID", "クラス名", "表示順"]
        assert all(e["message"] == "必須列がありません。" for e in out["errors"])

    def test_unknown_dataset_error(self, rust_core) -> None:
        with pytest.raises(Exception) as exc_info:
            _rust_validate_rows("unknown", [["ID"]])
        assert "未対応のデータ種別です。" in str(exc_info.value)
