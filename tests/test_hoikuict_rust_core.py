from __future__ import annotations

import io
import time
import zipfile

import pytest

import extended_care_bands
import rust_core_bridge
import zengin_service


def test_hoikuict_core_is_available():
    assert rust_core_bridge.HOIKUICT_CORE_AVAILABLE is True


# ============================================================================
# 4. Zengin (全銀フォーマット)
# ============================================================================


def test_zengin_primitives_match_python_fallback(monkeypatch):
    # Rust 出力を取得
    r_n = zengin_service.format_n(123, 7)
    r_c = zengin_service.format_c("ﾀﾛｳ ﾔﾏﾀﾞ", 30)
    r_cust = zengin_service.create_customer_number("001", 42)
    r_rec = "1" + ("0" * 119)
    r_bytes = zengin_service.build_file_bytes([r_rec], "cp932", "CRLF")
    r_hash = zengin_service.calculate_content_hash(r_bytes)
    r_norm = zengin_service._normalize_result_records(r_bytes)

    # Python フォールバックと比較
    monkeypatch.setattr(zengin_service, "_get_rust_core", lambda: None)
    assert r_n == zengin_service.format_n(123, 7)
    assert r_c == zengin_service.format_c("ﾀﾛｳ ﾔﾏﾀﾞ", 30)
    assert r_cust == zengin_service.create_customer_number("001", 42)
    assert r_bytes == zengin_service.build_file_bytes([r_rec], "cp932", "CRLF")
    assert r_hash == zengin_service.calculate_content_hash(r_bytes)
    assert r_norm == zengin_service._normalize_result_records(r_bytes)


def test_zengin_error_cases_match_python(monkeypatch):
    for fn, args in [
        (zengin_service.format_n, ("abc", 5)),
        (zengin_service.format_n, ("123456", 5)),
        (zengin_service.format_c, ("漢字", 20)),
        (zengin_service.validate_record, ("short",)),
        (zengin_service.create_customer_number, ("12", 1)),
    ]:
        with pytest.raises(zengin_service.ZenginError):
            fn(*args)

    monkeypatch.setattr(zengin_service, "_get_rust_core", lambda: None)
    for fn, args in [
        (zengin_service.format_n, ("abc", 5)),
        (zengin_service.format_n, ("123456", 5)),
        (zengin_service.format_c, ("漢字", 20)),
        (zengin_service.validate_record, ("short",)),
        (zengin_service.create_customer_number, ("12", 1)),
    ]:
        with pytest.raises(zengin_service.ZenginError):
            fn(*args)


def test_zengin_build_file_benchmark(monkeypatch):
    records = [
        "2" + ("0" * 79) + "0000012345" + " " + ("0" * 20) + "0" + (" " * 8)
        for _ in range(500)
    ]
    t0 = time.perf_counter()
    rust_bytes = zengin_service.build_file_bytes(records, "cp932", "CRLF")
    rust_t = time.perf_counter() - t0

    monkeypatch.setattr(zengin_service, "_get_rust_core", lambda: None)
    t1 = time.perf_counter()
    py_bytes = zengin_service.build_file_bytes(records, "cp932", "CRLF")
    py_t = time.perf_counter() - t1

    assert rust_bytes == py_bytes
    print(
        f"\n[Benchmark Zengin 500 records] Rust: {rust_t:.4f}s vs Python: {py_t:.4f}s"
    )


# ============================================================================
# 5. Extended Care (延長保育料計算)
# ============================================================================


def _sample_plan():
    return {
        "name": "標準延長プラン",
        "from": "2026-04-01",
        "to": "2027-03-31",
        "normalStart": "08:30",
        "normalEnd": "16:30",
        "cap": "1000",
        "active": True,
        "morningEnabled": True,
        "morningGrace": "0",
        "morningBands": [
            {
                "start": "07:00",
                "end": "08:00",
                "mode": "flat",
                "unit": "1",
                "price": "300",
            },
            {
                "start": "08:00",
                "end": "08:30",
                "mode": "unit",
                "unit": "15",
                "price": "100",
            },
        ],
        "eveningEnabled": True,
        "eveningGrace": "5",
        "eveningBands": [
            {
                "start": "16:30",
                "end": "18:00",
                "mode": "unit",
                "unit": "30",
                "price": "200",
            },
            {
                "start": "18:00",
                "end": "19:30",
                "mode": "unit",
                "unit": "15",
                "price": "250",
            },
        ],
    }


def test_extended_care_matches_python_fallback(monkeypatch):
    plan = _sample_plan()
    rust_norm = extended_care_bands.normalize_plan(plan)
    rust_eval = extended_care_bands.evaluate_plan(plan, "2026-11-10", "07:40", "18:20")

    monkeypatch.setattr(extended_care_bands, "_get_rust_core", lambda: None)
    py_norm = extended_care_bands.normalize_plan(plan)
    py_eval = extended_care_bands.evaluate_plan(plan, "2026-11-10", "07:40", "18:20")

    assert rust_norm == py_norm
    assert rust_eval == py_eval


def test_extended_care_error_matches_python(monkeypatch):
    plan = _sample_plan()
    with pytest.raises(ValueError):
        extended_care_bands.evaluate_plan(plan, "2026-11-10", "18:00", "08:00")

    monkeypatch.setattr(extended_care_bands, "_get_rust_core", lambda: None)
    with pytest.raises(ValueError):
        extended_care_bands.evaluate_plan(plan, "2026-11-10", "18:00", "08:00")


# ============================================================================
# 2. Document Exports (一括ZIP出力)
# ============================================================================


def test_build_zip_archive_roundtrip_and_benchmark():
    core = rust_core_bridge.get_core()
    assert core is not None
    entries = [
        (f"2026-11_3歳児_クラス{i}_月案.pdf", (b"%PDF-1.4\n" + (b"ABCD" * 5000)))
        for i in range(20)
    ]

    t0 = time.perf_counter()
    rust_zip = core.build_zip_archive(entries)
    rust_t = time.perf_counter() - t0

    t1 = time.perf_counter()
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as zf:
        for name, data in entries:
            zf.writestr(name, data)
    py_zip = buf.getvalue()
    py_t = time.perf_counter() - t1

    with zipfile.ZipFile(io.BytesIO(rust_zip), "r") as zf:
        assert len(zf.namelist()) == 20
        for name, data in entries:
            assert zf.read(name) == data

    print(
        f"\n[Benchmark ZIP 20 PDFs] Rust: {rust_t:.4f}s vs Python: {py_t:.4f}s (rust={len(rust_zip)}B, py={len(py_zip)}B)"
    )


def test_monthly_pdf_rust_vs_reportlab_and_batch_benchmark(monkeypatch):
    import json

    from plan_docs.services import monthly_export
    from plan_docs.services.monthly_export_layout import FONT_PATH, make_layout

    context = {
        "target_month": "2026-11",
        "age": 3,
        "classroom_name": "さくら組",
        "owner_name": "架空 担任",
        "sheet": {
            "children": [
                {"ref": f"child:{i}", "name": f"園児 {i}", "age_months": 40 + i}
                for i in range(1, 6)
            ],
            "fields": {
                "common:goal": {
                    "body": "季節の自然に触れて遊ぶ。\n友達と協力して活動する。"
                },
                "common:home": {"body": "気温の変化に応じた衣服の調整をお願いする。"},
                "common:review": {"body": "戸外遊びを通じて体力が向上した。"},
                "child:1:play": {"body": "見立て遊びを楽しんでいる。"},
            },
        },
    }
    layout = make_layout(context)

    # 1. 単一 PDF 生成の正当性・サイズ・速度比較
    t0 = time.perf_counter()
    rust_pdf = monthly_export.pdf_bytes(layout, fixture=True)
    rust_t = time.perf_counter() - t0

    assert rust_pdf.startswith(b"%PDF-")
    assert b"/FontFile2" in rust_pdf
    assert b"/ToUnicode" in rust_pdf

    monkeypatch.setattr(monthly_export, "_get_rust_core", lambda: None)
    t1 = time.perf_counter()
    py_pdf = monthly_export.pdf_bytes(layout, fixture=False)
    py_t = time.perf_counter() - t1

    assert py_pdf.startswith(b"%PDF-")
    print(
        f"\n[Benchmark Single PDF] Rust: {rust_t:.4f}s ({len(rust_pdf)}B) "
        f"vs ReportLab: {py_t:.4f}s ({len(py_pdf)}B) -> {py_t / max(rust_t, 1e-6):.1f}x faster"
    )

    # 2. 10クラス一括 PDF + ZIP 生成ベンチマーク (rayon 並列 vs 直列 ReportLab + ZipFile)
    core = rust_core_bridge.get_core()
    assert core is not None
    items = [
        {"filename": f"2026-11_3歳児_クラス{i}_月案.pdf", "layout": layout}
        for i in range(10)
    ]
    items_json = json.dumps(items, ensure_ascii=False)

    t2 = time.perf_counter()
    rust_batch_zip = core.render_monthly_batch_zip(items_json, str(FONT_PATH), False)
    rust_batch_t = time.perf_counter() - t2

    t3 = time.perf_counter()
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as zf:
        for it in items:
            zf.writestr(
                it["filename"], monthly_export.pdf_bytes(it["layout"], fixture=False)
            )
    py_batch_zip = buf.getvalue()
    py_batch_t = time.perf_counter() - t3

    with zipfile.ZipFile(io.BytesIO(rust_batch_zip), "r") as zf:
        assert len(zf.namelist()) == 10
        first_pdf = zf.read(items[0]["filename"])
        assert first_pdf.startswith(b"%PDF-")
        assert b"/FontFile2" in first_pdf

    print(
        f"[Benchmark Batch 10x PDF+ZIP] Rust(rayon): {rust_batch_t:.4f}s ({len(rust_batch_zip)}B) "
        f"vs Python(ReportLab+ZipFile): {py_batch_t:.4f}s ({len(py_batch_zip)}B) "
        f"-> {py_batch_t / max(rust_batch_t, 1e-6):.1f}x faster"
    )
