from __future__ import annotations

from dataclasses import dataclass
from datetime import date, datetime
from typing import Optional
from urllib.parse import urlencode

from fastapi import APIRouter, Depends, Form, HTTPException, Query, Request
from fastapi.responses import HTMLResponse, RedirectResponse
from sqlalchemy.orm import selectinload
from sqlmodel import Session, select

from attendance_checks_service import alarm_reason_labels, sync_attendance_alarm
from attendance_checks_service import (
    verification_label as attendance_verification_label,
)
from auth import get_current_staff_user, require_attendance_check_editor
from database import commit_with_retry, get_session
from facility_settings_service import is_smart_hud_enabled
from models import (
    AttendanceAlarmState,
    AttendanceContactConfirmation,
    AttendanceRecord,
    AttendanceVerification,
    AttendanceVerificationHistory,
    AttendanceVerificationStatus,
    Child,
    ChildStatus,
    Classroom,
    DailyContactEntry,
)
from parent_notification_service import notify_attendance_confirmation_needed
from template_utils import create_templates
from time_utils import local_today, utc_now

router = APIRouter(prefix="/attendance-checks", tags=["attendance_checks"])
templates = create_templates()

LAYOUT_OPTIONS = [
    {"value": "flat", "label": "全園児を一覧"},
    {"value": "classroom", "label": "クラス別に表示"},
]

STATUS_FILTER_OPTIONS = [
    {"value": "all", "label": "すべて"},
    {"value": "present", "label": "出席のみ"},
    {"value": "absent", "label": "欠席のみ"},
    {"value": "private_absent", "label": "私用休み"},
    {"value": "sick_absent", "label": "病欠"},
    {"value": "unknown", "label": "未確認"},
    {"value": "alarm", "label": "アラームあり"},
]

VERIFICATION_OPTIONS = [
    {"value": AttendanceVerificationStatus.present.value, "label": "出席"},
    {"value": AttendanceVerificationStatus.private_absent.value, "label": "私用休み"},
    {"value": AttendanceVerificationStatus.sick_absent.value, "label": "病欠"},
    {"value": AttendanceVerificationStatus.unknown.value, "label": "不明"},
]

VALID_LAYOUTS = {option["value"] for option in LAYOUT_OPTIONS}
VALID_FILTERS = {option["value"] for option in STATUS_FILTER_OPTIONS}
VALID_VERIFICATION_KEYS = {option["value"] for option in VERIFICATION_OPTIONS}


@dataclass
class AttendanceCheckRow:
    child: Child
    classroom_name: str
    entry: Optional[DailyContactEntry]
    verification: Optional[AttendanceVerification]
    verification_key: str
    verification_label: str
    verification_updated_at: Optional[datetime]
    verification_updated_by_name: Optional[str]
    has_check_in: bool
    check_in_at: Optional[datetime]
    check_out_at: Optional[datetime]
    alarm_is_active: bool
    alarm_reasons: list[str]
    history_items: list[AttendanceVerificationHistory]
    contact_history: list[AttendanceContactConfirmation]
    contact_confirmation: Optional[AttendanceContactConfirmation]
    # 登園可能判定（改善案8）: 欠席連絡の症状・診断名からの参考値
    eligibility_level: str = "ok"
    eligibility_messages: Optional[list[str]] = None

    @property
    def attendance_state(self) -> str:
        if self.check_out_at:
            return "departed"
        if self.verification_key in {"private_absent", "sick_absent"}:
            return "absent"
        if self.has_check_in or self.verification_key == "present":
            return "present"
        return "pending"

    @property
    def hud_status(self) -> str:
        """スマートHUDの3色シグナル分類: 'danger' (赤), 'warning' (黄), 'success' (緑), 'pending' (灰)"""
        # 1. 危険・要対応（赤）: アラーム、発熱、体調要注意、未打刻・無連絡
        if self.alarm_is_active:
            return "danger"
        if self.eligibility_level in ("blocked", "review"):
            return "danger"
        if self.entry and self.entry.absence_temperature:
            try:
                if float(self.entry.absence_temperature) >= 37.5:
                    return "danger"
            except ValueError:
                pass
        if (
            self.attendance_state == "pending"
            and not self.entry
            and not self.contact_confirmation
        ):
            return "danger"

        # 2. 連絡済（黄）: 欠席連絡済（私用・病欠）、遅刻登園予定
        if self.attendance_state == "absent":
            return "warning"
        if self.entry and getattr(self.entry, "is_absent_contact", False):
            return "warning"
        if (
            self.contact_confirmation
            and self.contact_confirmation.status.value.endswith("absent")
        ):
            return "warning"
        if self.attendance_state == "pending" and (
            self.entry or self.contact_confirmation
        ):
            return "warning"

        # 3. 登園済・正常（緑）
        if self.has_check_in or self.verification_key == "present":
            return "success"

        return "pending"


def _parse_target_date(raw: Optional[str]) -> date:
    if not raw:
        return local_today()
    try:
        return date.fromisoformat(raw)
    except ValueError as exc:
        raise HTTPException(
            status_code=400, detail="日付は YYYY-MM-DD 形式で指定してください"
        ) from exc


def _parse_layout(raw: Optional[str]) -> str:
    if raw in VALID_LAYOUTS:
        return raw
    return "flat"


def _parse_filter(raw: Optional[str]) -> str:
    if raw in VALID_FILTERS:
        return raw
    return "all"


def _parse_optional_int(raw: Optional[str]) -> Optional[int]:
    if raw in (None, ""):
        return None
    try:
        return int(raw)
    except (TypeError, ValueError):
        return None


def _parse_status(raw: str) -> AttendanceVerificationStatus:
    if raw not in VALID_VERIFICATION_KEYS:
        raise HTTPException(status_code=400, detail="不正な出欠確認ステータスです")
    return AttendanceVerificationStatus(raw)


def _is_hx_request(request: Request) -> bool:
    return request.headers.get("HX-Request", "").lower() == "true"


def _build_redirect_url(
    *,
    target_day: date,
    selected_layout: str,
    selected_filter: str,
    selected_classroom_id: Optional[int],
    hud: Optional[str] = None,
    notice: Optional[str] = None,
) -> str:
    params = {
        "date": target_day.isoformat(),
        "layout": selected_layout,
        "filter": selected_filter,
    }
    if selected_classroom_id is not None:
        params["classroom_id"] = str(selected_classroom_id)
    if hud is not None:
        params["hud"] = hud
    if notice:
        params["notice"] = notice
    return f"/attendance-checks/?{urlencode(params)}"


def _load_rows(
    session: Session,
    *,
    target_day: date,
    selected_classroom_id: Optional[int],
) -> list[AttendanceCheckRow]:
    query = (
        select(Child)
        .options(selectinload(Child.classroom))
        .where(Child.status == ChildStatus.enrolled)
    )
    if selected_classroom_id is not None:
        query = query.where(Child.classroom_id == selected_classroom_id)
    enrolled_children = list(session.exec(query).all())
    enrolled_children.sort(
        key=lambda child: (
            child.classroom.display_order if child.classroom else 999,
            child.classroom.name if child.classroom else "クラス未設定",
            child.last_name_kana,
            child.first_name_kana,
            child.id or 0,
        )
    )

    child_ids = [child.id for child in enrolled_children if child.id is not None]
    if not child_ids:
        return []

    records = session.exec(
        select(AttendanceRecord).where(
            AttendanceRecord.attendance_date == target_day,
            AttendanceRecord.child_id.in_(child_ids),
        )
    ).all()
    entries = session.exec(
        select(DailyContactEntry)
        .options(selectinload(DailyContactEntry.parent_account))
        .where(
            DailyContactEntry.target_date == target_day,
            DailyContactEntry.child_id.in_(child_ids),
        )
    ).all()
    verifications = session.exec(
        select(AttendanceVerification).where(
            AttendanceVerification.target_date == target_day,
            AttendanceVerification.child_id.in_(child_ids),
        )
    ).all()
    histories = session.exec(
        select(AttendanceVerificationHistory)
        .where(
            AttendanceVerificationHistory.target_date == target_day,
            AttendanceVerificationHistory.child_id.in_(child_ids),
        )
        .order_by(
            AttendanceVerificationHistory.created_at.desc(),
            AttendanceVerificationHistory.id.desc(),
        )
    ).all()

    record_by_child_id = {record.child_id: record for record in records}
    entry_by_child_id = {entry.child_id: entry for entry in entries}
    verification_by_child_id = {
        verification.child_id: verification for verification in verifications
    }

    alarm_states = session.exec(
        select(AttendanceAlarmState).where(
            AttendanceAlarmState.target_date == target_day,
            AttendanceAlarmState.child_id.in_(child_ids),
        )
    ).all()
    alarm_by_child_id = {alarm.child_id: alarm for alarm in alarm_states}

    histories_by_child_id: dict[int, list[AttendanceVerificationHistory]] = {}
    for history in histories:
        bucket = histories_by_child_id.setdefault(history.child_id, [])
        if len(bucket) < 5:
            bucket.append(history)

    contacts_by_child_id: dict[int, list[AttendanceContactConfirmation]] = {}
    for contact in session.exec(
        select(AttendanceContactConfirmation)
        .where(
            AttendanceContactConfirmation.target_date == target_day,
            AttendanceContactConfirmation.child_id.in_(child_ids),
        )
        .order_by(AttendanceContactConfirmation.id.desc())
    ).all():
        contacts_by_child_id.setdefault(contact.child_id, []).append(contact)

    # 登園可能判定（改善案8）: 欠席連絡の体温・診断名から参考判定を生成。
    # 基準（解熱後日数・体温しきい値）は施設設定（FacilitySettings）で上書き可能。
    from attendance_eligibility_service import judge_attendance
    from facility_settings_service import get_facility_settings

    settings = get_facility_settings(session)
    try:
        caution_c = float(settings.fever_caution_c)
        review_c = float(settings.fever_review_c)
    except ValueError:
        caution_c, review_c = 37.5, 38.0
    return_days = max(0, settings.fever_return_days)

    eligibility_by_child_id: dict[int, dict[str, object]] = {}
    for entry in entries:
        is_sick = entry.contact_type.value == "absent_sick"
        if not is_sick:
            continue
        temperature_c = None
        if entry.absence_temperature:
            try:
                temperature_c = float(entry.absence_temperature)
            except ValueError:
                temperature_c = None
        diagnosis = entry.absence_diagnosis if is_sick else None
        result = judge_attendance(
            target_date=target_day,
            temperature_c=temperature_c,
            diagnosis=diagnosis,
            return_days=return_days,
            caution_c=caution_c,
            review_c=review_c,
        )
        eligibility_by_child_id[entry.child_id] = {
            "level": result.level,
            "messages": result.messages,
        }

    rows: list[AttendanceCheckRow] = []
    for child in enrolled_children:
        child_id = child.id or 0
        verification = verification_by_child_id.get(child_id)
        alarm_state = alarm_by_child_id.get(child_id)
        record = record_by_child_id.get(child_id)
        status_key = (
            verification.status.value
            if verification
            else AttendanceVerificationStatus.unknown.value
        )
        contact_history = contacts_by_child_id.get(child_id, [])
        latest_contact = contact_history[0] if contact_history else None
        rows.append(
            AttendanceCheckRow(
                child=child,
                classroom_name=child.classroom.name
                if child.classroom
                else "クラス未設定",
                entry=entry_by_child_id.get(child_id),
                eligibility_level=eligibility_by_child_id.get(child_id, {}).get(
                    "level", "ok"
                ),
                eligibility_messages=eligibility_by_child_id.get(child_id, {}).get(
                    "messages"
                ),
                verification=verification,
                verification_key=status_key,
                verification_label=attendance_verification_label(verification),
                verification_updated_at=verification.updated_at
                if verification
                else None,
                verification_updated_by_name=verification.updated_by_name
                if verification
                else None,
                has_check_in=bool(record and record.check_in_at is not None),
                check_in_at=record.check_in_at if record else None,
                check_out_at=record.check_out_at if record else None,
                alarm_is_active=bool(alarm_state and alarm_state.is_active),
                alarm_reasons=alarm_reason_labels(
                    alarm_state.reasons if alarm_state else None
                ),
                history_items=histories_by_child_id.get(child_id, []),
                contact_history=contact_history,
                contact_confirmation=latest_contact
                if latest_contact and latest_contact.action == "received"
                else None,
            )
        )
    return rows


def _matches_filter(row: AttendanceCheckRow, selected_filter: str) -> bool:
    if selected_filter == "all":
        return True
    if selected_filter == "alarm":
        return row.alarm_is_active
    if selected_filter == "present":
        return row.verification_key == AttendanceVerificationStatus.present.value
    if selected_filter == "absent":
        return row.verification_key in {
            AttendanceVerificationStatus.private_absent.value,
            AttendanceVerificationStatus.sick_absent.value,
        }
    if selected_filter == "private_absent":
        return row.verification_key == AttendanceVerificationStatus.private_absent.value
    if selected_filter == "sick_absent":
        return row.verification_key == AttendanceVerificationStatus.sick_absent.value
    if selected_filter == "unknown":
        return row.verification_key == AttendanceVerificationStatus.unknown.value
    return True


def _build_counts(rows: list[AttendanceCheckRow]) -> dict[str, int]:
    counts = {
        "present": 0,
        "private_absent": 0,
        "sick_absent": 0,
        "unknown": 0,
        "alarm": 0,
    }
    for row in rows:
        if row.verification_key in counts:
            counts[row.verification_key] += 1
        else:
            counts["unknown"] += 1
        if row.alarm_is_active:
            counts["alarm"] += 1
    return counts


def _group_rows(rows: list[AttendanceCheckRow]) -> list[dict[str, object]]:
    grouped: list[dict[str, object]] = []
    current_classroom: Optional[str] = None
    current_rows: list[AttendanceCheckRow] = []

    for row in rows:
        if current_classroom != row.classroom_name:
            if current_rows:
                grouped.append(
                    {"classroom_name": current_classroom, "rows": current_rows}
                )
            current_classroom = row.classroom_name
            current_rows = [row]
        else:
            current_rows.append(row)

    if current_rows:
        grouped.append({"classroom_name": current_classroom, "rows": current_rows})
    return grouped


def _build_page_context(
    *,
    request: Request,
    session: Session,
    current_user,
    target_day: date,
    selected_layout: str,
    selected_filter: str,
    selected_classroom_id: Optional[int],
    hud: Optional[str] = None,
    notice: Optional[str] = None,
) -> dict[str, object]:
    classrooms = session.exec(
        select(Classroom).order_by(Classroom.display_order, Classroom.id)
    ).all()
    scope_rows = _load_rows(
        session,
        target_day=target_day,
        selected_classroom_id=selected_classroom_id,
    )
    display_rows = [row for row in scope_rows if _matches_filter(row, selected_filter)]
    counts = _build_counts(scope_rows)

    # スマートHUDの判定と集計（改善案1: オプション対応）
    facility_hud_enabled = is_smart_hud_enabled(session)
    show_smart_hud = (hud == "1") if hud in ("0", "1") else facility_hud_enabled

    danger_rows = [row for row in display_rows if row.hud_status == "danger"]
    warning_rows = [row for row in display_rows if row.hud_status == "warning"]
    success_rows = [row for row in display_rows if row.hud_status == "success"]
    unconfirmed_present_rows = [
        row
        for row in display_rows
        if row.has_check_in
        and row.verification_key == AttendanceVerificationStatus.unknown.value
        and not row.alarm_is_active
    ]

    hud_metrics = {
        "danger_count": len(danger_rows),
        "warning_count": len(warning_rows),
        "success_count": len(success_rows),
        "unconfirmed_present_count": len(unconfirmed_present_rows),
        "is_all_confirmed": len(danger_rows) == 0 and counts["unknown"] == 0,
    }

    base_query_params = {
        "date": target_day.isoformat(),
        "layout": selected_layout,
        "filter": selected_filter,
        "classroom_id": selected_classroom_id or "",
    }
    return_query_params = dict(base_query_params)
    if hud is not None:
        return_query_params["hud"] = hud

    return {
        "request": request,
        "current_user": current_user,
        "target_date_value": target_day.isoformat(),
        "selected_layout": selected_layout,
        "selected_filter": selected_filter,
        "selected_classroom_id": selected_classroom_id,
        "selected_classroom_id_value": str(selected_classroom_id or ""),
        "layout_options": LAYOUT_OPTIONS,
        "status_filter_options": STATUS_FILTER_OPTIONS,
        "verification_options": VERIFICATION_OPTIONS,
        "classrooms": classrooms,
        "counts": counts,
        "show_smart_hud": show_smart_hud,
        "hud_param": "1" if show_smart_hud else "0",
        "hud_metrics": hud_metrics,
        "danger_rows": danger_rows,
        "warning_rows": warning_rows,
        "success_rows": success_rows,
        "unconfirmed_present_rows": unconfirmed_present_rows,
        "return_query_base": urlencode(base_query_params),
        "return_query": urlencode(return_query_params),
        "rows": display_rows,
        "grouped_rows": _group_rows(display_rows)
        if selected_layout == "classroom"
        else [],
        "action_message": {
            "contact_received": "電話・口頭連絡を記録し、アラームを再確認しました。",
            "punch_cancelled": "誤打刻を取り消し、理由と訂正者を記録しました。",
            "contact_revoked": "連絡受付を取り消し、アラームを再確認しました。",
            "parent_notified": "園児に紐づく保護者へ出欠確認の通知を送りました。",
            "parent_not_found": "通知先となる有効な保護者アカウントが見つかりませんでした。",
            "bulk_present_confirmed": "登園済みの園児の出席確認を一括で記録しました。",
        }.get(notice or "", ""),
    }


@router.get("/", response_class=HTMLResponse)
def attendance_checks_list(
    request: Request,
    target_date: Optional[str] = Query(default=None, alias="date"),
    layout: Optional[str] = Query(default="flat"),
    status_filter: Optional[str] = Query(default="all", alias="filter"),
    classroom_id: Optional[str] = Query(default=None),
    hud: Optional[str] = Query(default=None),
    notice: Optional[str] = Query(default=None),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    target_day = _parse_target_date(target_date)
    selected_layout = _parse_layout(layout)
    selected_filter = _parse_filter(status_filter)
    selected_classroom_id = _parse_optional_int(classroom_id)
    context = _build_page_context(
        request=request,
        session=session,
        current_user=current_user,
        target_day=target_day,
        selected_layout=selected_layout,
        selected_filter=selected_filter,
        selected_classroom_id=selected_classroom_id,
        hud=hud,
        notice=notice,
    )
    template_name = (
        "attendance_checks/_board.html"
        if _is_hx_request(request)
        else "attendance_checks/list.html"
    )
    return templates.TemplateResponse(request, template_name, context)


@router.get("/roster", response_class=HTMLResponse)
def attendance_roster(
    request: Request,
    target_date: Optional[str] = Query(None, alias="date"),
    classroom_id: Optional[str] = Query(None),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    day = _parse_target_date(target_date)
    selected = _parse_optional_int(classroom_id)
    rows = _load_rows(session, target_day=day, selected_classroom_id=selected)
    states = [
        ("present", "在園"),
        ("departed", "降園"),
        ("absent", "お休み"),
        ("pending", "未登園"),
    ]
    return templates.TemplateResponse(
        request,
        "attendance_checks/roster.html",
        {
            "current_user": current_user,
            "target_date_value": day.isoformat(),
            "classrooms": session.exec(
                select(Classroom).order_by(Classroom.display_order, Classroom.id)
            ).all(),
            "selected_classroom_id": selected,
            "groups": _group_rows(rows),
            "states": states,
            "totals": {
                key: sum(row.attendance_state == key for row in rows)
                for key, _ in states
            },
            "child_count": len(rows),
        },
        headers={"Cache-Control": "private, no-store"},
    )


@router.post("/{child_id}/contact-confirmation", response_class=HTMLResponse)
def record_contact_confirmation(
    request: Request,
    child_id: int,
    target_date: str = Form(..., alias="date"),
    action: str = Form("received"),
    status: str = Form(""),
    method: str = Form(""),
    note: str = Form(""),
    confirmation_id: Optional[int] = Form(None),
    layout: str = Form("flat"),
    status_filter: str = Form("all", alias="filter"),
    classroom_id: str = Form(""),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_attendance_check_editor(current_user)
    child = session.get(Child, child_id)
    if not child or child.status != ChildStatus.enrolled:
        raise HTTPException(404, "在籍中の園児が見つかりません")
    day = _parse_target_date(target_date)
    latest = session.exec(
        select(AttendanceContactConfirmation)
        .where(
            AttendanceContactConfirmation.child_id == child_id,
            AttendanceContactConfirmation.target_date == day,
        )
        .order_by(AttendanceContactConfirmation.id.desc())
    ).first()
    error = ""
    if not note.strip() or len(note.strip()) > 1000:
        error = "連絡内容または取消理由を1〜1000文字で入力してください。"
    elif action == "received":
        if status not in {"private_absent", "sick_absent"} or method not in {
            "phone",
            "in_person",
        }:
            error = "欠席理由と連絡方法を選択してください。"
    elif action == "revoked":
        if not latest or latest.action != "received" or latest.id != confirmation_id:
            error = "連絡受付が更新されています。最新の履歴を確認してください。"
        else:
            status, method = latest.status.value, latest.method
    else:
        error = "操作を確認してください。"
    if error:
        context = _build_page_context(
            request=request,
            session=session,
            current_user=current_user,
            target_day=day,
            selected_layout=_parse_layout(layout),
            selected_filter=_parse_filter(status_filter),
            selected_classroom_id=_parse_optional_int(classroom_id),
        )
        context["action_error"] = error
        return templates.TemplateResponse(
            request, "attendance_checks/list.html", context, status_code=400
        )
    session.add(
        AttendanceContactConfirmation(
            child_id=child_id,
            target_date=day,
            action=action,
            status=AttendanceVerificationStatus(status),
            method=method,
            note=note.strip(),
            recorded_by_name=current_user.name,
        )
    )
    session.flush()
    sync_attendance_alarm(session, child_id=child_id, target_date=day)
    commit_with_retry(session)
    return RedirectResponse(
        _build_redirect_url(
            target_day=day,
            selected_layout=_parse_layout(layout),
            selected_filter=_parse_filter(status_filter),
            selected_classroom_id=_parse_optional_int(classroom_id),
            notice="contact_received" if action == "received" else "contact_revoked",
        ),
        status_code=303,
    )


@router.post("/{child_id}/verification", response_class=HTMLResponse)
def update_attendance_verification(
    request: Request,
    child_id: int,
    target_date: str = Form(..., alias="date"),
    status: str = Form(...),
    layout: str = Form(default="flat"),
    status_filter: str = Form(default="all", alias="filter"),
    classroom_id: str = Form(default=""),
    hud: Optional[str] = Form(default=None),
    notify_parent: bool = Form(default=False),
    reason: str = Form(default=""),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_attendance_check_editor(current_user)

    child = session.get(Child, child_id)
    if not child:
        raise HTTPException(status_code=404, detail="園児が見つかりません")
    if child.status != ChildStatus.enrolled:
        raise HTTPException(status_code=400, detail="在籍中の園児のみ更新できます")

    target_day = _parse_target_date(target_date)
    selected_layout = _parse_layout(layout)
    selected_filter = _parse_filter(status_filter)
    selected_classroom_id = _parse_optional_int(classroom_id)
    next_status = _parse_status(status)
    now = utc_now()

    verification = session.exec(
        select(AttendanceVerification).where(
            AttendanceVerification.child_id == child_id,
            AttendanceVerification.target_date == target_day,
        )
    ).first()

    def result(notice=None):
        if _is_hx_request(request):
            context = _build_page_context(
                request=request,
                session=session,
                current_user=current_user,
                target_day=target_day,
                selected_layout=selected_layout,
                selected_filter=selected_filter,
                selected_classroom_id=selected_classroom_id,
                hud=hud,
                notice=notice,
            )
            return templates.TemplateResponse(
                request, "attendance_checks/_board.html", context
            )
        return RedirectResponse(
            url=_build_redirect_url(
                target_day=target_day,
                selected_layout=selected_layout,
                selected_filter=selected_filter,
                selected_classroom_id=selected_classroom_id,
                hud=hud,
                notice=notice,
            ),
            status_code=303,
        )

    previous_status = verification.status.value if verification else None
    if verification and verification.status == next_status:
        return result()
    if verification and not reason.strip():
        raise HTTPException(400, "訂正理由を入力してください。")
    if len(reason.strip()) > 500:
        raise HTTPException(400, "訂正理由は500文字以内で入力してください。")
    if not verification:
        verification = AttendanceVerification(
            child_id=child_id,
            target_date=target_day,
            status=next_status,
            updated_by_name=current_user.name,
            created_at=now,
            updated_at=now,
        )
    else:
        verification.status = next_status
        verification.updated_by_name = current_user.name
        verification.updated_at = now

    session.add(verification)
    history = AttendanceVerificationHistory(
        child_id=child_id,
        target_date=target_day,
        status=next_status,
        updated_by_name=current_user.name,
        reason=reason.strip() or None,
        previous_status=previous_status,
        actor_user_id=getattr(current_user, "user_id", None),
        created_at=now,
    )
    session.add(history)
    session.flush()

    notice = None
    if (
        previous_status is not None
        and next_status == AttendanceVerificationStatus.unknown
        and notify_parent
    ):
        notifications = notify_attendance_confirmation_needed(
            session,
            child=child,
            target_date=target_day,
            source_id=str(history.id),
            created_by_name=current_user.name,
            now=now,
        )
        notice = "parent_notified" if notifications else "parent_not_found"
    sync_attendance_alarm(
        session,
        child_id=child_id,
        target_date=target_day,
        verification=verification,
        now=now,
    )
    commit_with_retry(session)

    return result(notice)


@router.post("/bulk-contact-confirmation", response_class=HTMLResponse)
def bulk_contact_confirmation(
    child_ids: list[int] = Form(...),
    target_date: str = Form(..., alias="date"),
    layout: str = Form(default="flat"),
    status_filter: str = Form(default="all", alias="filter"),
    classroom_id: str = Form(default=""),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    """未確認の複数園児に対し、一括で出欠確認依頼（通知）を送信する。"""
    require_attendance_check_editor(current_user)
    if not child_ids:
        raise HTTPException(status_code=400, detail="対象の園児が選択されていません")

    day = _parse_target_date(target_date)
    now = utc_now()
    notified_count = 0

    for cid in child_ids:
        child = session.get(Child, cid)
        if not child or child.status != ChildStatus.enrolled:
            continue

        verification = session.exec(
            select(AttendanceVerification).where(
                AttendanceVerification.child_id == cid,
                AttendanceVerification.target_date == day,
            )
        ).first()

        if not verification:
            verification = AttendanceVerification(
                child_id=cid,
                target_date=day,
                status=AttendanceVerificationStatus.unknown,
                updated_by_name=current_user.name,
                created_at=now,
                updated_at=now,
            )
            session.add(verification)
            session.flush()

        history = AttendanceVerificationHistory(
            child_id=cid,
            target_date=day,
            status=AttendanceVerificationStatus.unknown,
            updated_by_name=current_user.name,
            reason="一括確認依頼",
            previous_status=verification.status.value if verification else None,
            actor_user_id=getattr(current_user, "user_id", None),
            created_at=now,
        )
        session.add(history)
        session.flush()

        notifications = notify_attendance_confirmation_needed(
            session,
            child=child,
            target_date=day,
            source_id=str(history.id),
            created_by_name=current_user.name,
            now=now,
        )
        if notifications:
            notified_count += 1

        sync_attendance_alarm(
            session,
            child_id=cid,
            target_date=day,
            verification=verification,
            now=now,
        )

    commit_with_retry(session)
    return RedirectResponse(
        url=_build_redirect_url(
            target_day=day,
            selected_layout=_parse_layout(layout),
            selected_filter=_parse_filter(status_filter),
            selected_classroom_id=_parse_optional_int(classroom_id),
            notice="parent_notified" if notified_count > 0 else "parent_not_found",
        ),
        status_code=303,
    )


@router.post("/quick-bulk-present", response_class=HTMLResponse)
def quick_bulk_present(
    request: Request,
    target_date: str = Form(..., alias="date"),
    classroom_id: str = Form(default=""),
    layout: str = Form(default="flat"),
    status_filter: str = Form(default="all", alias="filter"),
    hud: str = Form(default="1"),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    """登園打刻があり、目視確認が未確認かつアラームのない園児を一括で出席確定にする（スマートHUD機能）。"""
    require_attendance_check_editor(current_user)
    day = _parse_target_date(target_date)
    selected_classroom_id = _parse_optional_int(classroom_id)

    # 当日登園打刻のある在籍園児を取得
    query = (
        select(Child, AttendanceRecord)
        .join(AttendanceRecord, AttendanceRecord.child_id == Child.id)
        .where(
            Child.status == ChildStatus.enrolled,
            AttendanceRecord.attendance_date == day,
            AttendanceRecord.check_in_at.is_not(None),
        )
    )
    if selected_classroom_id is not None:
        query = query.where(Child.classroom_id == selected_classroom_id)

    results = session.exec(query).all()
    now = utc_now()
    updated_count = 0

    for child, _record in results:
        cid = child.id or 0
        alarm = session.exec(
            select(AttendanceAlarmState).where(
                AttendanceAlarmState.child_id == cid,
                AttendanceAlarmState.target_date == day,
            )
        ).first()
        if alarm and alarm.is_active:
            continue

        verification = session.exec(
            select(AttendanceVerification).where(
                AttendanceVerification.child_id == cid,
                AttendanceVerification.target_date == day,
            )
        ).first()

        # すでに確認済みならスキップ
        if verification and verification.status != AttendanceVerificationStatus.unknown:
            continue

        previous_status = verification.status.value if verification else None
        if not verification:
            verification = AttendanceVerification(
                child_id=cid,
                target_date=day,
                status=AttendanceVerificationStatus.present,
                updated_by_name=current_user.name,
                created_at=now,
                updated_at=now,
            )
        else:
            verification.status = AttendanceVerificationStatus.present
            verification.updated_by_name = current_user.name
            verification.updated_at = now

        session.add(verification)
        session.add(
            AttendanceVerificationHistory(
                child_id=cid,
                target_date=day,
                status=AttendanceVerificationStatus.present,
                updated_by_name=current_user.name,
                reason="スマートHUD一括出席確認",
                previous_status=previous_status,
                actor_user_id=getattr(current_user, "user_id", None),
                created_at=now,
            )
        )
        session.flush()
        sync_attendance_alarm(
            session, child_id=cid, target_date=day, verification=verification, now=now
        )
        updated_count += 1

    commit_with_retry(session)

    if _is_hx_request(request):
        context = _build_page_context(
            request=request,
            session=session,
            current_user=current_user,
            target_day=day,
            selected_layout=_parse_layout(layout),
            selected_filter=_parse_filter(status_filter),
            selected_classroom_id=selected_classroom_id,
            hud=hud,
            notice="bulk_present_confirmed",
        )
        return templates.TemplateResponse(
            request, "attendance_checks/_board.html", context
        )

    return RedirectResponse(
        url=_build_redirect_url(
            target_day=day,
            selected_layout=_parse_layout(layout),
            selected_filter=_parse_filter(status_filter),
            selected_classroom_id=selected_classroom_id,
            hud=hud,
            notice="bulk_present_confirmed",
        ),
        status_code=303,
    )
