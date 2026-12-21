"""tabular（Rust）と data_transfer_service（Python）の等価テスト（Phase R5: R5-07）。

CSV 読み書き・XLSX 読み書きについて、日本語・改行入りセル・クォート・
空行・Zip 上限超過を含む各ケースで Rust と Python の結果が一致することを検証する。
"""

from __future__ import annotations

import base64
import io
import json
import sys
import zipfile
from pathlib import Path

import pytest

OPENICT_ROOT = Path(__file__).resolve().parents[2]
if str(OPENICT_ROOT) not in sys.path:
    sys.path.insert(0, str(OPENICT_ROOT))

from data_transfer_service import (  # noqa: E402
    _read_csv_matrix,
    _read_xlsx_matrix,
    build_csv_content,
    build_xlsx_content,
)

try:  # pragma: no cover - 環境依存
    import hoikuict_core  # type: ignore

    HAS_RUST = hasattr(hoikuict_core, "tabular_build_csv_bytes")
except ImportError:  # pragma: no cover
    hoikuict_core = None  # type: ignore
    HAS_RUST = False

requires_rust = pytest.mark.skipif(
    not HAS_RUST, reason="hoikuict_core (Rust) に tabular 関数がありません"
)


def _to_b64(data: bytes) -> str:
    return base64.b64encode(data).decode("ascii")


def _from_b64(encoded: str) -> bytes:
    return base64.b64decode(encoded)


def _rust_csv_bytes(core, rows: list[list[str]]) -> bytes:
    return _from_b64(core.tabular_build_csv_bytes(json.dumps(rows)))


def _rust_read_csv(core, content: bytes) -> list[list[str]]:
    return json.loads(core.tabular_read_csv_matrix_json(_to_b64(content)))


def _rust_xlsx_bytes(core, rows: list[list[str]], sheet_name: str) -> bytes:
    return _from_b64(core.tabular_build_xlsx_bytes(json.dumps(rows), sheet_name))


def _rust_read_xlsx(core, content: bytes) -> list[list[str]]:
    return json.loads(core.tabular_read_xlsx_matrix_json(_to_b64(content)))


@requires_rust
class TestCsvEquivalence:
    """build_csv_content / _read_csv_matrix の等価性。"""

    def test_build_csv_basic_and_bom(self, rust_core):
        rows = [["氏名", "備考"], ["田中 太郎", "メモ"]]
        py_bytes = build_csv_content(rows)
        rs_bytes = _rust_csv_bytes(rust_core, rows)
        assert py_bytes == rs_bytes
        assert rs_bytes.startswith(b"\xef\xbb\xbf")

    def test_build_csv_formula_escape_and_numeric_passthrough(self, rust_core):
        rows = [["=cmd", "+1", "-100"], ["@sum", "\tx", "100"]]
        py_bytes = build_csv_content(rows)
        rs_bytes = _rust_csv_bytes(rust_core, rows)
        assert py_bytes == rs_bytes

    def test_build_csv_quoting_and_newline_cell(self, rust_core):
        rows = [["a,b", 'he said "hi"'], ["multi\nline", ""]]
        py_bytes = build_csv_content(rows)
        rs_bytes = _rust_csv_bytes(rust_core, rows)
        assert py_bytes == rs_bytes

    def test_read_csv_utf8_bom(self, rust_core):
        raw = "氏名,点数\r\n田中,90\r\n".encode("utf-8-sig")
        assert _read_csv_matrix(raw) == _rust_read_csv(rust_core, raw)
        assert _rust_read_csv(rust_core, raw) == [["氏名", "点数"], ["田中", "90"]]

    def test_read_csv_cp932_fallback(self, rust_core):
        raw = "氏名,点数\r\n佐藤,80\r\n".encode("cp932")
        assert _read_csv_matrix(raw) == _rust_read_csv(rust_core, raw)
        assert _rust_read_csv(rust_core, raw) == [["氏名", "点数"], ["佐藤", "80"]]

    def test_read_csv_quoted_comma_quote_newline(self, rust_core):
        raw = 'a,"b,c","he said ""hi""","line1\nline2"\r\n"",,\r\n'.encode("utf-8")
        expected = [["a", "b,c", 'he said "hi"', "line1\nline2"], ["", "", ""]]
        assert _read_csv_matrix(raw) == expected
        assert _rust_read_csv(rust_core, raw) == expected

    def test_read_csv_lf_only_and_no_final_newline(self, rust_core):
        raw = "x,y\n1,2".encode("utf-8")
        assert _read_csv_matrix(raw) == _rust_read_csv(rust_core, raw)

    def test_read_csv_empty_rows(self, rust_core):
        raw = "\r\n\r\na,b\r\n".encode("utf-8")
        assert _read_csv_matrix(raw) == _rust_read_csv(rust_core, raw)

    def test_csv_roundtrip_matrix(self, rust_core):
        rows = [
            ["ID", "名前", "備考"],
            ["1", "山田 花子", 'カンマ, 引用" 改行\nあり'],
            ["2", "", '=HYPERLINK("x")'],
            ["3", "0", "-42"],
        ]
        content = build_csv_content(rows)
        assert _read_csv_matrix(content) == _rust_read_csv(rust_core, content)


@requires_rust
class TestXlsxEquivalence:
    """build_xlsx_content / _read_xlsx_matrix の等価性。"""

    def test_build_xlsx_contains_same_entries(self, rust_core):
        rows = [["氏名", "備考"], ["田中", "メモ"]]
        py_bytes = build_xlsx_content(rows, "台帳")
        rs_bytes = _rust_xlsx_bytes(rust_core, rows, "台帳")
        py_names = sorted(zipfile.ZipFile(io.BytesIO(py_bytes)).namelist())
        rs_names = sorted(zipfile.ZipFile(io.BytesIO(rs_bytes)).namelist())
        assert py_names == rs_names
        assert len(rs_bytes) > 0

    def test_xlsx_roundtrip_japanese_and_special(self, rust_core):
        rows = [
            ["氏名", "備考"],
            ["田中 太郎", '<特殊> & "引用"'],
            ["", "multi\nline"],
        ]
        py_bytes = build_xlsx_content(rows, "台帳")
        assert _read_xlsx_matrix(py_bytes) == rows
        rs_bytes = _rust_xlsx_bytes(rust_core, rows, "台帳")
        assert _rust_read_xlsx(rust_core, rs_bytes) == rows
        # Rust 生成 XLSX も Python 側リーダーで読める（相互運用）
        assert _read_xlsx_matrix(rs_bytes) == rows

    def test_xlsx_sheet_name_truncated_to_31(self, rust_core):
        long_name = "あ" * 40
        py_bytes = build_xlsx_content([["a"]], long_name)
        rs_bytes = _rust_xlsx_bytes(rust_core, [["a"]], long_name)
        py_wb = (
            zipfile.ZipFile(io.BytesIO(py_bytes))
            .read("xl/workbook.xml")
            .decode("utf-8")
        )
        rs_wb = (
            zipfile.ZipFile(io.BytesIO(rs_bytes))
            .read("xl/workbook.xml")
            .decode("utf-8")
        )
        assert 'name="' + "あ" * 31 + '"' in py_wb
        assert 'name="' + "あ" * 31 + '"' in rs_wb

    def test_xlsx_empty_cells(self, rust_core):
        rows = [["a", "", ""], ["", "b", ""]]
        py_bytes = build_xlsx_content(rows, "S")
        assert _read_xlsx_matrix(py_bytes) == rows
        rs_bytes = _rust_xlsx_bytes(rust_core, rows, "S")
        assert _rust_read_xlsx(rust_core, rs_bytes) == rows


@requires_rust
class TestXlsxGuardEquivalence:
    """Zip ボムガード等の異常系の挙動一致。"""

    def test_multi_sheet_rejected_by_both(self, rust_core):
        buffer = io.BytesIO()
        with zipfile.ZipFile(buffer, "w", zipfile.ZIP_DEFLATED) as archive:
            archive.writestr("xl/worksheets/sheet1.xml", "<sheetData/>")
            archive.writestr("xl/worksheets/sheet2.xml", "<sheetData/>")
            archive.writestr("xl/workbook.xml", "<workbook/>")
        content = buffer.getvalue()
        with pytest.raises((ValueError, KeyError, zipfile.BadZipFile)):
            _read_xlsx_matrix(content)
        with pytest.raises(ValueError):
            _rust_read_xlsx(rust_core, content)

    def test_non_zip_rejected_by_both(self, rust_core):
        content = b"not a zip file at all"
        with pytest.raises((ValueError, zipfile.BadZipFile)):
            _read_xlsx_matrix(content)
        with pytest.raises(ValueError):
            _rust_read_xlsx(rust_core, content)

    def test_oversized_member_rejected_by_both(self, rust_core):
        # 宣言サイズ（uncompressed size）を 11MB に偽装した ZIP を手動構築する。
        # （zipfile.writestr は file_size を実データ長で上書きするため直接バイト列を編集）
        raw_sheet = b"<sheetData/>"
        buffer = io.BytesIO()
        with zipfile.ZipFile(buffer, "w", zipfile.ZIP_STORED) as archive:
            archive.writestr("xl/worksheets/sheet1.xml", raw_sheet)
        content = bytearray(buffer.getvalue())
        # ローカルヘッダの uncompressed size（30バイトヘッダ末尾の 8 バイト）を書き換え
        import struct

        offset = content.find(b"xl/worksheets/sheet1.xml")
        # ローカルヘッダ先頭 = offset - 30 - ファイル名長
        local_header = offset - 30 - len("xl/worksheets/sheet1.xml")
        # uncompressed size はローカルヘッダ +18 の 4 バイト
        struct.pack_into("<I", content, local_header + 18, 11 * 1024 * 1024)
        # セントラルディレクトリ側も書き換え
        cd_offset = struct.unpack_from("<I", content, local_header + 16)[0]
        struct.pack_into("<I", content, cd_offset + 24, 11 * 1024 * 1024)
        forged = bytes(content)
        with pytest.raises((ValueError, zipfile.BadZipFile)):
            _read_xlsx_matrix(forged)
        with pytest.raises(ValueError):
            _rust_read_xlsx(rust_core, forged)

    def test_formula_without_result_rejected_by_both(self, rust_core):
        # 標準の spreadsheetml 名前空間（Python 側パーサが認識する形式）
        sheet = (
            '<?xml version="1.0"?>'
            '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
            '<sheetData><row r="1"><c r="A1"><f>SUM(1,2)</f></c></row></sheetData>'
            "</worksheet>"
        )
        buffer = io.BytesIO()
        with zipfile.ZipFile(buffer, "w", zipfile.ZIP_DEFLATED) as archive:
            archive.writestr("xl/worksheets/sheet1.xml", sheet)
            archive.writestr("xl/workbook.xml", "<workbook/>")
        content = buffer.getvalue()
        with pytest.raises((ValueError, KeyError, zipfile.BadZipFile)):
            _read_xlsx_matrix(content)
        with pytest.raises(ValueError):
            _rust_read_xlsx(rust_core, content)


# ----------------------------------------------------------------------------
# 疎な列参照によるメモリ枯渇（OOM DoS）ガード（REL02 / REL02b）
# ----------------------------------------------------------------------------


def _xlsx_with_sheet_data(sheet_data: str) -> bytes:
    sheet = (
        '<?xml version="1.0"?>'
        '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
        f"<sheetData>{sheet_data}</sheetData></worksheet>"
    )
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w", zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("xl/worksheets/sheet1.xml", sheet)
        archive.writestr("xl/workbook.xml", "<workbook/>")
    return buffer.getvalue()


def _guard_cases() -> list[tuple[str, str, str]]:
    many_rows = "".join(f'<row r="{r}"><c r="XFD{r}"/></row>' for r in range(1, 201))
    return [
        ("sparse_huge_column", '<row r="1"><c r="ZZZZZZ1"/></row>', "列数が許容上限"),
        (
            "overflowing_column_name",
            f'<row r="1"><c r="{"A" * 40}1" t="inlineStr"><is><t>x</t></is></c></row>',
            "列数が許容上限",
        ),
        ("too_many_total_cells", many_rows, "セル数が許容上限"),
    ]


class TestXlsxSparseColumnGuard:
    """Python フォールバック（REL02b）が Rust と同じ上限・同じ文言で拒否することを検証する。"""

    @pytest.mark.parametrize(
        "name,sheet_data,message", _guard_cases(), ids=[c[0] for c in _guard_cases()]
    )
    def test_python_fallback_rejects(self, monkeypatch, name, sheet_data, message):
        import data_transfer_service

        # Rust を無効化して Python 実装そのものを通す
        monkeypatch.setattr(data_transfer_service, "_get_rust_core", lambda: None)
        content = _xlsx_with_sheet_data(sheet_data)
        with pytest.raises(ValueError, match=message):
            data_transfer_service._read_xlsx_matrix(content)

    @requires_rust
    @pytest.mark.parametrize(
        "name,sheet_data,message", _guard_cases(), ids=[c[0] for c in _guard_cases()]
    )
    def test_rust_rejects_with_same_message(self, rust_core, name, sheet_data, message):
        content = _xlsx_with_sheet_data(sheet_data)
        with pytest.raises(ValueError, match=message):
            _rust_read_xlsx(rust_core, content)

    def test_python_fallback_accepts_last_excel_column(self, monkeypatch):
        import data_transfer_service

        monkeypatch.setattr(data_transfer_service, "_get_rust_core", lambda: None)
        content = _xlsx_with_sheet_data(
            '<row r="1"><c r="XFD1" t="inlineStr"><is><t>end</t></is></c></row>'
        )
        rows = data_transfer_service._read_xlsx_matrix(content)
        assert len(rows[0]) == 16_384
        assert rows[0][-1] == "end"
