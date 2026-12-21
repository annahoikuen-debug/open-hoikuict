from __future__ import annotations

import sys
from pathlib import Path

import nushift_core as _nushift_core
import pytest

RUST_RNR_AVAILABLE = hasattr(_nushift_core, "ruin_and_recreate_json")

NUSHIFT_VENDOR = Path(__file__).resolve().parent.parent / "vendor" / "nushift"
if str(NUSHIFT_VENDOR) not in sys.path:
    sys.path.insert(0, str(NUSHIFT_VENDOR))

from shiftai import rust_bridge, statutory_rules


def test_rust_core_is_available():
    assert rust_bridge.RUST_CORE_AVAILABLE is True


@pytest.mark.skipif(
    not RUST_RNR_AVAILABLE, reason="nushift_core wheel lacks ruin_and_recreate_json"
)
@pytest.mark.parametrize(
    "work_minutes",
    [0, 180, 360, 361, 480, 481, 600],
)
def test_required_break_minutes_matches_python(work_minutes: int):
    assert rust_bridge.required_break_minutes(
        work_minutes
    ) == statutory_rules.required_break_minutes(work_minutes)


@pytest.mark.parametrize(
    "payload",
    [
        {
            "staff_id": "s1",
            "work_minutes": 480,
            "break_minutes": 45,
            "daily_hours": 8.0,
            "overtime_allowed": False,
            "has_36_agreement": False,
            "consecutive_work_days": 3,
            "max_consecutive_days": 5,
        },
        {
            "staff_id": "s2",
            "work_minutes": 500,
            "break_minutes": 45,
            "daily_hours": 8.0,
            "overtime_allowed": True,
            "has_36_agreement": True,
            "consecutive_work_days": 6,
            "max_consecutive_days": 5,
        },
        {
            "staff_id": "s3",
            "work_minutes": 500,
            "break_minutes": 60,
            "daily_hours": 8.0,
            "overtime_allowed": False,
            "has_36_agreement": True,
            "consecutive_work_days": 2,
            "max_consecutive_days": 5,
        },
    ],
)
def test_validate_staff_day_matches_python_fallback(payload: dict, monkeypatch):
    rust_out = rust_bridge.validate_staff_day(payload)
    monkeypatch.setattr(rust_bridge, "_rust_core", None)
    py_out = rust_bridge.validate_staff_day(payload)
    assert rust_out == py_out


@pytest.mark.skip(
    reason="Rust core LAHC integration not yet wired into shiftai.local_search (upstream task in E:\\nushift)"
)
def test_ruin_and_recreate_rust_vs_python_and_speed(monkeypatch):
    import time
    from datetime import date
    from datetime import time as dt_time

    from shiftai import local_search
    from shiftai.domain import (
        AgeClass,
        CellState,
        Contract,
        EmploymentType,
        FacilitySettings,
        Requirement,
        RequirementTable,
        Role,
        ShiftDay,
        Slot,
        SolveResult,
        SolveStatus,
        StaffMember,
    )

    slots = [Slot(start=dt_time(h, 0), end=dt_time(h + 1, 0)) for h in range(8, 18)]
    days = [date(2026, 11, d) for d in range(2, 9)]  # 7 days
    rows = {
        d: [
            Requirement(
                day=d,
                slot=sl,
                age_class=AgeClass.AGE_3,
                child_count=10,
                needed_staff=2,
                needed_qualified=1,
                is_binding=True,
            )
            for sl in slots
        ]
        for d in days
    }
    req = RequirementTable(
        day_open=dt_time(8, 0),
        day_close=dt_time(18, 0),
        granularity_min=60,
        slots=tuple(slots),
        rows=rows,
    )

    staff = [
        StaffMember(
            staff_id=f"s{i}",
            name=f"職員{i}",
            roles=(Role.HOIKUSHI,),
            contract=Contract(
                employment_type=EmploymentType.SEI, daily_hours=8.0, weekly_hours=40.0
            ),
        )
        for i in range(4)
    ]

    # 初期解は全員 OFF（ハード制約違反あり）からスタート
    shift_days = [
        ShiftDay(
            day=d,
            assignments={
                sm.staff_id: {sl.label: CellState.OFF for sl in slots} for sm in staff
            },
        )
        for d in days
    ]
    init_res = SolveResult(
        status=SolveStatus.PARTIAL, shift_days=shift_days, violations=[]
    )
    settings = FacilitySettings()

    from shiftai.gap_analysis import check_violations
    from shiftai.score import compute_shift_score

    init_viols = check_violations(req, init_res, staff, settings=settings)
    init_score = compute_shift_score(
        shift_days=shift_days, violations=init_viols, requirements=req, staff=staff
    )

    t0 = time.perf_counter()
    rust_res = local_search.ruin_and_recreate(
        init_res,
        req,
        staff,
        settings=settings,
        max_iterations=30,
        lahc_size=15,
    )
    rust_elapsed = time.perf_counter() - t0

    assert rust_res.stats.get("rust_core") is True
    assert rust_res.stats.get("local_search_improved") is True
    assert rust_res.score is not None
    assert rust_res.score.hard_score > init_score.hard_score

    # Python フォールバックとの比較
    monkeypatch.setattr(rust_bridge, "RUST_CORE_AVAILABLE", False)
    t1 = time.perf_counter()
    py_res = local_search.ruin_and_recreate(
        init_res,
        req,
        staff,
        settings=settings,
        max_iterations=30,
        lahc_size=15,
    )
    py_elapsed = time.perf_counter() - t1

    assert py_res.score is not None
    assert rust_res.score.hard_score >= py_res.score.hard_score
    print(
        f"\n[Benchmark] Rust LAHC: {rust_elapsed:.4f}s (hard={rust_res.score.hard_score}) "
        f"vs Python LAHC: {py_elapsed:.4f}s (hard={py_res.score.hard_score}) "
        f"-> {py_elapsed / max(rust_elapsed, 1e-6):.1f}x faster"
    )


# ---------------------------------------------------------------------------
# REL05: 配列次元の不一致は PanicException（BaseException）ではなく ValueError にする
# ---------------------------------------------------------------------------


def _eval_problem(num_days: int, num_staff: int, num_slots: int) -> dict:
    slot = {"start_minutes": 480, "end_minutes": 510, "minutes": 30, "kind": 0}
    staff = {
        "is_placeable": True,
        "is_hoikushi": True,
        "is_nurse": False,
        "daily_cap_minutes": 480,
        "overtime_allowed": False,
        "has_36_agreement": False,
        "earliest_start_min": 0,
        "latest_end_min": 1440,
        "min_daily_minutes": 0,
        "max_daily_minutes": 600,
        "max_consecutive_days": 6,
        "max_weekly_days": 5,
        "min_rest_minutes": 660,
        "target_break_minutes": 60,
        "max_work_blocks": 2,
        "avoid_early": False,
        "max_early_shifts": 0,
        "avoid_late": False,
        "max_late_shifts": 0,
    }
    ds = num_days * num_slots
    return {
        "num_days": num_days,
        "num_staff": num_staff,
        "num_slots": num_slots,
        "slots": [dict(slot) for _ in range(num_slots)],
        "staff": [dict(staff) for _ in range(num_staff)],
        "needed_staff": [0] * ds,
        "needed_qualified": [0] * ds,
        "is_binding": [False] * ds,
        "is_closed_day": [False] * num_days,
        "unavailable": [False] * (num_days * num_staff * num_slots),
        "day_epochs": [20000 + i for i in range(num_days)],
        "nurse_as_qualified_cap": 0,
        "qualified_extra_nurses": False,
        "opening_over_11h": False,
        "weights": {
            "shortfall_penalty": 1000.0,
            "overstaff_penalty": 1.0,
            "break_deficit_penalty": 6000.0,
            "split_duty_penalty": 1.0,
            "preference_miss_penalty": 1.0,
            "break_conflict_penalty": 1.0,
        },
    }


def test_evaluate_schedule_json_valid_payload_still_works():
    import json

    result = json.loads(
        _nushift_core.evaluate_schedule_json(
            json.dumps({"problem": _eval_problem(2, 2, 3), "assignments": [0] * 12})
        )
    )
    assert set(result) == {"hard_score", "medium_score", "soft_score"}


def test_evaluate_schedule_json_dimension_mismatch_is_value_error():
    import json

    # 再現ケース: num_days=1, num_staff=1, num_slots=4 なのに assignments が空
    payload = {"problem": _eval_problem(1, 1, 4), "assignments": []}
    with pytest.raises(ValueError, match="assignments"):
        _nushift_core.evaluate_schedule_json(json.dumps(payload))

    problem = _eval_problem(2, 2, 3)
    problem["needed_staff"] = problem["needed_staff"][:-1]
    with pytest.raises(ValueError, match="needed_staff"):
        _nushift_core.evaluate_schedule_json(
            json.dumps({"problem": problem, "assignments": [0] * 12})
        )


@pytest.mark.skipif(
    not RUST_RNR_AVAILABLE, reason="nushift_core wheel lacks ruin_and_recreate_json"
)
def test_ruin_and_recreate_json_dimension_mismatch_is_value_error():
    import json

    base = {
        "problem": _eval_problem(2, 2, 3),
        "initial_assignments": [0] * 12,
        "fixed": [False] * 12,
        "patterns": [{"cells": [1, 1, 1]}],
        "max_iterations": 3,
        "lahc_size": 2,
    }
    ok = json.loads(_nushift_core.ruin_and_recreate_json(json.dumps(base)))
    assert len(ok["assignments"]) == 12

    short_fixed = {**base, "fixed": [False] * 11}
    with pytest.raises(ValueError, match="fixed"):
        _nushift_core.ruin_and_recreate_json(json.dumps(short_fixed))

    bad_pattern = {**base, "patterns": [{"cells": [1, 1]}]}
    with pytest.raises(ValueError, match="patterns"):
        _nushift_core.ruin_and_recreate_json(json.dumps(bad_pattern))

    huge = {**base, "lahc_size": 10**12}
    with pytest.raises(ValueError, match="lahc_size"):
        _nushift_core.ruin_and_recreate_json(json.dumps(huge))
