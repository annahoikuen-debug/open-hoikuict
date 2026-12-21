"""nap_check.rs の get_next_posture / generate_time_slots /
get_current_nearest_slot / summarize_nap_sheet_status と Python 側ロジックの等価テスト。"""

from datetime import datetime
from typing import Any

import pytest

from nap_check_service import (
    generate_time_slots as py_generate_time_slots,
)
from nap_check_service import (
    get_current_nearest_slot as py_get_current_nearest_slot,
)
from nap_check_service import (
    get_next_posture as py_get_next_posture,
)
from nap_check_service import (
    summarize_nap_sheet_status as py_summarize_nap_sheet_status,
)

CASES_NEXT_POSTURE = [
    ("empty_returns_back", None, "back"),
    ("back_to_right", "back", "right"),
    ("right_to_left", "right", "left"),
    ("left_to_prone", "left", "prone"),
    ("prone_to_awake", "prone", "awake"),
    ("awake_to_empty", "awake", ""),
    ("unknown_returns_back", "unknown", "back"),
]

CASES_TIME_SLOTS = [
    ("default_13_00_interval_5", "13:00", 5, 12, "13:00", "13:55"),
    ("interval_10", "13:00", 10, 6, "13:00", "13:50"),
    ("invalid_hour_defaults_13", "not-a-time", 5, 12, "13:00", "13:55"),
    ("hour_11", "11:00", 5, 12, "11:00", "11:55"),
    ("hour_15", "15:00", 5, 12, "15:00", "15:55"),
]

CASES_NEAREST_SLOT = [
    ("default", None, None, None, "13:00"),
    ("13_07_interval_5", 13, 7, 5, "13:05"),
    ("13_07_interval_10", 13, 7, 10, "13:00"),
    ("hour_10_returns_11_00", 10, 30, 5, "11:00"),
    ("hour_16_returns_15_55", 16, 0, 5, "15:55"),
    ("15_58_interval_5", 15, 58, 5, "15:55"),
    ("15_57_interval_5", 15, 57, 5, "15:55"),
]

CASES_SUMMARIZE = [
    ("all_empty", [], [], 0, 0, 0, 0, 0, 0.0),
    (
        "all_recorded",
        [
            [("back",), ("right",)],
            [("prone",), ("awake",)],
        ],
        ["13:00", "13:05"],
        2,
        2,
        0,
        4,
        4,
        1.0,
    ),
    (
        "partial_recorded",
        [
            [("back",), (None,)],
            [],
        ],
        ["13:00", "13:05"],
        2,
        1,
        0,
        1,
        4,
        0.25,
    ),
    ("no_children", [], ["13:00", "13:05"], 0, 0, 0, 0, 0, 0.0),
    (
        "empty_slots",
        [[("back",)]],
        [],
        1,
        1,
        0,
        1,
        0,
        0.0,
    ),
]


def _to_rust_next_posture(current: str | None) -> dict[str, Any]:
    return {"current": current}


def _to_rust_time_slots(hour_str: str, interval: int) -> dict[str, Any]:
    return {"hour_str": hour_str, "interval": interval}


def _to_rust_nearest_slot(
    hour: int | None, minute: int | None, interval: int
) -> dict[str, Any]:
    return {"hour": hour, "minute": minute, "interval": interval}


def _to_rust_summarize(
    rows: list[list[tuple[str | None, ...]]], slots: list[str]
) -> dict[str, Any]:
    rust_rows = []
    for row in rows:
        rust_slots = []
        for slot_tuple in row:
            posture = slot_tuple[0] if slot_tuple else None
            rust_slots.append({"posture": posture})
        rust_rows.append({"slots": rust_slots})
    return {"rows": rust_rows, "slots": slots}


def _py_rows_from_tuples(
    rows: list[list[tuple[str | None, ...]]], slots: list[str]
) -> list[dict[str, Any]]:
    py_rows = []
    for row in rows:
        py_slots = []
        for i, slot_tuple in enumerate(row):
            posture = slot_tuple[0] if slot_tuple else None
            time_key = slots[i] if i < len(slots) else f"slot_{i}"
            py_slots.append({"time": time_key, "posture": posture or ""})
        py_rows.append({"slots": py_slots})
    return py_rows


@pytest.fixture(scope="module")
def rust_core():
    import importlib.util

    if importlib.util.find_spec("hoikuict_core") is None:
        pytest.skip("hoikuict_core is not installed")
    import hoikuict_core as core

    return core


def _call_rust(rust_core, fn_name: str, payload: dict) -> dict:
    import json

    raw = fn(getattr(rust_core, fn_name), json.dumps(payload, ensure_ascii=False))
    return json.loads(raw)


def fn(rust_fn, payload_json: str) -> str:
    return rust_fn(payload_json)


@pytest.mark.parametrize(
    "case_name,current,expected",
    CASES_NEXT_POSTURE,
    ids=[c[0] for c in CASES_NEXT_POSTURE],
)
def test_get_next_posture_matches_python(rust_core, case_name, current, expected):
    py_result = py_get_next_posture(current)
    rust_payload = _to_rust_next_posture(current)
    rust_result = _call_rust(rust_core, "nap_check_get_next_posture_json", rust_payload)
    assert rust_result["next_posture"] == expected
    assert rust_result["next_posture"] == py_result


@pytest.mark.parametrize(
    "case_name,hour_str,interval,expected_len,first,last",
    CASES_TIME_SLOTS,
    ids=[c[0] for c in CASES_TIME_SLOTS],
)
def test_generate_time_slots_matches_python(
    rust_core, case_name, hour_str, interval, expected_len, first, last
):
    py_result = py_generate_time_slots(hour_str, interval)
    rust_payload = _to_rust_time_slots(hour_str, interval)
    rust_result = _call_rust(
        rust_core, "nap_check_generate_time_slots_json", rust_payload
    )
    assert rust_result["slots"] == py_result
    assert len(rust_result["slots"]) == expected_len
    assert rust_result["slots"][0] == first
    assert rust_result["slots"][-1] == last


@pytest.mark.parametrize(
    "case_name,hour,minute,interval,expected",
    CASES_NEAREST_SLOT,
    ids=[c[0] for c in CASES_NEAREST_SLOT],
)
def test_get_current_nearest_slot_matches_python(
    rust_core, case_name, hour, minute, interval, expected
):
    local_dt = datetime(
        2026,
        1,
        1,
        hour if hour is not None else 13,
        minute if minute is not None else 0,
    )
    py_result = py_get_current_nearest_slot(local_dt, interval)
    rust_payload = _to_rust_nearest_slot(hour, minute, interval)
    rust_result = _call_rust(
        rust_core, "nap_check_get_current_nearest_slot_json", rust_payload
    )
    assert rust_result["slot"] == expected
    assert rust_result["slot"] == py_result


@pytest.mark.parametrize(
    "case_name,rows,slots,total_children,recorded_children,prone_children,total_recorded_slots,total_expected_slots,record_rate",
    CASES_SUMMARIZE,
    ids=[c[0] for c in CASES_SUMMARIZE],
)
def test_summarize_nap_sheet_status_matches_python(
    rust_core,
    case_name,
    rows,
    slots,
    total_children,
    recorded_children,
    prone_children,
    total_recorded_slots,
    total_expected_slots,
    record_rate,
):
    py_result = py_summarize_nap_sheet_status(_py_rows_from_tuples(rows, slots), slots)
    rust_payload = _to_rust_summarize(rows, slots)
    rust_result = _call_rust(
        rust_core, "nap_check_summarize_nap_sheet_status_json", rust_payload
    )

    assert (
        rust_result["total_children"] == py_result["total_children"] == total_children
    )
    assert (
        rust_result["recorded_children"]
        == py_result["recorded_children"]
        == recorded_children
    )
    assert (
        rust_result["prone_children"] == py_result["prone_children"] == prone_children
    )
    assert (
        rust_result["total_recorded_slots"]
        == py_result["total_recorded_slots"]
        == total_recorded_slots
    )
    assert (
        rust_result["total_expected_slots"]
        == py_result["total_expected_slots"]
        == total_expected_slots
    )
    assert rust_result["record_rate"] == py_result["record_rate"] == record_rate
