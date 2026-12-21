"""institutional_record_service の Python vs Rust 等価テスト。"""

from __future__ import annotations

import json

import pytest


@pytest.fixture(scope="module")
def core(rust_core):
    return rust_core


def _python_clean_required(value: str, *, field_label: str, max_length: int) -> str:
    cleaned = (value or "").strip()
    if not cleaned:
        raise ValueError(f"{field_label}を入力してください")
    if len(cleaned) > max_length:
        raise ValueError(f"{field_label}は{max_length}文字以内で入力してください")
    return cleaned


def _python_clean_optional(value: str | None, *, field_label: str, max_length: int):
    cleaned = (value or "").strip()
    if not cleaned:
        return None
    if len(cleaned) > max_length:
        raise ValueError(f"{field_label}は{max_length}文字以内で入力してください")
    return cleaned


def _python_fiscal_year_for_date_iso(date_iso: str) -> int:
    year = int(date_iso[0:4])
    month = int(date_iso[5:7])
    return year if month >= 4 else year - 1


# ---- fiscal_year ----


@pytest.mark.parametrize(
    "date_iso",
    [
        "2026-04-01",
        "2026-12-31",
        "2026-04-15",
        "2027-01-01",
        "2027-03-31",
        "2025-03-01",
    ],
)
def test_fiscal_year_for_date_iso(core, date_iso):
    expected = _python_fiscal_year_for_date_iso(date_iso)
    result = json.loads(
        core.plandocs_institutional_fiscal_year_json(json.dumps({"date_iso": date_iso}))
    )
    assert result["fiscal_year"] == expected


def test_fiscal_year_for_date_iso_invalid(core):
    with pytest.raises(ValueError, match="VALIDATION:"):
        core.plandocs_institutional_fiscal_year_json(
            json.dumps({"date_iso": "not-a-date"})
        )


# ---- clean_required ----


@pytest.mark.parametrize(
    "value,field_label,max_length",
    [
        ("  hello  ", "タイトル", 100),
        ("あいうえお", "背景", 10000),
        ("x" * 200, "目的", 4000),
    ],
)
def test_clean_required_valid(core, value, field_label, max_length):
    expected = _python_clean_required(
        value, field_label=field_label, max_length=max_length
    )
    result = core.plandocs_institutional_clean_required(value, field_label, max_length)
    assert result == expected


def test_clean_required_empty(core):
    with pytest.raises(ValueError, match="を入力してください"):
        core.plandocs_institutional_clean_required("   ", "タイトル", 100)


def test_clean_required_too_long(core):
    with pytest.raises(ValueError, match="文字以内"):
        core.plandocs_institutional_clean_required("a" * 201, "タイトル", 200)


# ---- clean_optional ----


@pytest.mark.parametrize(
    "value,field_label,max_length,expected",
    [
        ("  world  ", "背景", 10000, "world"),
        (None, "背景", 10000, None),
        ("   ", "背景", 10000, None),
        ("", "背景", 10000, None),
        ("x" * 100, "コメント", 2000, "x" * 100),
    ],
)
def test_clean_optional(core, value, field_label, max_length, expected):
    py_expected = _python_clean_optional(
        value, field_label=field_label, max_length=max_length
    )
    result = core.plandocs_institutional_clean_optional(
        value or "", field_label, max_length
    )
    assert result == py_expected


def test_clean_optional_too_long(core):
    with pytest.raises(ValueError, match="文字以内"):
        core.plandocs_institutional_clean_optional("a" * 201, "コメント", 200)


# ---- validate_record_fields ----


def test_validate_record_fields_valid(core):
    payload = {
        "title": "テスト記録",
        "origin": "safety_incident",
        "background": "背景テキスト",
        "purpose": "目的テキスト",
        "revisit_condition": None,
        "fiscal_year": 2026,
    }
    expected = _python_clean_required(
        payload["title"], field_label="タイトル", max_length=200
    )
    result = json.loads(
        core.plandocs_institutional_validate_record_fields(json.dumps(payload))
    )
    assert result["title"] == expected
    assert result["fiscal_year"] == 2026


def test_validate_record_fields_retrospective_without_fiscal_year(core):
    payload = {
        "title": "テスト",
        "origin": "retrospective",
        "background": "背景",
        "purpose": "目的",
        "revisit_condition": None,
        "fiscal_year": None,
    }
    with pytest.raises(ValueError, match="対象年度"):
        core.plandocs_institutional_validate_record_fields(json.dumps(payload))


def test_validate_record_fields_fiscal_year_out_of_range(core):
    payload = {
        "title": "テスト",
        "origin": "safety_incident",
        "background": "背景",
        "purpose": "目的",
        "revisit_condition": None,
        "fiscal_year": 1899,
    }
    with pytest.raises(ValueError, match="1900"):
        core.plandocs_institutional_validate_record_fields(json.dumps(payload))


def test_service_falls_back_to_python_when_rust_returns_unparsable_json(
    core, monkeypatch
):
    """Rust の戻り値が壊れていても、内部エラー文を 400 として返さず Python 実装に戻る（REL07）。"""
    import institutional_record_service as svc
    from models import InstitutionalRecordOrigin

    class _BrokenCore:
        def plandocs_institutional_validate_record_fields(self, _payload):
            return "これは JSON ではありません"

    monkeypatch.setattr(svc, "_get_rust_core", lambda: _BrokenCore())
    # _clean_required / _clean_optional も同じ壊れた core を見るが、hasattr で Python 側にフォールバックする
    got = svc._validate_record_fields(
        title=" タイトル ",
        origin=InstitutionalRecordOrigin.retrospective,
        background="背景",
        purpose="目的",
        revisit_condition=None,
        fiscal_year=2026,
    )
    assert got["title"] == "タイトル"
    assert got["fiscal_year"] == 2026


def test_service_business_error_is_http_400_and_internal_error_is_not(
    core, monkeypatch
):
    from fastapi import HTTPException

    import institutional_record_service as svc
    from models import InstitutionalRecordOrigin

    with pytest.raises(HTTPException) as excinfo:
        svc._validate_record_fields(
            title="",
            origin=InstitutionalRecordOrigin.retrospective,
            background="背景",
            purpose="目的",
            revisit_condition=None,
            fiscal_year=2026,
        )
    assert excinfo.value.status_code == 400
    assert "タイトルを入力してください" in excinfo.value.detail
    assert "VALIDATION:" not in excinfo.value.detail
