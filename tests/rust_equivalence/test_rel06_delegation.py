"""REL06: Rust 委譲が「実際に Rust を通っている」ことを確認するテスト。

以前は次の不具合により、Rust 呼び出しが毎回失敗して黙って Python 実装に戻っていた。
- 全銀レコード（`zengin_build_*_json`）: 生の 120 文字を `json.loads` していたため、
  トレーラ・エンドが整数に化けて `isinstance(record, str)` が常に偽になった。
- 文例取り込み（`plan_docs/services/bunrei.py`）: `tabular_*` に bytes や誤った引数を渡して
  常に TypeError になり、`except Exception: pass` で握りつぶされていた。

ここでは Python 側のフォールバック実装（フォーマッタ・csv/zipfile）を「呼ばれたら失敗」に差し替え、
Rust 側だけで結果が返ることと、フォールバック結果と一致することを検証する。
"""

from __future__ import annotations

import io
import zipfile
from datetime import date
from types import ModuleType

import pytest

import rust_core_bridge
import zengin_service
from plan_docs.services import bunrei


@pytest.fixture()
def core(rust_core):
    if not isinstance(rust_core, ModuleType):
        pytest.skip(str(rust_core))
    for name in (
        "zengin_build_trailer_json",
        "zengin_build_end_json",
        "tabular_read_csv_matrix_json",
        "tabular_build_xlsx_bytes",
    ):
        if not hasattr(rust_core, name):
            pytest.skip(f"hoikuict_core に {name} がありません")
    return rust_core


def _boom(*_args, **_kwargs):
    raise AssertionError(
        "Python フォールバックが呼ばれました（Rust を経由していません）"
    )


# ---------------------------------------------------------------------------
# 全銀レコード
# ---------------------------------------------------------------------------


def test_call_str_fn_returns_raw_120_char_records(core):
    end = rust_core_bridge.call_str_fn("zengin_build_end_json", {})
    assert isinstance(end, str) and len(end) == 120 and end.startswith("9")
    trailer = rust_core_bridge.call_str_fn(
        "zengin_build_trailer_json",
        {
            "total_count": 2,
            "total_amount": 3000,
            "paid_count": 1,
            "paid_amount": 1000,
            "failed_count": 1,
            "failed_amount": 2000,
        },
    )
    assert isinstance(trailer, str) and len(trailer) == 120 and trailer.startswith("8")


def test_call_json_fn_would_have_turned_records_into_numbers(core):
    """旧実装の原因の再現: json.loads すると固定長レコードが整数になる。"""
    raw = rust_core_bridge.call_json_fn("zengin_build_end_json", {})
    assert not isinstance(raw, str)


def test_zengin_trailer_and_end_use_rust_and_match_python(core, monkeypatch):
    class _Line:
        def __init__(self, amount):
            self.amount = amount

    lines = [_Line(1000), _Line(2000)]
    with monkeypatch.context() as m:
        m.setattr(zengin_service, "_get_rust_core", lambda: None)
        py_trailer = zengin_service.build_trailer_record(lines)
        py_end = zengin_service.build_end_record()

    # Rust 経由のときは Python のフォーマッタが一切呼ばれないはず
    monkeypatch.setattr(zengin_service, "format_n", _boom)
    monkeypatch.setattr(zengin_service, "format_c", _boom)
    assert zengin_service.build_trailer_record(lines) == py_trailer
    assert zengin_service.build_end_record() == py_end


def test_zengin_header_and_data_use_rust_and_match_python(core, monkeypatch):
    settings = {
        "file_encoding": "cp932",
        "code_type": "0",
        "collector_code": "1234567890",
        "collector_name_kana": "ﾎｲｸｴﾝ",
        "withdrawal_bank_code": "0001",
        "withdrawal_bank_name_kana": "ﾃｽﾄｷﾞﾝｺｳ",
        "withdrawal_branch_code": "001",
        "withdrawal_branch_name_kana": "ﾎﾝﾃﾝ",
        "collector_account_type": "1",
        "collector_account_number": "1234567",
    }

    class _Line:
        amount = 1500
        bank_snapshot = {
            "bank_code": "0005",
            "bank_name_kana": "ﾃｽﾄ",
            "branch_code": "123",
            "branch_name_kana": "ｼﾃﾝ",
            "account_type": "1",
            "account_number": "7654321",
            "account_holder_kana": "ﾔﾏﾀﾞ ﾀﾛｳ",
            "new_code": "0",
            "customer_number": "42",
        }

    with monkeypatch.context() as m:
        m.setattr(zengin_service, "_get_rust_core", lambda: None)
        py_header = zengin_service.build_header_record(settings, date(2026, 4, 27))
        py_data = zengin_service.build_data_record(_Line())

    monkeypatch.setattr(zengin_service, "format_n", _boom)
    monkeypatch.setattr(zengin_service, "format_c", _boom)
    assert zengin_service.build_header_record(settings, date(2026, 4, 27)) == py_header
    assert zengin_service.build_data_record(_Line()) == py_data


# ---------------------------------------------------------------------------
# 文例取り込み（bunrei.py）
# ---------------------------------------------------------------------------


def test_bunrei_csv_rows_use_rust_and_match_python(core, monkeypatch):
    content = '項目,文例\r\n月案,"カンマ,入り"\r\n\r\n年案,通常\r\n'.encode("utf-8-sig")
    with monkeypatch.context() as m:
        m.setattr(bunrei, "_get_rust_core", lambda: None)
        expected = bunrei._read_csv_rows(content)
    monkeypatch.setattr(bunrei.csv, "DictReader", _boom)
    assert bunrei._read_csv_rows(content) == expected
    assert expected == [
        {"項目": "月案", "文例": "カンマ,入り"},
        {"項目": "年案", "文例": "通常"},
    ]


def test_bunrei_build_and_read_xlsx_use_rust(core, monkeypatch):
    rows = [["項目", "文例"], ["月案", '<特殊> & "引用"'], ["年案", ""]]
    with monkeypatch.context() as m:
        m.setattr(bunrei, "_get_rust_core", lambda: None)
        py_bytes = bunrei._build_xlsx(rows)
        py_rows = bunrei._read_xlsx_rows(py_bytes)

    monkeypatch.setattr(bunrei.zipfile, "ZipFile", _boom)
    rust_bytes = bunrei._build_xlsx(rows)
    assert rust_bytes[:2] == b"PK"
    monkeypatch.undo()  # 読み取りは本物の zipfile でも通ること（相互運用）を後で確認
    with zipfile.ZipFile(io.BytesIO(rust_bytes)) as archive:
        assert "xl/worksheets/sheet1.xml" in archive.namelist()

    # Rust の読み取りは zipfile を使わない
    monkeypatch.setattr(bunrei.zipfile, "ZipFile", _boom)
    assert bunrei._read_xlsx_rows(rust_bytes) == py_rows
    assert py_rows == [
        {"項目": "月案", "文例": '<特殊> & "引用"'},
        {"項目": "年案", "文例": ""},
    ]


def test_bunrei_xlsx_guard_error_is_not_swallowed(core):
    """上限超過など入力不正の ValueError は Python 実装へ逃がさずそのまま伝播する。"""
    sheet = (
        '<?xml version="1.0"?>'
        '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
        '<sheetData><row r="1"><c r="ZZZZZZ1"/></row></sheetData></worksheet>'
    )
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w", zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("xl/worksheets/sheet1.xml", sheet)
        archive.writestr("xl/workbook.xml", "<workbook/>")
    with pytest.raises(ValueError, match="列数が許容上限"):
        bunrei._read_xlsx_rows(buffer.getvalue())
