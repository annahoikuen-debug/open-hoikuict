"""NuShift 配置基準（standards.py）と nushift_core（Rust）の等価テスト（Phase R4: R4-15）。

Rust 側 ``is_standard_time_slot_json`` / ``count_children_by_slot_json`` /
``build_requirements_json`` の出力が vendor/nushift の Python 実装
（``shiftai.domain`` / ``shiftai.standards``）と完全一致することを検証する。
Rust core が利用できない環境ではスキップする。
"""

from __future__ import annotations

import json
import math
import sys
from datetime import date, time
from pathlib import Path

import pytest

NUSHIFT_VENDOR = Path(__file__).resolve().parents[2] / "vendor" / "nushift"
if str(NUSHIFT_VENDOR) not in sys.path:
    sys.path.insert(0, str(NUSHIFT_VENDOR))

from shiftai.domain import (  # noqa: E402
    AgeClass,
    AgeRatio,
    ChildPlan,
    Slot,
    SlotKind,
    StaffingStandard,
    build_slots,
)
from shiftai.standards import (
    count_children_by_slot as py_count_children_by_slot,  # noqa: E402
)

try:  # pragma: no cover - 環境依存
    import nushift_core  # type: ignore

    HAS_RUST = hasattr(nushift_core, "build_requirements_json")
except ImportError:  # pragma: no cover
    nushift_core = None  # type: ignore
    HAS_RUST = False

requires_rust = pytest.mark.skipif(
    not HAS_RUST, reason="nushift_core (Rust) が利用できません"
)

DAY = date(2026, 9, 28)
OPEN, CLOSE = time(9, 0), time(14, 0)


def _fq_standard() -> StaffingStandard:
    """認可保育所の標準（0歳3:1、1-2歳6:1、3歳20:1、4-5歳30:1）を返す。"""
    return StaffingStandard(
        name="テスト標準",
        ratios={
            AgeClass.INFANT: AgeRatio(AgeClass.INFANT, 3.0),
            AgeClass.AGE_1: AgeRatio(AgeClass.AGE_1, 6.0),
            AgeClass.AGE_2: AgeRatio(AgeClass.AGE_2, 6.0),
            AgeClass.AGE_3: AgeRatio(AgeClass.AGE_3, 20.0),
            AgeClass.AGE_4: AgeRatio(AgeClass.AGE_4, 30.0),
            AgeClass.AGE_5: AgeRatio(AgeClass.AGE_5, 30.0),
        },
    )


def _spec_payload(standard: StaffingStandard) -> dict:
    """StaffingStandard → Rust `StaffingStandardSpec` 用 JSON ペイロード。"""
    return {
        "ratios": [
            {
                "age_class": r.age_class.value,
                "children_per_staff": r.children_per_staff,
                "rounding": r.rounding,
            }
            for r in standard.ratios.values()
        ],
        "min_staff_per_room": standard.min_staff_per_room,
        "late_care_relaxed": standard.late_care_relaxed,
        "late_care_min_qualified": standard.late_care_min_qualified,
        "combined_care_early_late": standard.combined_care_early_late,
        "headcount_mode": standard.headcount_mode,
        "headcount_extra": standard.headcount_extra,
        "age_groups": [],
        "qualified_mode": standard.qualified_mode,
        "min_qualified_ratio": standard.min_qualified_ratio,
        "min_qualified_floor": standard.min_qualified_floor,
    }


def _slot_payload(slot: Slot) -> dict:
    return {"start": slot.start.strftime("%H:%M"), "end": slot.end.strftime("%H:%M")}


_KIND_TO_RUST = {
    SlotKind.NORMAL: "normal",
    SlotKind.STANDARD_TIME: "standard_time",
    SlotKind.EARLY: "early",
    SlotKind.LATE: "late",
    SlotKind.LATE_STRICT: "late_strict",
}


def _py_slot_requirements(
    standard: StaffingStandard, kind: SlotKind, counts: dict[AgeClass, int]
) -> list[tuple[str, int, int]]:
    """Python `_slot_requirements` の行組み立て部分を再現する。"""
    present = {ac: n for ac, n in counts.items() if n > 0}
    if not present:
        return []
    is_combined = standard.combined_care_early_late and kind in (
        SlotKind.EARLY,
        SlotKind.LATE,
        SlotKind.LATE_STRICT,
    )

    if standard.headcount_mode == "facility_formula":
        staff_alloc = standard.allocate_staff(present)
        total = standard.headcount_for_slot(present)
    elif is_combined:
        ratio_sum = sum(
            present[ac] / standard.ratios[ac].children_per_staff
            for ac in present
            if ac in standard.ratios and standard.ratios[ac].children_per_staff > 0
        )
        combined_total = max(1, math.ceil(ratio_sum))
        youngest = sorted(present, key=lambda a: a.sort_key)[0]
        staff_alloc = {youngest: combined_total}
        total = combined_total
    else:
        staff_alloc = {ac: standard.headcount_for(ac, n) for ac, n in present.items()}
        total = sum(staff_alloc.values())

    if standard.qualified_mode == "ratio":
        qual_total = standard.slot_qualified_for(total)
        qual_alloc = standard.allocate_qualified(staff_alloc, qual_total)
    else:
        qual_alloc = {}
        for ac, n in staff_alloc.items():
            q = n
            if standard.late_care_relaxed and kind is SlotKind.LATE:
                halved = min(n, max(1, math.ceil(n / 2)))
                q = max(halved, min(standard.late_care_min_qualified, n))
            qual_alloc[ac] = q

    return [
        (ac.value, needed, qual_alloc.get(ac, 0)) for ac, needed in staff_alloc.items()
    ]


def _rust_slot_requirements(
    standard: StaffingStandard, kind: SlotKind, counts: dict[AgeClass, int]
) -> list[tuple[str, int, int]]:
    payload = {
        "standard": _spec_payload(standard),
        "slot": {"start": "09:00", "end": "09:30"},
        "slot_kind": _KIND_TO_RUST[kind],
        "slot_counts": [
            {"age_class": ac.value, "count": n} for ac, n in counts.items() if n > 0
        ],
    }
    got = json.loads(nushift_core.build_requirements_json(json.dumps(payload)))
    return [
        (r["age_class"], r["needed_staff"], r["needed_qualified"]) for r in got["rows"]
    ]


@requires_rust
class TestStandardTimeSlotEquivalence:
    """is_standard_time_slot の等価性。"""

    def test_スロット判定_標準時間内外(self):
        standard = _fq_standard()
        for slot in build_slots(OPEN, CLOSE, 30):
            expected = standard.is_standard_time(slot)
            payload = {
                "standard_time": {
                    "start": standard.standard_time[0].strftime("%H:%M"),
                    "end": standard.standard_time[1].strftime("%H:%M"),
                },
                "slot": _slot_payload(slot),
            }
            got = json.loads(
                nushift_core.is_standard_time_slot_json(json.dumps(payload))
            )
            assert got["is_standard_time"] == expected, f"slot={slot.label}"


@requires_rust
class TestCountChildrenBySlotEquivalence:
    """count_children_by_slot の等価性。"""

    def _rust_counts(self, children, standard) -> dict[str, list[int]]:
        slots = build_slots(OPEN, CLOSE, 30)
        payload = {
            "children": [
                {
                    "age_class": c.age_class.value,
                    "arrive": c.arrive.strftime("%H:%M"),
                    "depart": c.depart.strftime("%H:%M"),
                    "is_short_time": c.is_short_time,
                    "absent": c.absent,
                    "uses_early_care": c.uses_early_care,
                    "uses_late_care": c.uses_late_care,
                }
                for c in children
            ],
            "slots": [_slot_payload(s) for s in slots],
            "standard": {
                "standard_time": {
                    "start": standard.standard_time[0].strftime("%H:%M"),
                    "end": standard.standard_time[1].strftime("%H:%M"),
                },
                "early_care_window": {
                    "start": standard.early_care_window[0].strftime("%H:%M"),
                    "end": standard.early_care_window[1].strftime("%H:%M"),
                },
                "late_care_window": {
                    "start": standard.late_care_window[0].strftime("%H:%M"),
                    "end": standard.late_care_window[1].strftime("%H:%M"),
                },
            },
        }
        got = json.loads(nushift_core.count_children_by_slot_json(json.dumps(payload)))
        return {c["age_class"]: c["slot_counts"] for c in got["counts"]}

    def test_在園人数_基本集計が一致(self):
        standard = _fq_standard()
        children = [
            ChildPlan("C1", "園児1", DAY, AgeClass.INFANT, time(9, 0), time(14, 0)),
            ChildPlan("C2", "園児2", DAY, AgeClass.INFANT, time(9, 30), time(12, 0)),
            ChildPlan("C3", "園児3", DAY, AgeClass.AGE_3, time(9, 0), time(14, 0)),
            ChildPlan("C4", "園児4", DAY, AgeClass.AGE_3, time(10, 0), time(11, 0)),
        ]
        py_result = py_count_children_by_slot(
            children, DAY, build_slots(OPEN, CLOSE, 30), standard
        )
        rust_result = self._rust_counts(children, standard)
        for age_class, expected in py_result.items():
            assert rust_result[age_class.value] == expected, f"age={age_class.value}"

    def test_短時間保育児と早朝延長が一致(self):
        standard = _fq_standard()
        children = [
            ChildPlan(
                "C1",
                "短時間児",
                DAY,
                AgeClass.AGE_3,
                time(9, 0),
                time(14, 0),
                is_short_time=True,
            ),
            ChildPlan(
                "C2",
                "早朝延長児",
                DAY,
                AgeClass.AGE_1,
                time(9, 0),
                time(13, 0),
                uses_early_care=True,
                uses_late_care=True,
            ),
        ]
        py_result = py_count_children_by_slot(
            children, DAY, build_slots(OPEN, CLOSE, 30), standard
        )
        rust_result = self._rust_counts(children, standard)
        for age_class, expected in py_result.items():
            assert rust_result[age_class.value] == expected, f"age={age_class.value}"


@requires_rust
class TestBuildRequirementsEquivalence:
    """build_requirements（スロット単位の必要人員）の等価性。"""

    def test_必要人員_認可保育所_標準時間(self):
        standard = _fq_standard()
        counts = {AgeClass.INFANT: 4, AgeClass.AGE_3: 20, AgeClass.AGE_4: 25}
        expected = _py_slot_requirements(standard, SlotKind.STANDARD_TIME, counts)
        got = _rust_slot_requirements(standard, SlotKind.STANDARD_TIME, counts)
        assert sorted(got) == sorted(expected)

    def test_必要人員_延長緩和(self):
        standard = _fq_standard()
        counts = {AgeClass.INFANT: 4}
        expected = _py_slot_requirements(standard, SlotKind.LATE, counts)
        got = _rust_slot_requirements(standard, SlotKind.LATE, counts)
        assert sorted(got) == sorted(expected)

    def test_必要人員_延長緩和なし(self):
        standard = _fq_standard()
        counts = {AgeClass.INFANT: 4}
        expected = _py_slot_requirements(standard, SlotKind.LATE_STRICT, counts)
        got = _rust_slot_requirements(standard, SlotKind.LATE_STRICT, counts)
        assert sorted(got) == sorted(expected)

    def test_必要人員_合同保育_早朝(self):
        standard = _fq_standard()
        counts = {AgeClass.INFANT: 2, AgeClass.AGE_3: 10}
        expected = _py_slot_requirements(standard, SlotKind.EARLY, counts)
        got = _rust_slot_requirements(standard, SlotKind.EARLY, counts)
        assert sorted(got) == sorted(expected)

    def test_必要人員_空カウント(self):
        standard = _fq_standard()
        counts = {AgeClass.INFANT: 0}
        got = _rust_slot_requirements(standard, SlotKind.STANDARD_TIME, counts)
        assert got == []
