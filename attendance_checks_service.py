from __future__ import annotations

from datetime import date, datetime
from typing import Optional

from sqlmodel import Session, select

from models import (
    AttendanceAlarmHistory,
    AttendanceAlarmState,
    AttendanceContactConfirmation,
    AttendanceRecord,
    AttendanceVerification,
    AttendanceVerificationStatus,
    DailyContactEntry,
    ParentContactType,
)
from rust_core_bridge import _get_rust_core, call_json_fn
from time_utils import utc_now

ALARM_REASON_LABELS = {
    "punched_but_not_present": "打刻があるのに欠席になっています",
    "absence_contact_but_present": "欠席連絡があるのに出席になっています",
    "no_contact_and_not_present": "欠席扱いですが保護者連絡がありません",
}


def verification_label(verification: Optional[AttendanceVerification]) -> str:
    if not verification:
        return "未確認"
    return verification.status.label


def alarm_reason_labels(reasons: Optional[list[str]]) -> list[str]:
    return [ALARM_REASON_LABELS.get(reason, reason) for reason in (reasons or [])]


def _rust_build_alarm_reasons(
    record: Optional[AttendanceRecord],
    entry: Optional[DailyContactEntry],
    verification: Optional[AttendanceVerification],
    confirmation: Optional[AttendanceContactConfirmation],
) -> list[str] | None:
    """Rust 側 attendance_build_alarm_reasons_json を呼び出し、理由リストを返す。失敗時は None。"""
    core = _get_rust_core()
    if core is None or not hasattr(core, "attendance_build_alarm_reasons_json"):
        return None

    payload = {
        "record_check_in_at": record.check_in_at.isoformat()
        if record and record.check_in_at
        else None,
        "entry_contact_type": entry.contact_type.value if entry else None,
        "verification_status": verification.status.value if verification else None,
        "confirmation_action": confirmation.action if confirmation else None,
        "confirmation_status": confirmation.status.value if confirmation else None,
    }
    try:
        result = call_json_fn("attendance_build_alarm_reasons_json", payload)
        return result.get("reasons", []) if isinstance(result, dict) else None
    except (ValueError, AttributeError, TypeError):
        return None


def build_alarm_reasons(
    record: Optional[AttendanceRecord],
    entry: Optional[DailyContactEntry],
    verification: Optional[AttendanceVerification],
    confirmation: Optional[AttendanceContactConfirmation] = None,
) -> list[str]:
    # Rust 優先；利用不可またはエラー時は Python フォールバック
    rust_result = _rust_build_alarm_reasons(record, entry, verification, confirmation)
    if rust_result is not None:
        return rust_result

    if (
        verification is None
        or verification.status == AttendanceVerificationStatus.unknown
    ):
        return []

    reasons: list[str] = []
    visually_present = verification.status == AttendanceVerificationStatus.present
    visually_absent = verification.status in {
        AttendanceVerificationStatus.private_absent,
        AttendanceVerificationStatus.sick_absent,
    }

    if record and record.check_in_at is not None and visually_absent:
        reasons.append("punched_but_not_present")

    has_absence_contact = (
        entry.contact_type
        in {ParentContactType.absent_private, ParentContactType.absent_sick}
        if entry
        else confirmation is not None and confirmation.action == "received"
    )
    if has_absence_contact and visually_present:
        reasons.append("absence_contact_but_present")

    contact_received = (
        confirmation is not None
        and confirmation.action == "received"
        and confirmation.status == verification.status
    )
    if entry is None and visually_absent and not contact_received:
        reasons.append("no_contact_and_not_present")

    return reasons


def sync_attendance_alarm(
    session: Session,
    *,
    child_id: int,
    target_date: date,
    entry: Optional[DailyContactEntry] = None,
    record: Optional[AttendanceRecord] = None,
    verification: Optional[AttendanceVerification] = None,
    now: Optional[datetime] = None,
) -> AttendanceAlarmState:
    timestamp = now or utc_now()
    entry = (
        entry
        or session.exec(
            select(DailyContactEntry).where(
                DailyContactEntry.child_id == child_id,
                DailyContactEntry.target_date == target_date,
            )
        ).first()
    )
    record = (
        record
        or session.exec(
            select(AttendanceRecord).where(
                AttendanceRecord.child_id == child_id,
                AttendanceRecord.attendance_date == target_date,
            )
        ).first()
    )
    verification = (
        verification
        or session.exec(
            select(AttendanceVerification).where(
                AttendanceVerification.child_id == child_id,
                AttendanceVerification.target_date == target_date,
            )
        ).first()
    )

    confirmation = session.exec(
        select(AttendanceContactConfirmation)
        .where(
            AttendanceContactConfirmation.child_id == child_id,
            AttendanceContactConfirmation.target_date == target_date,
        )
        .order_by(AttendanceContactConfirmation.id.desc())
    ).first()
    reasons = build_alarm_reasons(record, entry, verification, confirmation)
    next_is_active = bool(reasons)
    reasons_payload = reasons or None

    state = session.exec(
        select(AttendanceAlarmState).where(
            AttendanceAlarmState.child_id == child_id,
            AttendanceAlarmState.target_date == target_date,
        )
    ).first()

    should_log = False
    if not state:
        state = AttendanceAlarmState(
            child_id=child_id,
            target_date=target_date,
            is_active=next_is_active,
            reasons=reasons_payload,
            evaluated_at=timestamp,
            created_at=timestamp,
            updated_at=timestamp,
        )
        should_log = True
    else:
        if state.is_active != next_is_active or (state.reasons or []) != (
            reasons_payload or []
        ):
            should_log = True
        state.is_active = next_is_active
        state.reasons = reasons_payload
        state.evaluated_at = timestamp
        state.updated_at = timestamp

    session.add(state)
    if should_log:
        session.add(
            AttendanceAlarmHistory(
                child_id=child_id,
                target_date=target_date,
                is_active=next_is_active,
                reasons=reasons_payload,
                evaluated_at=timestamp,
                created_at=timestamp,
            )
        )
    return state
