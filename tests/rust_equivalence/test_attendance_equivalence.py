"""attendance.rs の在籍判定・料金ロック・アラーム理由抽出 と Python 側ロジックの等価テスト。

attendance_monthly_service.py の on_roll / fee_locked と
attendance_checks_service.py の build_alarm_reasons の純粋ロジックと
Rust 側 attendance_*_json 関数を比較する。
"""

from __future__ import annotations

from datetime import date

import pytest

from rust_equivalence.conftest import skip_if_unavailable

# ---------------------------------------------------------------------------
# on_roll / fee_locked 等価テスト
# ---------------------------------------------------------------------------


def _py_on_roll(
    enrollment_date: date | None, withdrawal_date: date | None, status: str, day: date
) -> bool:
    """attendance_monthly_service.on_roll の純粋再現（DB非依存）。"""
    if enrollment_date is not None and day < enrollment_date:
        return False
    if withdrawal_date is not None:
        return day <= withdrawal_date
    return status == "enrolled"


def _py_fee_locked(billing_charge_line_id: str | None, status: str) -> bool:
    """attendance_monthly_service.fee_locked の純粋再現（DB非依存）。"""
    return bool(billing_charge_line_id is not None or status != "draft")


def _to_rust_on_roll(
    enrollment_date: date | None, withdrawal_date: date | None, status: str, day: date
) -> dict:
    return {
        "enrollment_date": enrollment_date.isoformat() if enrollment_date else None,
        "withdrawal_date": withdrawal_date.isoformat() if withdrawal_date else None,
        "status": status,
        "day": day.isoformat(),
    }


def _to_rust_fee_locked(billing_charge_line_id: str | None, status: str) -> dict:
    return {
        "billing_charge_line_id": billing_charge_line_id,
        "status": status,
    }


# ---------------------------------------------------------------------------
# build_alarm_reasons 等価テスト
# ---------------------------------------------------------------------------


def _py_build_alarm_reasons(
    check_in_at: str | None,
    contact_type: str | None,
    verification_status: str | None,
    confirmation_action: str | None,
    confirmation_status: str | None,
) -> list[str]:
    """attendance_checks_service.build_alarm_reasons の純粋再現（DB非依存）。"""
    if verification_status is None or verification_status == "unknown":
        return []

    reasons: list[str] = []
    visually_present = verification_status == "present"
    visually_absent = verification_status in {"private_absent", "sick_absent"}

    if check_in_at is not None and visually_absent:
        reasons.append("punched_but_not_present")

    has_absence_contact = (
        contact_type in {"absent_private", "absent_sick"}
        if contact_type is not None
        else confirmation_action == "received"
    )
    if has_absence_contact and visually_present:
        reasons.append("absence_contact_but_present")

    contact_received = (
        confirmation_action == "received" and confirmation_status == verification_status
    )
    if contact_type is None and visually_absent and not contact_received:
        reasons.append("no_contact_and_not_present")

    return reasons


def _to_rust_alarm_reasons(
    check_in_at: str | None,
    contact_type: str | None,
    verification_status: str | None,
    confirmation_action: str | None,
    confirmation_status: str | None,
) -> dict:
    return {
        "record_check_in_at": check_in_at,
        "entry_contact_type": contact_type,
        "verification_status": verification_status,
        "confirmation_action": confirmation_action,
        "confirmation_status": confirmation_status,
    }


# ---------------------------------------------------------------------------
# テスト実行
# ---------------------------------------------------------------------------


@pytest.fixture(scope="module")
def rust_core():
    from rust_equivalence.conftest import _load_rust_core

    core = _load_rust_core()
    skip_if_unavailable(core)
    return core


def _call_rust(rust_core, fn_name: str, payload: dict) -> dict:
    import json

    raw = (
        rust_core.attendance_on_roll_json(json.dumps(payload))
        if fn_name == "attendance_on_roll_json"
        else None
    )
    if raw is None:
        if fn_name == "attendance_fee_locked_json":
            raw = rust_core.attendance_fee_locked_json(json.dumps(payload))
        elif fn_name == "attendance_build_alarm_reasons_json":
            raw = rust_core.attendance_build_alarm_reasons_json(json.dumps(payload))
    return json.loads(raw)


@pytest.mark.parametrize(
    "case_name,enrollment,withdrawal,status,day,expected",
    [
        (
            "enrolled_within_period",
            date(2024, 4, 1),
            None,
            "enrolled",
            date(2024, 6, 15),
            True,
        ),
        (
            "before_enrollment",
            date(2024, 4, 1),
            None,
            "enrolled",
            date(2024, 3, 31),
            False,
        ),
        (
            "withdrawn_before_date",
            date(2024, 4, 1),
            date(2024, 6, 10),
            "enrolled",
            date(2024, 6, 9),
            True,
        ),
        (
            "withdrawn_after_date",
            date(2024, 4, 1),
            date(2024, 6, 10),
            "enrolled",
            date(2024, 6, 11),
            False,
        ),
        (
            "withdrawn_on_date",
            date(2024, 4, 1),
            date(2024, 6, 10),
            "enrolled",
            date(2024, 6, 10),
            True,
        ),
        (
            "not_enrolled_status",
            date(2024, 4, 1),
            None,
            "inactive",
            date(2024, 6, 15),
            False,
        ),
    ],
)
def test_on_roll_matches_python(
    rust_core, case_name, enrollment, withdrawal, status, day, expected
):
    payload = _to_rust_on_roll(enrollment, withdrawal, status, day)
    result = _call_rust(rust_core, "attendance_on_roll_json", payload)
    assert result["on_roll"] == expected, f"case={case_name}"


@pytest.mark.parametrize(
    "case_name,line_id,status,expected",
    [
        ("draft_no_line_id", None, "draft", False),
        ("has_line_id", 123, "draft", True),
        ("non_draft_status", None, "confirmed", True),
        ("non_draft_status_with_line", 999, "confirmed", True),
    ],
)
def test_fee_locked_matches_python(rust_core, case_name, line_id, status, expected):
    payload = _to_rust_fee_locked(line_id, status)
    result = _call_rust(rust_core, "attendance_fee_locked_json", payload)
    assert result["fee_locked"] == expected, f"case={case_name}"


@pytest.mark.parametrize(
    "case_name,check_in,contact_type,verification,confirm_action,confirm_status,expected",
    [
        ("unknown_verification", None, None, "unknown", None, None, []),
        ("no_verification", None, None, None, None, None, []),
        (
            "punched_but_not_present",
            "09:00",
            None,
            "sick_absent",
            None,
            None,
            ["punched_but_not_present", "no_contact_and_not_present"],
        ),
        (
            "absence_contact_but_present",
            None,
            "absent_private",
            "present",
            None,
            None,
            ["absence_contact_but_present"],
        ),
        (
            "no_contact_and_not_present",
            None,
            None,
            "private_absent",
            "received",
            "present",
            ["no_contact_and_not_present"],
        ),
        (
            "contact_received_no_reasons",
            None,
            "absent_private",
            "present",
            "received",
            "present",
            ["absence_contact_but_present"],
        ),
    ],
)
def test_build_alarm_reasons_matches_python(
    rust_core,
    case_name,
    check_in,
    contact_type,
    verification,
    confirm_action,
    confirm_status,
    expected,
):
    payload = _to_rust_alarm_reasons(
        check_in, contact_type, verification, confirm_action, confirm_status
    )
    result = _call_rust(rust_core, "attendance_build_alarm_reasons_json", payload)
    assert result["reasons"] == expected, f"case={case_name}"
