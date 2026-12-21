"""certification.rs の ninka 年齢バケット集計 と Python 側ロジックの等価テスト。

ninka_transfer_service._fiscal_age / _summarize_children の純粋ロジックと
Rust 側 certification_summarize_ninka_json を比較する。
"""

from __future__ import annotations

from datetime import date

import pytest

from rust_equivalence.conftest import skip_if_unavailable


def _py_fiscal_age(birth_date: date, fiscal_year: int) -> int:
    """ninka_transfer_service._fiscal_age の純粋再現。"""
    fiscal_start = date(fiscal_year, 4, 1)
    age = (
        fiscal_start.year
        - birth_date.year
        - ((fiscal_start.month, fiscal_start.day) < (birth_date.month, birth_date.day))
    )
    return min(5, max(0, age))


def _to_rust_child(
    child_id: int,
    birth_date: date,
    enrollment_date: date,
    withdrawal_date: date | None,
    classroom_id: int | None,
    status: str = "enrolled",
) -> dict:
    return {
        "birthDate": birth_date.isoformat(),
        "enrollmentDate": enrollment_date.isoformat(),
        "withdrawalDate": withdrawal_date.isoformat() if withdrawal_date else None,
        "classroomId": classroom_id,
        "status": status,
    }


def _py_summarize(children: list[dict], fiscal_year: int, as_of: date) -> dict:
    """ninka_transfer_service._summarize_children の純粋再現（DB非依存）。"""
    child_counts = {age: 0 for age in range(6)}
    classroom_ids = {age: set() for age in range(6)}

    for c in children:
        if c["status"] != "enrolled":
            continue
        enrollment = date.fromisoformat(c["enrollmentDate"])
        if enrollment > as_of:
            continue
        if c["withdrawalDate"]:
            withdrawal = date.fromisoformat(c["withdrawalDate"])
            if withdrawal <= as_of:
                continue
        birth = date.fromisoformat(c["birthDate"])
        age = _py_fiscal_age(birth, fiscal_year)
        child_counts[age] += 1
        if c["classroomId"] is not None:
            classroom_ids[age].add(c["classroomId"])

    buckets = [
        {
            "age": age,
            "childCount": child_counts[age],
            "classroomCount": len(classroom_ids[age]),
        }
        for age in sorted(child_counts)
    ]
    return {
        "fiscalYear": fiscal_year,
        "asOf": as_of.isoformat(),
        "totalChildren": sum(b["childCount"] for b in buckets),
        "totalClassrooms": sum(b["classroomCount"] for b in buckets),
        "buckets": buckets,
    }


@pytest.fixture(scope="module")
def core(rust_core):
    skip_if_unavailable(rust_core)
    return rust_core


def _call_rust(core, payload: dict) -> dict:
    import json

    raw = core.certification_summarize_ninka_json(json.dumps(payload))
    return json.loads(raw)


CASES = [
    (
        "empty_children",
        [],
        2026,
        date(2026, 6, 1),
    ),
    (
        "single_child_age_0",
        [
            _to_rust_child(1, date(2026, 4, 2), date(2026, 4, 1), None, 101),
        ],
        2026,
        date(2026, 6, 1),
    ),
    (
        "multiple_ages",
        [
            _to_rust_child(1, date(2022, 4, 2), date(2026, 4, 1), None, 101),  # age 4
            _to_rust_child(2, date(2023, 4, 2), date(2026, 4, 1), None, 101),  # age 3
            _to_rust_child(3, date(2024, 4, 2), date(2026, 4, 1), None, 102),  # age 2
            _to_rust_child(4, date(2025, 4, 2), date(2026, 4, 1), None, 102),  # age 1
            _to_rust_child(5, date(2026, 4, 2), date(2026, 4, 1), None, 103),  # age 0
        ],
        2026,
        date(2026, 6, 1),
    ),
    (
        "withdrawn_child_excluded",
        [
            _to_rust_child(
                1, date(2024, 4, 2), date(2026, 4, 1), date(2026, 5, 1), 101
            ),
            _to_rust_child(2, date(2024, 4, 2), date(2026, 4, 1), None, 101),
        ],
        2026,
        date(2026, 6, 1),
    ),
    (
        "not_enrolled_excluded",
        [
            _to_rust_child(
                1, date(2024, 4, 2), date(2026, 4, 1), None, 101, status="withdrawn"
            ),
            _to_rust_child(2, date(2024, 4, 2), date(2026, 4, 1), None, 101),
        ],
        2026,
        date(2026, 6, 1),
    ),
    (
        "classroom_count_distinct",
        [
            _to_rust_child(1, date(2024, 4, 2), date(2026, 4, 1), None, 101),
            _to_rust_child(2, date(2024, 4, 2), date(2026, 4, 1), None, 101),
            _to_rust_child(3, date(2024, 4, 2), date(2026, 4, 1), None, 102),
        ],
        2026,
        date(2026, 6, 1),
    ),
    (
        "enrollment_after_as_of_excluded",
        [
            _to_rust_child(1, date(2024, 4, 2), date(2026, 7, 1), None, 101),
        ],
        2026,
        date(2026, 6, 1),
    ),
    (
        "age_5_cap",
        [
            _to_rust_child(
                1, date(2020, 3, 31), date(2026, 4, 1), None, 101
            ),  # would be 6, capped at 5
        ],
        2026,
        date(2026, 6, 1),
    ),
    (
        "fiscal_year_boundary",
        [
            _to_rust_child(
                1, date(2021, 4, 1), date(2026, 4, 1), None, 101
            ),  # exactly age 5
            _to_rust_child(2, date(2021, 4, 2), date(2026, 4, 1), None, 101),  # age 4
        ],
        2026,
        date(2026, 6, 1),
    ),
]


@pytest.mark.parametrize(
    "case_name,children,fiscal_year,as_of", CASES, ids=[c[0] for c in CASES]
)
def test_summarize_ninka_age_buckets_matches_python(
    core, case_name, children, fiscal_year, as_of
):
    py = _py_summarize(children, fiscal_year, as_of)

    payload = {
        "children": [
            {
                "birthDate": c["birthDate"],
                "enrollmentDate": c["enrollmentDate"],
                "withdrawalDate": c["withdrawalDate"],
                "classroomId": c["classroomId"],
                "status": c["status"],
            }
            for c in children
        ],
        "fiscalYear": fiscal_year,
        "asOf": as_of.isoformat(),
    }
    rust = _call_rust(core, payload)

    assert rust["fiscal_year"] == py["fiscalYear"]
    assert rust["as_of"] == py["asOf"]
    assert rust["total_children"] == py["totalChildren"]
    assert rust["total_classrooms"] == py["totalClassrooms"]
    assert len(rust["buckets"]) == len(py["buckets"])
    for rb, pb in zip(rust["buckets"], py["buckets"]):
        assert rb["age"] == pb["age"]
        assert rb["child_count"] == pb["childCount"]
        assert rb["classroom_count"] == pb["classroomCount"]
