"""与薬状態遷移・QR打刻適格性の Python vs Rust 等価テスト。

- medication.rs の medication_validate_transition_json
- attendance.rs の attendance_validate_qr_punch_eligibility_json
"""

from __future__ import annotations

import json
import sys
from pathlib import Path
from types import ModuleType

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))


@pytest.fixture(scope="module")
def core(rust_core):
    if not isinstance(rust_core, ModuleType):
        pytest.skip(str(rust_core))
    return rust_core


def _py_validate_medication_transition(current_status: str, new_status: str) -> bool:
    allowed = {
        "requested": {"administered", "void"},
        "administered": {"confirmed", "void"},
        "confirmed": {"void"},
        "void": set(),
    }
    return new_status in allowed.get(current_status, set())


MEDICATION_CASES = [
    ("requested", "administered"),
    ("requested", "void"),
    ("requested", "confirmed"),
    ("administered", "confirmed"),
    ("administered", "void"),
    ("administered", "requested"),
    ("confirmed", "void"),
    ("confirmed", "administered"),
    ("void", "requested"),
    ("void", "void"),
    ("unknown", "void"),
]


@pytest.mark.parametrize("current_status,new_status", MEDICATION_CASES)
def test_medication_transition_matches_python(core, current_status, new_status):
    expected = _py_validate_medication_transition(current_status, new_status)
    raw = core.medication_validate_transition_json(
        json.dumps({"current_status": current_status, "new_status": new_status})
    )
    result = json.loads(raw)
    assert result["valid"] is expected


def _py_validate_qr_punch_eligibility(payload: dict) -> bool:
    action = payload["action"]
    if action not in {"check_in", "check_out"}:
        return False
    target_date = payload["target_date"]
    today = payload["today"]
    if target_date > today:
        return False
    ed = payload.get("enrollment_date")
    if ed is not None and target_date < ed:
        return False
    wd = payload.get("withdrawal_date")
    if wd is not None and target_date > wd:
        return False
    if payload.get("status") != "enrolled":
        return False
    check_in_at = payload.get("check_in_at")
    check_out_at = payload.get("check_out_at")
    if action == "check_in" and check_in_at is not None:
        return False
    if action == "check_out" and (check_in_at is None or check_out_at is not None):
        return False
    return True


QR_CASES = [
    (
        "valid_check_in",
        {
            "action": "check_in",
            "enrollment_date": "2026-04-01",
            "withdrawal_date": None,
            "status": "enrolled",
            "target_date": "2026-06-15",
            "today": "2026-06-15",
            "check_in_at": None,
            "check_out_at": None,
        },
    ),
    (
        "valid_check_out",
        {
            "action": "check_out",
            "enrollment_date": "2026-04-01",
            "withdrawal_date": None,
            "status": "enrolled",
            "target_date": "2026-06-15",
            "today": "2026-06-15",
            "check_in_at": "09:00",
            "check_out_at": None,
        },
    ),
    (
        "already_checked_in",
        {
            "action": "check_in",
            "enrollment_date": "2026-04-01",
            "withdrawal_date": None,
            "status": "enrolled",
            "target_date": "2026-06-15",
            "today": "2026-06-15",
            "check_in_at": "09:00",
            "check_out_at": None,
        },
    ),
    (
        "check_out_without_check_in",
        {
            "action": "check_out",
            "enrollment_date": "2026-04-01",
            "withdrawal_date": None,
            "status": "enrolled",
            "target_date": "2026-06-15",
            "today": "2026-06-15",
            "check_in_at": None,
            "check_out_at": None,
        },
    ),
    (
        "future_date_rejected",
        {
            "action": "check_in",
            "enrollment_date": "2026-04-01",
            "withdrawal_date": None,
            "status": "enrolled",
            "target_date": "2026-06-16",
            "today": "2026-06-15",
            "check_in_at": None,
            "check_out_at": None,
        },
    ),
    (
        "before_enrollment_rejected",
        {
            "action": "check_in",
            "enrollment_date": "2026-07-01",
            "withdrawal_date": None,
            "status": "enrolled",
            "target_date": "2026-06-15",
            "today": "2026-06-15",
            "check_in_at": None,
            "check_out_at": None,
        },
    ),
    (
        "after_withdrawal_rejected",
        {
            "action": "check_in",
            "enrollment_date": "2026-04-01",
            "withdrawal_date": "2026-06-10",
            "status": "enrolled",
            "target_date": "2026-06-15",
            "today": "2026-06-15",
            "check_in_at": None,
            "check_out_at": None,
        },
    ),
    (
        "not_enrolled_rejected",
        {
            "action": "check_in",
            "enrollment_date": "2026-04-01",
            "withdrawal_date": None,
            "status": "withdrawn",
            "target_date": "2026-06-15",
            "today": "2026-06-15",
            "check_in_at": None,
            "check_out_at": None,
        },
    ),
]


@pytest.mark.parametrize("case_name,payload", QR_CASES, ids=[c[0] for c in QR_CASES])
def test_qr_punch_eligibility_matches_python(core, case_name, payload):
    expected = _py_validate_qr_punch_eligibility(payload)
    raw = core.attendance_validate_qr_punch_eligibility_json(json.dumps(payload))
    result = json.loads(raw)
    assert result["eligible"] is expected
