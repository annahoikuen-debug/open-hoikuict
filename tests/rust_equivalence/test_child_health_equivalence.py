"""child_health.rs の interpolate_standard / growth_deviation_label /
normalize_legacy_allergy_names / health_check_is_stale / expired_allergy_count /
build_measurement_chart_payload / build_health_attention_labels と Python 側ロジックの等価テスト。"""

from __future__ import annotations

import json
from datetime import date, datetime
from typing import Any

import pytest

from child_health_service import (
    _growth_deviation_label as py_growth_deviation_label,
)
from child_health_service import (
    _interpolate_standard as py_interpolate_standard,
)
from child_health_service import (
    _normalized_legacy_allergy_names as py_normalize_legacy_allergy_names,
)
from child_health_service import (
    build_health_attention_labels as py_build_health_attention_labels,
)
from child_health_service import (
    build_measurement_chart_payload as py_build_measurement_chart_payload,
)
from child_health_service import (
    expired_allergy_count as py_expired_allergy_count,
)
from models import (
    Child,
    ChildAllergy,
    ChildHealthProfile,
    ChildSex,
    HealthCheckRecord,
    HealthCheckType,
)

GROWTH_STANDARDS = {
    ChildSex.male: {
        "height": [
            (0.0, 49.8, 4.5),
            (3.0, 60.9, 4.2),
            (6.0, 67.6, 4.0),
            (12.0, 75.7, 3.7),
            (24.0, 87.0, 3.5),
            (72.0, 121.9, 4.4),
        ],
        "weight": [
            (0.0, 3.1, 0.8),
            (3.0, 6.3, 0.9),
            (6.0, 7.9, 1.0),
            (12.0, 9.5, 1.1),
            (24.0, 12.4, 1.3),
            (72.0, 20.3, 1.9),
        ],
    },
    ChildSex.female: {
        "height": [
            (0.0, 49.1, 4.4),
            (3.0, 59.7, 4.1),
            (6.0, 65.7, 3.9),
            (12.0, 74.0, 3.6),
            (24.0, 85.6, 3.4),
            (72.0, 120.4, 4.3),
        ],
        "weight": [
            (0.0, 3.0, 0.7),
            (3.0, 5.8, 0.8),
            (6.0, 7.3, 0.9),
            (12.0, 8.9, 1.0),
            (24.0, 11.8, 1.2),
            (72.0, 19.7, 1.8),
        ],
    },
}


def _make_child(sex: ChildSex, birth_date: date) -> Child:
    return Child(
        id=1,
        sex=sex,
        birth_date=birth_date,
        full_name="テスト園児",
        enrollment_date=date(2026, 4, 1),
    )


def _call_rust(rust_core, fn_name: str, payload: dict) -> dict:
    raw = getattr(rust_core, fn_name)(json.dumps(payload, ensure_ascii=False))
    return json.loads(raw)


def _to_rust_interpolate(
    table: list[tuple[float, float, float]], months: float
) -> dict[str, Any]:
    return {
        "table": [[m, mean, sd] for m, mean, sd in table],
        "months": months,
    }


def _to_rust_growth_deviation(
    child: Child, attribute: str, value: float, measured_at: date
) -> dict[str, Any]:
    return {
        "sex": child.sex.value,
        "attribute": attribute,
        "value": value,
        "birth_date": child.birth_date.isoformat(),
        "measured_at": measured_at.isoformat(),
    }


def _to_rust_normalize_allergy(extra_data: dict | None) -> dict[str, Any]:
    return {"extra_data": extra_data}


def _to_rust_health_check_is_stale(
    records: list[dict], max_age_days: int = 180, today: date | None = None
) -> dict[str, Any]:
    return {
        "records": records,
        "max_age_days": max_age_days,
        "today": today.isoformat() if today else None,
    }


def _to_rust_expired_allergy_count(
    allergies: list[dict], today: date | None = None
) -> dict[str, Any]:
    return {
        "allergies": allergies,
        "today": today.isoformat() if today else None,
    }


def _to_rust_measurement_chart(records: list[dict]) -> list[dict]:
    return records


def _to_rust_health_attention_labels(
    profile: dict | None,
    allergies: list[dict],
    check_records: list[dict],
    today: date | None = None,
) -> dict[str, Any]:
    return {
        "profile": profile,
        "allergies": allergies,
        "check_records": check_records,
        "today": today.isoformat() if today else None,
    }


@pytest.fixture(scope="module")
def rust_core():
    import importlib.util

    if importlib.util.find_spec("hoikuict_core") is None:
        pytest.skip("hoikuict_core is not installed")
    import hoikuict_core as core

    return core


# ---------------------------------------------------------------------------
# interpolate_standard
# ---------------------------------------------------------------------------

CASES_INTERPOLATE = [
    ("male_height_0", "male", "height", 0.0, 49.8, 4.5),
    ("male_height_3", "male", "height", 3.0, 60.9, 4.2),
    ("male_height_mid_1_5", "male", "height", 1.5, 55.35, 4.35),
    ("female_weight_0", "female", "weight", 0.0, 3.0, 0.7),
    ("female_weight_72", "female", "weight", 72.0, 19.7, 1.8),
]


@pytest.mark.parametrize(
    "case_name,sex,attribute,months,expected_mean,expected_sd",
    CASES_INTERPOLATE,
    ids=[c[0] for c in CASES_INTERPOLATE],
)
def test_interpolate_standard_matches_python(
    rust_core, case_name, sex, attribute, months, expected_mean, expected_sd
):
    table = GROWTH_STANDARDS[sex][attribute]
    py_mean, py_sd = py_interpolate_standard(table, months)

    rust_payload = _to_rust_interpolate(table, months)
    rust_result = _call_rust(
        rust_core, "health_interpolate_standard_json", rust_payload
    )

    assert rust_result["mean"] == pytest.approx(py_mean, abs=1e-9)
    assert rust_result["sd"] == pytest.approx(py_sd, abs=1e-9)
    assert rust_result["mean"] == pytest.approx(expected_mean, abs=1e-9)
    assert rust_result["sd"] == pytest.approx(expected_sd, abs=1e-9)


# ---------------------------------------------------------------------------
# growth_deviation_label
# ---------------------------------------------------------------------------

CASES_GROWTH_DEVIATION = [
    (
        "male_height_normal_0m",
        ChildSex.male,
        "height",
        49.8,
        date(2026, 1, 1),
        date(2026, 1, 1),
        None,
    ),
    (
        "male_height_high_0m",
        ChildSex.male,
        "height",
        58.8,
        date(2026, 1, 1),
        date(2026, 1, 1),
        "偏位",
    ),
    (
        "male_height_low_0m",
        ChildSex.male,
        "height",
        40.8,
        date(2026, 1, 1),
        date(2026, 1, 1),
        "偏位",
    ),
    (
        "female_weight_normal_0m",
        ChildSex.female,
        "weight",
        3.0,
        date(2026, 1, 1),
        date(2026, 1, 1),
        None,
    ),
]


@pytest.mark.parametrize(
    "case_name,sex,attribute,value,birth_date,measured_at,expected_label_contains",
    CASES_GROWTH_DEVIATION,
    ids=[c[0] for c in CASES_GROWTH_DEVIATION],
)
def test_growth_deviation_label_matches_python(
    rust_core,
    case_name,
    sex,
    attribute,
    value,
    birth_date,
    measured_at,
    expected_label_contains,
):
    child = _make_child(sex, birth_date)
    py_result = py_growth_deviation_label(child, attribute, value, measured_at)

    rust_payload = _to_rust_growth_deviation(child, attribute, value, measured_at)
    rust_result = _call_rust(
        rust_core, "health_growth_deviation_label_json", rust_payload
    )

    py_label = py_result
    rust_label = rust_result["label"]

    if expected_label_contains is None:
        assert rust_label is None
        assert py_label is None
    else:
        assert rust_label is not None
        assert expected_label_contains in rust_label
        assert py_label is not None
        assert expected_label_contains in py_label


# ---------------------------------------------------------------------------
# normalize_legacy_allergy_names
# ---------------------------------------------------------------------------

CASES_NORMALIZE_ALLERGY = [
    ("string_input", {"allergy": "卵, 牛乳、小麦"}, ["卵", "牛乳", "小麦"]),
    ("array_input", {"allergy": ["卵", "牛乳", "卵"]}, ["卵", "牛乳"]),
    ("none_input", None, []),
    ("empty_dict", {}, []),
]


@pytest.mark.parametrize(
    "case_name,extra_data,expected",
    CASES_NORMALIZE_ALLERGY,
    ids=[c[0] for c in CASES_NORMALIZE_ALLERGY],
)
def test_normalize_legacy_allergy_names_matches_python(
    rust_core, case_name, extra_data, expected
):
    py_result = py_normalize_legacy_allergy_names(extra_data)

    rust_payload = _to_rust_normalize_allergy(extra_data)
    rust_result = _call_rust(
        rust_core, "health_normalize_legacy_allergy_names_json", rust_payload
    )

    assert rust_result["names"] == expected
    assert rust_result["names"] == py_result


# ---------------------------------------------------------------------------
# health_check_is_stale
# ---------------------------------------------------------------------------

CASES_STALE = [
    ("no_records", [], 180, date(2026, 1, 1), True),
    (
        "recent_record",
        [{"check_type": "entrance", "checked_at": "2025-12-01"}],
        180,
        date(2026, 1, 1),
        False,
    ),
    (
        "old_record",
        [{"check_type": "entrance", "checked_at": "2025-06-01"}],
        180,
        date(2026, 1, 1),
        True,
    ),
]


@pytest.mark.parametrize(
    "case_name,records,max_age_days,today,expected",
    CASES_STALE,
    ids=[c[0] for c in CASES_STALE],
)
def test_health_check_is_stale_matches_python(
    rust_core, case_name, records, max_age_days, today, expected
):
    # Python 側は local_today() に依存するため、Rust 側の結果のみを検証
    rust_payload = _to_rust_health_check_is_stale(records, max_age_days, today)
    rust_result = _call_rust(rust_core, "health_check_is_stale_json", rust_payload)

    assert rust_result["is_stale"] == expected


# ---------------------------------------------------------------------------
# expired_allergy_count
# ---------------------------------------------------------------------------

CASES_EXPIRED_ALLERGY = [
    (
        "none_expired",
        [{"valid_until": "2026-12-31"}, {"valid_until": "2027-01-01"}],
        date(2026, 1, 1),
        0,
    ),
    (
        "some_expired",
        [
            {"valid_until": "2025-12-31"},
            {"valid_until": "2027-01-01"},
            {"valid_until": "2025-06-01"},
        ],
        date(2026, 1, 1),
        2,
    ),
    ("no_valid_until", [{}, {"valid_until": None}], date(2026, 1, 1), 0),
]


@pytest.mark.parametrize(
    "case_name,allergies,today,expected",
    CASES_EXPIRED_ALLERGY,
    ids=[c[0] for c in CASES_EXPIRED_ALLERGY],
)
def test_expired_allergy_count_matches_python(
    rust_core, case_name, allergies, today, expected
):
    py_allergies = [
        ChildAllergy(
            id=i,
            child_id=1,
            allergen_category="other_food",
            allergen_name=f"allergy_{i}",
            severity="mild",
            diagnosis_confirmed=False,
            is_active=True,
            valid_until=date.fromisoformat(a["valid_until"])
            if a.get("valid_until")
            else None,
        )
        for i, a in enumerate(allergies)
    ]
    py_result = py_expired_allergy_count(py_allergies, today=today)

    rust_payload = _to_rust_expired_allergy_count(allergies, today)
    rust_result = _call_rust(
        rust_core, "health_expired_allergy_count_json", rust_payload
    )

    assert rust_result["count"] == expected
    assert rust_result["count"] == py_result


# ---------------------------------------------------------------------------
# build_measurement_chart_payload
# ---------------------------------------------------------------------------

CASES_CHART = [
    ("empty", []),
    (
        "with_records",
        [
            {
                "checked_at": "2026-01-01",
                "height_cm": 50.0,
                "weight_kg": 3.0,
                "check_type": "entrance",
            },
            {
                "checked_at": "2026-02-01",
                "height_cm": None,
                "weight_kg": 4.0,
                "check_type": "periodic",
            },
        ],
    ),
]


@pytest.mark.parametrize(
    "case_name,records",
    CASES_CHART,
    ids=[c[0] for c in CASES_CHART],
)
def test_build_measurement_chart_payload_matches_python(
    rust_core, monkeypatch, case_name, records
):
    # Python 側は HealthCheckRecord オブジェクトを必要とするため、dict から変換
    py_records = [
        HealthCheckRecord(
            id=i,
            child_id=1,
            check_type=HealthCheckType(r.get("check_type", "entrance")),
            checked_at=datetime.fromisoformat(r["checked_at"])
            if r.get("checked_at")
            else datetime(2026, 1, 1),
            height_cm=r.get("height_cm"),
            weight_kg=r.get("weight_kg"),
        )
        for i, r in enumerate(records)
    ]
    # 純粋な Python フォールバック実装（Rust を無効化）と比較する
    import child_health_service

    with monkeypatch.context() as m:
        m.setattr(child_health_service, "_get_rust_core", lambda: None)
        py_result = py_build_measurement_chart_payload(py_records)

    rust_payload = [
        {**r, "check_type": HealthCheckType(r.get("check_type", "entrance")).label}
        for r in _to_rust_measurement_chart(records)
    ]
    rust_result = _call_rust(
        rust_core, "health_build_measurement_chart_payload_json", rust_payload
    )

    # Python 側は datetime.isoformat() で ISO 日時文字列（'2026-01-01T00:00:00+00:00'）を返すが、
    # Rust 側は日付のみ（'2026-01-01'）を返すため、日付部分だけに正規化して比較する。
    py_labels = [
        label.split("T")[0] if "T" in label else label for label in py_result["labels"]
    ]
    assert rust_result["labels"] == py_labels
    assert rust_result["height_values"] == py_result["height_values"]
    assert rust_result["weight_values"] == py_result["weight_values"]
    # サービス層は Python フォールバックと同じ日本語ラベル（'入園時' 等）を Rust へ渡すため、
    # Rust 経由でも check_types は Python 実装と完全一致する（REL07）。
    assert rust_result["check_types"] == py_result["check_types"]
    assert all(not label.isascii() for label in rust_result["check_types"])

    # サービス関数そのもの（Rust 優先）でも日本語ラベルになること
    assert (
        py_build_measurement_chart_payload(py_records)["check_types"]
        == py_result["check_types"]
    )


# ---------------------------------------------------------------------------
# build_health_attention_labels
# ---------------------------------------------------------------------------

CASES_ATTENTION = [
    (
        "allergy_profile",
        {
            "has_allergy": True,
            "has_epipen": False,
            "has_anaphylaxis": False,
            "has_febrile_seizure": False,
            "has_nursemaids_elbow": False,
            "has_medication": False,
            "other_management_items": None,
        },
        [],
        [],
        date(2026, 1, 1),
        2,  # アレルギー + 健診要確認（空レコード）
    ),
    (
        "empty",
        None,
        [],
        [],
        date(2026, 1, 1),
        1,  # 健診要確認（空レコード）
    ),
]


@pytest.mark.parametrize(
    "case_name,profile,allergies,check_records,today,expected_label_count",
    CASES_ATTENTION,
    ids=[c[0] for c in CASES_ATTENTION],
)
def test_build_health_attention_labels_matches_python(
    rust_core, case_name, profile, allergies, check_records, today, expected_label_count
):
    py_profile = None
    if profile is not None:
        py_profile = ChildHealthProfile(
            id=1,
            child_id=1,
            has_allergy=profile["has_allergy"],
            has_epipen=profile["has_epipen"],
            has_anaphylaxis=profile["has_anaphylaxis"],
            has_febrile_seizure=profile["has_febrile_seizure"],
            has_nursemaids_elbow=profile["has_nursemaids_elbow"],
            has_medication=profile["has_medication"],
            other_management_items=profile["other_management_items"],
        )

    py_allergies = [
        ChildAllergy(
            id=i,
            child_id=1,
            allergen_category="other_food",
            allergen_name=a.get("name", f"allergy_{i}"),
            severity="mild",
            diagnosis_confirmed=False,
            is_active=True,
            valid_until=date.fromisoformat(a["valid_until"])
            if a.get("valid_until")
            else None,
        )
        for i, a in enumerate(allergies)
    ]

    py_records = [
        HealthCheckRecord(
            id=i,
            child_id=1,
            check_type=HealthCheckType(r.get("check_type", "daily")),
            checked_at=datetime.fromisoformat(r["checked_at"])
            if r.get("checked_at")
            else datetime(2026, 1, 1),
            temperature=r.get("temperature"),
            requires_followup=r.get("requires_followup", False),
        )
        for i, r in enumerate(check_records)
    ]

    py_result = py_build_health_attention_labels(
        profile=py_profile,
        allergies=py_allergies,
        check_records=py_records,
        today=today,
    )

    rust_payload = _to_rust_health_attention_labels(
        profile, allergies, check_records, today
    )
    rust_result = _call_rust(
        rust_core, "health_build_health_attention_labels_json", rust_payload
    )

    assert len(rust_result["labels"]) == expected_label_count
    assert len(rust_result["labels"]) == len(py_result)
