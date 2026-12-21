"""Bridge between open-hoikuict DB rows and shiftai frozen dataclasses.

Maps domain rows (children, attendance_records, users, staff_qualifications,
staff_contracts, etc.) into shiftai ``ChildPlan`` / ``StaffMember`` /
``Contract`` / ``FacilitySettings`` instances for solving.
"""

from __future__ import annotations

import json
from datetime import date, time
from typing import Any

from shiftai.domain import (
    AgeClass,
    ChildPlan,
    Contract,
    EmploymentType,
    Role,
    StaffMember,
    StaffPreferences,
    Unavailability,
)
from shiftai.domain import (
    FacilitySettings as ShiftaiFacilitySettings,
)
from sqlmodel import Session, col, select

from models import (
    AttendanceRecord,
    AttendanceVerification,
    AttendanceVerificationStatus,
    CareTimeCategory,
    Child,
    ChildCareCertification,
    ChildStatus,
    User,
)
from rust_core_bridge import get_core as _get_rust_core

from .db_models import (
    ChildPlannedArrivalDefaults,
    ShiftFacilitySettings,
    StaffContracts,
    StaffQualifications,
    StaffShiftPreferences,
    StaffShiftUnavailability,
)


def active_children(session: Session, day: date) -> list[Child]:
    """対象日時点で在籍している園児一覧を返す。

    条件:
      - status == ChildStatus.enrolled
      - enrollment_date <= day
      - withdrawal_date is None or withdrawal_date > day
    """
    statement = select(Child).where(
        Child.status == ChildStatus.enrolled,
        Child.enrollment_date <= day,
        (col(Child.withdrawal_date).is_(None)) | (col(Child.withdrawal_date) > day),
    )
    return list(session.exec(statement).all())


def age_class_on(target_date: date, birth_date: date | None) -> AgeClass:
    """対象日が含まれる保育年度基準（4月1日時点の満年齢）の年齢区分を返す。"""
    # Rust core（shift_ops_age_class_on_json）経由。失敗時は Python 実装へフォールバック。
    core = _get_rust_core()
    if core is not None and hasattr(core, "shift_ops_age_class_on_json"):
        try:
            raw = core.shift_ops_age_class_on_json(
                json.dumps(
                    {
                        "target_date": target_date.isoformat(),
                        "birth_date": birth_date.isoformat() if birth_date else None,
                    }
                )
            )
            label = json.loads(raw).get("age_class")
            if label:
                return AgeClass(label)
        except Exception:  # noqa: BLE001 - フォールバックで Python 実装を使う
            pass
    return AgeClass.from_birth_date(target_date, birth_date)


def build_child_plan(
    session: Session,
    child: Child,
    target_date: date,
    *,
    attendance_record: AttendanceRecord | None = None,
    planned_arrival_default: ChildPlannedArrivalDefaults | None,
    certification: ChildCareCertification | None = None,
    verification: AttendanceVerification | None = None,
) -> ChildPlan | None:
    """単園児×対象日の ChildPlan を組み立てる。

    登園時刻は 5 段階の優先度で決定（統合提案 2.9.1）：
      1. 実績打刻（今日以前）
      2. 当日の planned_check_in_time 上書き
      3. 園児ごとの既定値
      4. ExtendedCareFeeRule.normal_start_time
      5. 施設 day_open

    解析不能（depart <= arrive）なら None を返し、呼び出し側でエラー行として扱う。
    """
    # arrive（登園時刻）
    arrive: time | None = None
    if attendance_record is not None and attendance_record.check_in_at is not None:
        arrive = attendance_record.check_in_at.time()
    elif attendance_record is not None and attendance_record.planned_check_in_time:
        arrive = time.fromisoformat(attendance_record.planned_check_in_time)
    elif planned_arrival_default is not None:
        arrive = time.fromisoformat(planned_arrival_default.planned_check_in_time)
    else:
        arrive = time(8, 0)

    # depart（降園時刻）
    depart: time | None = None
    if attendance_record is not None and attendance_record.planned_pickup_time:
        depart = time.fromisoformat(attendance_record.planned_pickup_time)
    else:
        depart = time(18, 0)

    if depart is not None and arrive is not None and depart <= arrive:
        return None  # 園児単位でエラー行として収集

    # is_short_time（短時間保育）
    cert_category = getattr(certification, "care_time_category", None)
    is_short_time = bool(
        certification is not None
        and (
            cert_category == CareTimeCategory.short
            or getattr(cert_category, "value", cert_category) == "short"
        )
    )

    # absent（未登園予定）
    verif_status = getattr(verification, "status", None)
    if isinstance(verif_status, AttendanceVerificationStatus):
        absent = verif_status.is_absent
    elif verif_status in ("private_absent", "sick_absent"):
        absent = True
    else:
        absent = bool(
            attendance_record is not None
            and getattr(attendance_record, "is_absent", False)
        )

    return ChildPlan(
        child_id=str(child.id),
        name=child.full_name,
        day=target_date,
        age_class=age_class_on(target_date, child.birth_date),
        arrive=arrive,
        depart=depart,
        is_short_time=is_short_time,
        absent=absent,
        uses_early_care=arrive is not None and arrive < time(8, 30),
        uses_late_care=depart is not None and depart > time(17, 0),
        notes=attendance_record.note if attendance_record else None,
    )


def build_staff_preferences(
    session: Session,
    user: User,
) -> StaffPreferences:
    """職員の希望休・承認済み有給休暇から StaffPreferences を構築。"""
    uid_hex = user.id.hex if hasattr(user.id, "hex") else str(user.id)
    uid_str = str(user.id)
    uids = list({uid_hex, uid_str})

    unavailabilities = list(
        session.exec(
            select(StaffShiftUnavailability).where(
                StaffShiftUnavailability.staff_user_id.in_(uids),
                StaffShiftUnavailability.target_date >= date.today(),
                StaffShiftUnavailability.status == "approved",
            )
        ).all()
    )

    # 有給承認データを希望休として自動統合
    from models import StaffPaidLeaveRequest

    approved_paid_leaves = session.exec(
        select(StaffPaidLeaveRequest).where(
            StaffPaidLeaveRequest.staff_user_id == user.id,
            StaffPaidLeaveRequest.status == "APPROVED",
        )
    ).all()

    unavail_list = [
        Unavailability(
            day=u.target_date,
            start=time.fromisoformat(u.start_time) if u.start_time else time(0, 0),
            end=time.fromisoformat(u.end_time) if u.end_time else time(23, 59),
            reason=u.reason or "",
        )
        for u in unavailabilities
    ]
    for pl in approved_paid_leaves:
        unavail_list.append(
            Unavailability(
                day=pl.target_date,
                reason=pl.reason or "有給休暇",
            )
        )

    # シフト希望（早番・遅番避け）の反映
    pref_row = session.exec(
        select(StaffShiftPreferences).where(
            StaffShiftPreferences.staff_user_id.in_(uids)
        )
    ).first()
    avoid_early = pref_row.avoid_early if pref_row else False
    avoid_late = pref_row.avoid_late if pref_row else False
    max_early = (
        pref_row.max_early_shifts
        if pref_row and pref_row.max_early_shifts is not None
        else 4
    )
    max_late = (
        pref_row.max_late_shifts
        if pref_row and pref_row.max_late_shifts is not None
        else 4
    )

    return StaffPreferences(
        unavailable=unavail_list,
        avoid_early=avoid_early,
        avoid_late=avoid_late,
        max_early_shifts=max_early,
        max_late_shifts=max_late,
    )


def build_staff_member(
    session: Session,
    user: User,
) -> StaffMember | None:
    uid_hex = user.id.hex if hasattr(user.id, "hex") else str(user.id)
    uid_str = str(user.id)
    uids = list({uid_hex, uid_str})

    qualifications = session.exec(
        select(StaffQualifications).where(
            col(StaffQualifications.staff_user_id).in_(uids),
            (col(StaffQualifications.effective_to).is_(None))
            | (col(StaffQualifications.effective_to) >= date.today()),
        )
    ).all()
    if not qualifications:
        return None

    roles = tuple(Role(q.role) for q in qualifications)

    contract = session.exec(
        select(StaffContracts)
        .where(
            col(StaffContracts.staff_user_id).in_(uids),
            (col(StaffContracts.effective_to).is_(None))
            | (col(StaffContracts.effective_to) >= date.today()),
        )
        .order_by(
            col(StaffContracts.effective_from).desc(), col(StaffContracts.id).desc()
        )
    ).first()
    if contract is None:
        return None

    return StaffMember(
        staff_id=str(user.id),
        name=user.display_name,
        roles=roles,
        contract=Contract(
            weekly_hours=contract.weekly_hours or 40.0,
            daily_hours=contract.daily_hours or 8.0,
            employment_type=EmploymentType(contract.employment_type),
            min_monthly_hours=contract.min_monthly_hours or 0.0,
            max_monthly_hours=contract.max_monthly_hours or 200.0,
            max_weekly_days=contract.max_weekly_days or 5,
            max_consecutive_days=contract.max_consecutive_days or 5,
            earliest_start=time.fromisoformat(contract.earliest_start)
            if contract.earliest_start
            else time(6, 0),
            latest_end=time.fromisoformat(contract.latest_end)
            if contract.latest_end
            else time(22, 0),
            can_work_holiday=contract.can_work_holiday,
            overtime_allowed=contract.overtime_allowed,
            has_36_agreement=contract.has_36_agreement,
            variable_working_hours=contract.variable_working_hours,
        ),
        skills=frozenset(),
    )


def build_facility_settings(
    settings: ShiftFacilitySettings | None,
    closed_days: Any = None,
    holiday_dates: Any = None,
) -> ShiftaiFacilitySettings | None:
    """DB 行から shiftai FacilitySettings を構築。"""
    if settings is None:
        return None

    open_t = (
        time.fromisoformat(settings.day_open)
        if isinstance(settings.day_open, str)
        else settings.day_open
    )
    close_t = (
        time.fromisoformat(settings.day_close)
        if isinstance(settings.day_close, str)
        else settings.day_close
    )

    return ShiftaiFacilitySettings(
        day_open=open_t,
        day_close=close_t,
        granularity_min=settings.granularity_min,
        capacity=settings.capacity,
        closed_days=frozenset(closed_days or []),
        holiday_dates=frozenset(holiday_dates or []),
    )
