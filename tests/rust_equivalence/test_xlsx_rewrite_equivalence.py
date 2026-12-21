"""tabular_rewrite_xlsx_cells（Rust）と ninka_transfer_service._rewrite_xlsx（Python）の等価テスト（Phase R5: R5-24）。"""

from __future__ import annotations

import io
import json
import sys
import zipfile
from pathlib import Path
from xml.etree import ElementTree as ET

import pytest

OPENICT_ROOT = Path(__file__).resolve().parents[2]
if str(OPENICT_ROOT) not in sys.path:
    sys.path.insert(0, str(OPENICT_ROOT))

import ninka_transfer_service  # noqa: E402
from ninka_transfer_service import SPREADSHEET_NS, _rewrite_xlsx  # noqa: E402

try:  # pragma: no cover - 環境依存
    import hoikuict_core  # type: ignore

    HAS_RUST = hasattr(hoikuict_core, "tabular_rewrite_xlsx_cells")
except ImportError:  # pragma: no cover
    hoikuict_core = None  # type: ignore
    HAS_RUST = False

requires_rust = pytest.mark.skipif(
    not HAS_RUST,
    reason="hoikuict_core (Rust) に tabular_rewrite_xlsx_cells がありません",
)


def _build_multi_sheet_template() -> bytes:
    content_types = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>'
        '<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>'
        '<Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>'
        "</Types>"
    )
    rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>'
        "</Relationships>"
    )
    workbook = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">'
        "<sheets>"
        '<sheet name="施設情報" sheetId="1" r:id="rId1"/>'
        '<sheet name="シート４" sheetId="2" r:id="rId2"/>'
        "</sheets></workbook>"
    )
    wb_rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>'
        '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>'
        "</Relationships>"
    )
    sheet1 = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
        "<sheetData>"
        '<row r="2"><c r="C2" s="5" t="inlineStr"><is><t>old</t></is></c></row>'
        "</sheetData></worksheet>"
    )
    sheet2 = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
        "<sheetData>"
        '<row r="25"><c r="H25" s="12"><v>0</v></c></row>'
        '<row r="37"><c r="H37"><f>SUM(H25:H35)</f><v>0</v></c></row>'
        "</sheetData></worksheet>"
    )
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("[Content_Types].xml", content_types)
        zf.writestr("_rels/.rels", rels)
        zf.writestr("xl/workbook.xml", workbook)
        zf.writestr("xl/_rels/workbook.xml.rels", wb_rels)
        zf.writestr("xl/worksheets/sheet1.xml", sheet1)
        zf.writestr("xl/worksheets/sheet2.xml", sheet2)
    return buf.getvalue()


def _extract_cell_snapshot(
    xlsx_bytes: bytes, sheet_path: str
) -> dict[str, tuple[str | None, str | None, str | None]]:
    """Return {cell_ref: (style_s, formula_text, value_or_inline_text)}."""
    with zipfile.ZipFile(io.BytesIO(xlsx_bytes), "r") as zf:
        root = ET.fromstring(zf.read(sheet_path))
    ns = {"m": SPREADSHEET_NS}
    out: dict[str, tuple[str | None, str | None, str | None]] = {}
    for cell in root.findall(".//m:sheetData/m:row/m:c", ns):
        ref = cell.attrib.get("r", "")
        style = cell.attrib.get("s")
        f_node = cell.find("m:f", ns)
        v_node = cell.find("m:v", ns)
        is_node = cell.find("m:is/m:t", ns)
        val = (
            is_node.text
            if is_node is not None
            else (v_node.text if v_node is not None else None)
        )
        out[ref] = (style, f_node.text if f_node is not None else None, val)
    return out


def _python_rewrite_xlsx(
    template_bytes: bytes, updates: dict[str, dict[str, object]]
) -> bytes:
    orig = ninka_transfer_service._get_rust_core
    ninka_transfer_service._get_rust_core = lambda: None
    try:
        return _rewrite_xlsx(template_bytes, updates)
    finally:
        ninka_transfer_service._get_rust_core = orig


@requires_rust
class TestXlsxRewriteEquivalence:
    def test_multi_sheet_rewrite_preserves_style_and_formula(self, rust_core):
        template = _build_multi_sheet_template()
        updates = {
            "施設情報": {"C2": "2026-12-19 13:00:00", "D2": 2026},
            "シート４": {"H25": 12, "L25": 12, "H37": 12},
        }
        py_bytes = _python_rewrite_xlsx(template, updates)
        rs_bytes = bytes(
            rust_core.tabular_rewrite_xlsx_cells(
                template, json.dumps(updates, ensure_ascii=False)
            )
        )

        assert _extract_cell_snapshot(
            py_bytes, "xl/worksheets/sheet1.xml"
        ) == _extract_cell_snapshot(rs_bytes, "xl/worksheets/sheet1.xml")
        assert _extract_cell_snapshot(
            py_bytes, "xl/worksheets/sheet2.xml"
        ) == _extract_cell_snapshot(rs_bytes, "xl/worksheets/sheet2.xml")

        s1 = _extract_cell_snapshot(rs_bytes, "xl/worksheets/sheet1.xml")
        assert s1["C2"] == ("5", None, "2026-12-19 13:00:00")
        assert s1["D2"] == (None, None, "2026")

        s2 = _extract_cell_snapshot(rs_bytes, "xl/worksheets/sheet2.xml")
        assert s2["H25"] == ("12", None, "12")
        assert s2["H37"] == (None, "SUM(H25:H35)", "12")

    def test_missing_sheet_raises_value_error_in_both(self, rust_core):
        template = _build_multi_sheet_template()
        updates = {"存在しないシート": {"A1": "x"}}
        with pytest.raises(ValueError):
            _python_rewrite_xlsx(template, updates)
        with pytest.raises(ValueError):
            rust_core.tabular_rewrite_xlsx_cells(
                template, json.dumps(updates, ensure_ascii=False)
            )
