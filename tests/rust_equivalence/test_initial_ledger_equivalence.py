"""ledger（Rust）と initial_ledger_import（Python）の等価テスト（Phase R5: R5-14）。

1900 うるう年バグ補正（serial 60 の拒否）・1904 エポックを含む
Excel シリアル日付変換と clean_rows 行クレンジングが一致することを検証する。
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

import pytest

OPENICT_ROOT = Path(__file__).resolve().parents[2]
if str(OPENICT_ROOT) not in sys.path:
    sys.path.insert(0, str(OPENICT_ROOT))

from initial_ledger_import import clean_rows, parse_date  # noqa: E402

try:  # pragma: no cover - 環境依存
    import hoikuict_core  # type: ignore

    HAS_RUST = hasattr(hoikuict_core, "ledger_parse_excel_date_json")
except ImportError:  # pragma: no cover
    hoikuict_core = None  # type: ignore
    HAS_RUST = False

requires_rust = pytest.mark.skipif(
    not HAS_RUST, reason="hoikuict_core (Rust) に ledger 関数がありません"
)


def _rust_parse_date(value, *, epoch1904: bool = False):
    out = json.loads(
        hoikuict_core.ledger_parse_excel_date_json(
            json.dumps({"value": value, "epoch1904": epoch1904})
        )
    )
    if not out["ok"]:
        raise ValueError(out["error"])
    return out["value"]


def _rust_clean_rows(headers: list[str], rows: list[dict]) -> dict:
    return json.loads(
        hoikuict_core.ledger_clean_rows_json(
            json.dumps({"headers": headers, "rows": rows}, ensure_ascii=False)
        )
    )


# ---------------------------------------------------------------------------
# parse_date（1900 うるう年バグ補正・1904 エポック含む）
# ---------------------------------------------------------------------------


@requires_rust
class TestParseDateEquivalence:
    """parse_date の等価性。"""

    @pytest.mark.parametrize(
        "value,epoch1904",
        [
            (1, False),  # 1900-01-01
            (1, True),  # 1904-01-01
            (59, False),  # 1900-02-28
            (60, True),  # 1904-02-29（1904 は真のうるう年）
            (61, False),  # 1900-03-01
            (100000, False),
            (100000, True),
            (45292, False),  # 2024-01-01
            ("2024-04-01", False),
            ("2024/4/1", False),
            ("2024.04.01", False),
            ("2024-02-29", False),  # うるう年は可
            ("2023-02-29", False),  # 平年の 2/29 は不可
            ("2024-02-30", False),
            ("24-04-01", False),
            ("2024-04-011", False),
            ("2024-04/01", False),
            ("abc", False),
            ("", False),
            (0, False),
            (100001, False),
            (True, False),  # bool は数値扱いしない → 文字列化してエラー
        ],
    )
    def test_parse_date_matches(self, value, epoch1904: bool) -> None:
        py_error = None
        rust_error = None
        py_value = None
        rust_value = None
        try:
            py_value = parse_date(value, epoch1904=epoch1904)
        except ValueError as exc:
            py_error = str(exc)
        try:
            rust_value = _rust_parse_date(value, epoch1904=epoch1904)
        except ValueError as exc:
            rust_error = str(exc)
        assert (py_error, py_value) == (rust_error, rust_value)

    def test_serial_60_rejected_1900_accepted_1904(self) -> None:
        """Excel 1900 うるう年バグ: serial 60 は 1900 エポックのみ拒否。"""
        with pytest.raises(ValueError):
            parse_date(60, epoch1904=False)
        with pytest.raises(ValueError):
            _rust_parse_date(60, epoch1904=False)
        # 1904 エポックは 60 を受理（date(1904,1,1) + 60日 = 1904-03-01）
        assert parse_date(60, epoch1904=True) == "1904-03-01"
        assert _rust_parse_date(60, epoch1904=True) == "1904-03-01"


# ---------------------------------------------------------------------------
# clean_rows
# ---------------------------------------------------------------------------

LEDGER_HEADERS = ["姓", "名", "生年月日"]


@requires_rust
class TestCleanRowsEquivalence:
    """clean_rows の等価性。"""

    def test_basic_rows_match(self) -> None:
        rows = [
            {"姓": " 佐藤 ", "名": "太郎", "生年月日": "2021-04-01", "_line": 5},
            {"姓": "鈴木", "名": "次郎", "生年月日": 45292, "_line": 6},
        ]
        py_out = clean_rows([dict(r) for r in rows])
        rust_out = _rust_clean_rows(LEDGER_HEADERS, rows)
        assert rust_out.get("error") is None
        assert len(py_out) == len(rust_out["rows"]) == 2
        for py_row, rust_row in zip(py_out, rust_out["rows"]):
            assert py_row["_line"] == rust_row["_line"]
            for key, rust_value in zip(LEDGER_HEADERS, rust_row["values"]):
                assert py_row[key] == rust_value

    def test_empty_rows_dropped(self) -> None:
        rows = [{"姓": "", "名": "", "生年月日": "", "_line": 5}]
        py_out = clean_rows([dict(r) for r in rows])
        rust_out = _rust_clean_rows(LEDGER_HEADERS, rows)
        assert py_out == []
        assert rust_out["rows"] == []

    def test_line_default_and_strip(self) -> None:
        # _line なし → index + 5
        rows = [{"姓": "a", "名": "b", "生年月日": ""}]
        py_out = clean_rows([dict(r) for r in rows])
        rust_out = _rust_clean_rows(LEDGER_HEADERS, rows)
        assert py_out[0]["_line"] == 5 == rust_out["rows"][0]["_line"]

    def test_unknown_key_error(self) -> None:
        rows = [{"姓": "a", "名": "b", "生年月日": "", "メモ": "x", "_line": 5}]
        with pytest.raises(ValueError) as py_exc:
            clean_rows([dict(r) for r in rows])
        rust_out = _rust_clean_rows(LEDGER_HEADERS, rows)
        assert rust_out["error"] == str(py_exc.value)

    def test_duplicate_line_error(self) -> None:
        rows = [
            {"姓": "a", "名": "b", "生年月日": "", "_line": 5},
            {"姓": "a", "名": "b", "生年月日": "", "_line": 5},
        ]
        with pytest.raises(ValueError) as py_exc:
            clean_rows([dict(r) for r in rows])
        rust_out = _rust_clean_rows(LEDGER_HEADERS, rows)
        assert rust_out["error"] == str(py_exc.value)

    def test_line_out_of_range_error(self) -> None:
        rows = [{"姓": "a", "名": "b", "生年月日": "", "_line": 4}]
        with pytest.raises(ValueError) as py_exc:
            clean_rows([dict(r) for r in rows])
        rust_out = _rust_clean_rows(LEDGER_HEADERS, rows)
        assert rust_out["error"] == str(py_exc.value)

    def test_bool_value_error(self) -> None:
        rows = [{"姓": True, "名": "b", "生年月日": "", "_line": 5}]
        with pytest.raises(ValueError) as py_exc:
            clean_rows([dict(r) for r in rows])
        rust_out = _rust_clean_rows(LEDGER_HEADERS, rows)
        assert rust_out["error"] == str(py_exc.value)

    def test_over_1000_chars_error(self) -> None:
        rows = [{"姓": "あ" * 1001, "名": "b", "生年月日": "", "_line": 5}]
        with pytest.raises(ValueError) as py_exc:
            clean_rows([dict(r) for r in rows])
        rust_out = _rust_clean_rows(LEDGER_HEADERS, rows)
        assert rust_out["error"] == str(py_exc.value)

    def test_over_1000_rows_error(self) -> None:
        rows = [
            {"姓": f"a{i}", "名": "b", "生年月日": "", "_line": 5 + i}
            for i in range(1001)
        ]
        with pytest.raises(ValueError) as py_exc:
            clean_rows([dict(r) for r in rows])
        rust_out = _rust_clean_rows(LEDGER_HEADERS, rows)
        assert rust_out["error"] == str(py_exc.value)

    def test_missing_key_defaults_empty(self) -> None:
        rows = [{"姓": "a", "名": "b", "_line": 5}]  # 生年月日なし
        py_out = clean_rows([dict(r) for r in rows])
        rust_out = _rust_clean_rows(LEDGER_HEADERS, rows)
        assert py_out[0]["生年月日"] == ""
        assert rust_out["rows"][0]["values"][2] == ""
