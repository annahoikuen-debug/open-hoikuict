from fastapi import APIRouter, Depends, Form, HTTPException, Query, Request
from fastapi.responses import HTMLResponse, RedirectResponse, Response
from sqlmodel import Session, select

import parent_contact_fields as contact_fields
from auth import get_current_staff_user
from database import commit_with_retry, get_session
from facility_settings_service import (
    DEFAULTS as FACILITY_DEFAULTS,
)
from facility_settings_service import (
    get_board_qr_version,
    is_board_qr_enabled,
    record_change_history,
)
from guardian_hours import closing_time, parse_closing_time
from guardian_qr_service import generate_board_qr_token, generate_qr_svg
from health_check_service import run_facility_health_check
from models import (
    FacilitySettings,
    GuardianHoursAudit,
    GuardianHoursSetting,
    ParentContactFieldAudit,
    StaffSessionPolicyAudit,
)
from parent_contact_preview import render_preview
from staff_permissions import require_live_admin
from staff_session_settings import (
    get_staff_session_policy,
    parse_session_policy,
    save_staff_session_policy,
)
from template_utils import create_templates
from time_utils import utc_now

router = APIRouter(prefix="/settings", tags=["settings"])
templates = create_templates()


def _contact_fields_page(
    request,
    session,
    current_user,
    *,
    policy=None,
    revision=None,
    error="",
    status_code=200,
    saved=False,
    form=None,
):
    persisted, current_revision = contact_fields.get_policy(session)
    policy = policy if policy is not None else persisted
    rooms = contact_fields.classrooms(session)
    policy = contact_fields.policy_for_rooms(policy, rooms)
    form = form or {}
    preview_age = form.get("preview_age", "0")
    preview_class = form.get("preview_class", str(rooms[0].id) if rooms else "")
    preview_state = form.get("preview_state", "empty")
    group = preview_age if policy["mode"] == "age" else preview_class
    return templates.TemplateResponse(
        request,
        "settings/parent_contact_fields.html",
        {
            "current_user": current_user,
            "policy": policy,
            "groups": contact_fields.GROUPS,
            "tables": contact_fields.policy_groups(policy, rooms),
            "room_ids": contact_fields.room_revision(rooms),
            "revision": current_revision if revision is None else revision,
            "error": error,
            "saved": saved,
            "conflict": status_code == 409,
            "preview_age": preview_age,
            "preview_class": preview_class,
            "preview_state": preview_state,
            "preview_html": render_preview(templates, policy, group, preview_state),
            "latest": session.exec(
                select(ParentContactFieldAudit).order_by(
                    ParentContactFieldAudit.id.desc()
                )
            ).first(),
        },
        status_code=status_code,
        headers={"Cache-Control": "private, no-store"},
    )


@router.get("/parent-contact-fields", response_class=HTMLResponse)
def parent_contact_fields(
    request: Request,
    saved: bool = False,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_live_admin(session, current_user)
    return _contact_fields_page(request, session, current_user, saved=saved)


@router.post("/parent-contact-fields", response_class=HTMLResponse)
async def save_parent_contact_fields(
    request: Request,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    actor = require_live_admin(session, current_user)
    form = await request.form()
    previous, _ = contact_fields.get_policy(session)
    policy, revision = previous, form.get("revision", "")
    try:
        policy = contact_fields.parse_policy(
            form, previous, contact_fields.classrooms(session)
        )
        revision = int(revision)
        if form.get("action") == "preview":
            return _contact_fields_page(
                request,
                session,
                current_user,
                policy=policy,
                revision=revision,
                form=form,
            )
        if form.get("action") != "save":
            raise ValueError("保存またはプレビューを選んでください。")
        contact_fields.save_policy(session, policy, revision, actor)
    except (ValueError, HTTPException) as exc:
        session.rollback()
        return _contact_fields_page(
            request,
            session,
            current_user,
            policy=policy,
            revision=revision,
            form=form,
            error=str(exc.detail) if isinstance(exc, HTTPException) else str(exc),
            status_code=exc.status_code if isinstance(exc, HTTPException) else 400,
        )
    return RedirectResponse(
        "/settings/parent-contact-fields?saved=true",
        status_code=303,
        headers={"Cache-Control": "private, no-store"},
    )


@router.get("/guardian-hours", response_class=HTMLResponse)
def guardian_hours(
    request: Request,
    saved: bool = False,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_live_admin(session, current_user)
    return _hours_page(request, session, current_user, saved=saved)


def _hours_page(request, session, current_user, *, value=None, error="", saved=False):
    return templates.TemplateResponse(
        request,
        "settings/guardian_hours.html",
        {
            "current_user": current_user,
            "closing_time": value if value is not None else closing_time(session),
            "error": error,
            "saved": saved,
            "history": session.exec(
                select(GuardianHoursAudit)
                .order_by(GuardianHoursAudit.id.desc())
                .limit(10)
            ).all(),
        },
        status_code=400 if error else 200,
        headers={"Cache-Control": "private, no-store"},
    )


@router.post("/guardian-hours", response_class=HTMLResponse)
def save_guardian_hours(
    request: Request,
    closing: str = Form("", alias="closing_time"),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    actor = require_live_admin(session, current_user)
    try:
        value = parse_closing_time(closing)
    except ValueError as exc:
        return _hours_page(
            request, session, current_user, value=closing, error=str(exc)
        )
    previous = closing_time(session)
    setting = session.get(GuardianHoursSetting, 1) or GuardianHoursSetting()
    setting.closing_time, setting.updated_by_name, setting.updated_at = (
        value,
        actor.display_name,
        utc_now(),
    )
    session.add(setting)
    session.add(
        GuardianHoursAudit(
            previous_closing_time=previous,
            closing_time=value,
            changed_by_name=actor.display_name,
            changed_by_user_id=actor.id,
        )
    )
    commit_with_retry(session)
    return RedirectResponse("/settings/guardian-hours?saved=true", status_code=303)


def _board_checkin_url(request: Request, version: int) -> str:
    token = generate_board_qr_token(version)
    base_url = str(request.base_url).rstrip("/")
    return f"{base_url}/parent-portal/board-check-in?t={token}"


@router.get("/board-qr", response_class=HTMLResponse)
def board_qr_page(
    request: Request,
    saved: bool = False,
    reissued: bool = False,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_live_admin(session, current_user)
    enabled = is_board_qr_enabled(session)
    version = get_board_qr_version(session)
    checkin_url = _board_checkin_url(request, version)
    return templates.TemplateResponse(
        request,
        "settings/board_qr.html",
        {
            "current_user": current_user,
            "board_qr_enabled": enabled,
            "board_qr_version": version,
            "checkin_url": checkin_url,
            "saved": saved,
            "reissued": reissued,
        },
        headers={"Cache-Control": "private, no-store"},
    )


@router.get("/board-qr.svg")
def board_qr_svg(
    request: Request,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_live_admin(session, current_user)
    version = get_board_qr_version(session)
    checkin_url = _board_checkin_url(request, version)
    svg_str = generate_qr_svg(checkin_url, border=4)
    response = Response(content=svg_str, media_type="image/svg+xml")
    response.headers["Content-Disposition"] = (
        f'inline; filename="board-checkin-qr-v{version}.svg"'
    )
    response.headers["Cache-Control"] = "private, no-store"
    response.headers["Referrer-Policy"] = "no-referrer"
    return response


@router.post("/board-qr")
def update_board_qr_settings(
    request: Request,
    action: str = Form(...),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    actor = require_live_admin(session, current_user)
    settings = session.exec(
        select(FacilitySettings).where(FacilitySettings.id == 1)
    ).first()
    if settings is None:
        settings = FacilitySettings(id=1, **FACILITY_DEFAULTS)
        session.add(settings)
        session.flush()

    previous = {
        "board_qr_enabled": str(settings.board_qr_enabled),
        "board_qr_version": str(settings.board_qr_version),
    }

    if action == "toggle":
        settings.board_qr_enabled = not bool(settings.board_qr_enabled)
        redirect_target = "/settings/board-qr?saved=true"
    elif action == "reissue":
        settings.board_qr_version = int(settings.board_qr_version or 1) + 1
        redirect_target = "/settings/board-qr?reissued=true"
    else:
        return RedirectResponse("/settings/board-qr", status_code=303)

    settings.updated_at = utc_now()
    settings.updated_by_user_id = actor.id
    settings.updated_by_name = actor.display_name
    record_change_history(
        session,
        settings,
        previous,
        actor_name=actor.display_name,
        actor_user_id=actor.id,
    )
    commit_with_retry(session)
    return RedirectResponse(redirect_target, status_code=303)


@router.get("", response_class=HTMLResponse)
@router.get("/", response_class=HTMLResponse, include_in_schema=False)
def settings_index(request: Request, current_user=Depends(get_current_staff_user)):
    import os

    from restore_control import enabled

    origin = os.getenv("HOIKUICT_CLASS_KIOSK_ORIGIN", "").rstrip("/")
    kiosk_url = (
        origin + "/settings/class-kiosk/"
        if os.getenv("HOIKUICT_CLASS_KIOSK_ENABLED") == "1" and origin
        else None
    )
    return templates.TemplateResponse(
        request,
        "settings/index.html",
        {
            "current_user": current_user,
            "restore_enabled": enabled(),
            "class_kiosk_admin_url": kiosk_url,
        },
        headers={"Cache-Control": "private, no-store"},
    )


def _session_page(
    request,
    session,
    current_user,
    *,
    values=None,
    error="",
    status_code=200,
    saved=False,
):
    policy = get_staff_session_policy(session)
    persisted = {
        "idle_value": str(
            policy.idle_minutes // 60
            if policy.idle_minutes % 60 == 0
            else policy.idle_minutes
        ),
        "idle_unit": "hours" if policy.idle_minutes % 60 == 0 else "minutes",
        "absolute_hours": str(policy.absolute_hours),
    }
    latest = session.exec(
        select(StaffSessionPolicyAudit).order_by(
            StaffSessionPolicyAudit.changed_at.desc(),
            StaffSessionPolicyAudit.id.desc(),
        )
    ).first()
    return templates.TemplateResponse(
        request,
        "settings/staff_sessions.html",
        {
            "current_user": current_user,
            "values": values if values is not None else persisted,
            "persisted": persisted,
            "error": error,
            "saved": saved,
            "latest": latest,
        },
        status_code=status_code,
        headers={"Cache-Control": "private, no-store"},
    )


@router.get("/staff-sessions", response_class=HTMLResponse)
def staff_sessions(
    request: Request,
    saved: bool = False,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_live_admin(session, current_user)
    return _session_page(request, session, current_user, saved=saved)


@router.post("/staff-sessions", response_class=HTMLResponse)
def save_staff_sessions(
    request: Request,
    idle_value: str = Form(""),
    idle_unit: str = Form(""),
    absolute_hours: str = Form(""),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    actor = require_live_admin(session, current_user)
    try:
        policy = parse_session_policy(idle_value, idle_unit, absolute_hours)
    except ValueError as exc:
        return _session_page(
            request,
            session,
            current_user,
            values={
                "idle_value": idle_value,
                "idle_unit": idle_unit,
                "absolute_hours": absolute_hours,
            },
            error=str(exc),
            status_code=400,
        )
    save_staff_session_policy(session, policy, actor)
    return RedirectResponse(
        "/settings/staff-sessions?saved=true",
        status_code=303,
        headers={"Cache-Control": "private, no-store"},
    )


@router.get("/health-check", response_class=HTMLResponse)
def facility_health_check_page(
    request: Request,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    """施設・園の初期設定ヘルスチェック診断画面 (P1-1)。"""
    result = run_facility_health_check(session)
    return templates.TemplateResponse(
        request,
        "settings/health_check.html",
        {
            "request": request,
            "current_user": current_user,
            "health": result,
        },
        headers={"Cache-Control": "private, no-store"},
    )


from models import UserOnboardingState


@router.get("/health-check/api")
def facility_health_check_api(
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    """施設・園の初期設定ヘルスチェック結果をJSONで返す (P1-1)。"""
    return run_facility_health_check(session)


@router.post("/tour/complete")
def complete_onboarding_tour(
    tour_key: str = Form(default="staff_console_tour"),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    """職員オンボーディングツアーの完了状態をDBに永続化する (P1-2)。"""
    user_id = getattr(current_user, "user_id", None)
    staff_name = getattr(current_user, "name", "職員")

    state = None
    if user_id:
        state = session.exec(
            select(UserOnboardingState).where(
                UserOnboardingState.user_id == user_id,
                UserOnboardingState.tour_key == tour_key,
            )
        ).first()
    elif staff_name:
        state = session.exec(
            select(UserOnboardingState).where(
                UserOnboardingState.staff_name == staff_name,
                UserOnboardingState.tour_key == tour_key,
            )
        ).first()

    now = utc_now()
    if state:
        state.is_completed = True
        state.completed_at = now
        session.add(state)
    else:
        new_state = UserOnboardingState(
            user_id=user_id,
            staff_name=staff_name,
            tour_key=tour_key,
            is_completed=True,
            completed_at=now,
        )
        session.add(new_state)

    commit_with_retry(session)
    return {"status": "ok", "tour_key": tour_key, "is_completed": True}


@router.get("/tour/status")
def get_onboarding_tour_status(
    tour_key: str = Query(default="staff_console_tour"),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    """職員オンボーディングツアーの完了状態を取得する (P1-2)。"""
    user_id = getattr(current_user, "user_id", None)
    staff_name = getattr(current_user, "name", "職員")

    state = None
    if user_id:
        state = session.exec(
            select(UserOnboardingState).where(
                UserOnboardingState.user_id == user_id,
                UserOnboardingState.tour_key == tour_key,
            )
        ).first()
    elif staff_name:
        state = session.exec(
            select(UserOnboardingState).where(
                UserOnboardingState.staff_name == staff_name,
                UserOnboardingState.tour_key == tour_key,
            )
        ).first()

    return {
        "tour_key": tour_key,
        "is_completed": bool(state and state.is_completed),
        "completed_at": state.completed_at.isoformat()
        if state and state.completed_at
        else None,
    }


@router.post("/tour/reset")
def reset_onboarding_tour(
    tour_key: str = Form(default="staff_console_tour"),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    """オンボーディングツアーを再表示するために完了状態をリセットする (P1-2)。"""
    user_id = getattr(current_user, "user_id", None)
    staff_name = getattr(current_user, "name", "職員")

    state = None
    if user_id:
        state = session.exec(
            select(UserOnboardingState).where(
                UserOnboardingState.user_id == user_id,
                UserOnboardingState.tour_key == tour_key,
            )
        ).first()
    elif staff_name:
        state = session.exec(
            select(UserOnboardingState).where(
                UserOnboardingState.staff_name == staff_name,
                UserOnboardingState.tour_key == tour_key,
            )
        ).first()

    if state:
        state.is_completed = False
        session.add(state)
        commit_with_retry(session)

    return {"status": "ok", "tour_key": tour_key, "is_completed": False}


@router.get("/diagnostics-pack")
def download_diagnostics_pack(
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
) -> Response:
    """管理者向けに PII を除外した匿名化診断パック ZIP をダウンロードする。"""
    require_live_admin(session, current_user)
    from support_diagnostics import build_diagnostics_zip

    payload = build_diagnostics_zip(session)
    filename = f"open_hoikuict_diagnostics_{utc_now().strftime('%Y%m%d_%H%M%S')}.zip"
    return Response(
        content=payload,
        media_type="application/zip",
        headers={"Content-Disposition": f'attachment; filename="{filename}"'},
    )


# ---------------------------------------------------------------------------
# 統合初期セットアップウィザード (#3 初期セットアップ簡素化)
# ---------------------------------------------------------------------------

STANDARD_CLASSROOMS: tuple[tuple[str, int], ...] = (
    ("ひよこ組（0歳児）", 1),
    ("りす組（1歳児）", 2),
    ("うさぎ組（2歳児）", 3),
    ("ぱんだ組（3歳児）", 4),
    ("きりん組（4歳児）", 5),
    ("ぞう組（5歳児）", 6),
)


def _setup_wizard_context(
    request: Request,
    session: Session,
    current_user,
    *,
    step: int = 1,
    saved_msg: str = "",
    error_msg: str = "",
) -> dict:
    from cache_service import invalidate_classrooms_cache  # noqa: F401
    from models import Child, ChildStatus, Classroom, User
    from shift_schedule.services.facility import (
        get_or_create_settings as get_shift_facility,
    )
    from shift_schedule.store import SqlModelShiftRepository

    step = max(1, min(4, int(step)))
    facility_settings = session.exec(
        select(FacilitySettings).where(FacilitySettings.id == 1)
    ).first()
    if facility_settings is None:
        facility_settings = FacilitySettings(
            id=1, **FACILITY_DEFAULTS, updated_at=utc_now()
        )
        session.add(facility_settings)
        commit_with_retry(session)
        session.refresh(facility_settings)

    shift_repo = SqlModelShiftRepository(session)
    shift_facility = get_shift_facility(shift_repo)
    classrooms = session.exec(
        select(Classroom).order_by(Classroom.display_order, Classroom.id)
    ).all()
    active_staff = session.exec(
        select(User)
        .where(User.is_active == True)
        .order_by(User.staff_sort_order, User.display_name)  # noqa: E712
    ).all()
    enrolled_children_count = len(
        session.exec(select(Child.id).where(Child.status == ChildStatus.enrolled)).all()
    )
    guardian_close = closing_time(session)

    checks = {
        "facility": bool(
            shift_facility.day_open
            and shift_facility.day_close
            and shift_facility.capacity
        ),
        "classrooms": len(classrooms) > 0,
        "staff": len(active_staff) > 0,
        "children": enrolled_children_count > 0,
    }
    completed_count = sum(1 for v in checks.values() if v)
    return {
        "request": request,
        "current_user": current_user,
        "step": step,
        "saved_msg": saved_msg,
        "error_msg": error_msg,
        "facility_settings": facility_settings,
        "shift_facility": shift_facility,
        "guardian_close": guardian_close,
        "classrooms": classrooms,
        "active_staff": active_staff,
        "enrolled_children_count": enrolled_children_count,
        "checks": checks,
        "completed_count": completed_count,
    }


@router.get("/setup-wizard", response_class=HTMLResponse)
def setup_wizard_view(
    request: Request,
    step: int = Query(1, ge=1, le=4),
    msg: str = Query(""),
    err: str = Query(""),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    """施設・クラス・職員・園児名簿を一気通貫で設定する初期セットアップウィザード。"""
    require_live_admin(session, current_user)
    ctx = _setup_wizard_context(
        request, session, current_user, step=step, saved_msg=msg, error_msg=err
    )
    return templates.TemplateResponse(
        request,
        "settings/setup_wizard.html",
        ctx,
        headers={"Cache-Control": "private, no-store"},
    )


@router.post("/setup-wizard/facility")
def setup_wizard_save_facility(
    request: Request,
    day_open: str = Form("07:30"),
    day_close: str = Form("19:30"),
    final_pickup_time: str = Form("18:30"),
    supplementary_meal_time: str = Form("18:30"),
    capacity: int = Form(60),
    staffing_standard_key: str = Form("national_min"),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    """Step 1: 施設基本情報・開所時間・配置基準を統合保存する。"""
    from urllib.parse import quote

    from facility_settings_service import parse_hhmm
    from shift_schedule.services.facility import (
        update_settings as update_shift_facility,
    )
    from shift_schedule.store import SqlModelShiftRepository

    actor = require_live_admin(session, current_user)
    try:
        parse_hhmm(day_open, "開所時刻")
        parse_hhmm(day_close, "閉所時刻")
        parse_hhmm(final_pickup_time, "お迎え最終時刻")
        parse_hhmm(supplementary_meal_time, "補食判定時刻")
        close_parsed = parse_closing_time(day_close)
    except ValueError as exc:
        return RedirectResponse(
            f"/settings/setup-wizard?step=1&err={quote(str(exc))}",
            status_code=303,
        )

    fs = session.exec(select(FacilitySettings).where(FacilitySettings.id == 1)).first()
    if fs is None:
        fs = FacilitySettings(id=1, **FACILITY_DEFAULTS, updated_at=utc_now())
    previous_fs = {
        "final_pickup_time": fs.final_pickup_time,
        "supplementary_meal_time": fs.supplementary_meal_time,
    }
    fs.final_pickup_time = final_pickup_time
    fs.supplementary_meal_time = supplementary_meal_time
    fs.updated_at = utc_now()
    session.add(fs)

    gs = session.exec(
        select(GuardianHoursSetting).where(GuardianHoursSetting.id == 1)
    ).first()
    if gs is None:
        gs = GuardianHoursSetting(id=1, closing_time=close_parsed, updated_at=utc_now())
    else:
        gs.closing_time = close_parsed
        gs.updated_at = utc_now()
    session.add(gs)

    shift_repo = SqlModelShiftRepository(session)
    update_shift_facility(
        shift_repo,
        day_open=day_open,
        day_close=day_close,
        capacity=max(1, capacity),
        staffing_standard_key=staffing_standard_key,
    )
    record_change_history(
        session,
        fs,
        previous_fs,
        actor_name=actor.display_name,
        actor_user_id=actor.id,
    )
    commit_with_retry(session)
    return RedirectResponse(
        f"/settings/setup-wizard?step=2&msg={quote('園の基本設定を保存しました。次はクラスを設定しましょう。')}",
        status_code=303,
    )


@router.post("/setup-wizard/classrooms")
def setup_wizard_save_classrooms(
    action: str = Form("add_one"),
    classroom_name: str = Form(""),
    display_order: int = Form(10),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    """Step 2: 標準6クラス一括追加または個別クラス追加。"""
    from urllib.parse import quote

    from cache_service import invalidate_classrooms_cache
    from models import Classroom

    require_live_admin(session, current_user)
    added = 0
    if action == "preset":
        existing_names = {c.name for c in session.exec(select(Classroom)).all()}
        for name, order in STANDARD_CLASSROOMS:
            if name not in existing_names:
                session.add(
                    Classroom(name=name, display_order=order, updated_at=utc_now())
                )
                added += 1
        commit_with_retry(session)
        invalidate_classrooms_cache()
        msg = (
            f"標準クラスを {added} 件追加しました。"
            if added
            else "標準クラスはすでに登録済みです。"
        )
        return RedirectResponse(
            f"/settings/setup-wizard?step=2&msg={quote(msg)}", status_code=303
        )

    name_clean = classroom_name.strip()
    if not name_clean:
        return RedirectResponse(
            f"/settings/setup-wizard?step=2&err={quote('クラス名を入力してください。')}",
            status_code=303,
        )
    if session.exec(select(Classroom).where(Classroom.name == name_clean)).first():
        return RedirectResponse(
            f"/settings/setup-wizard?step=2&err={quote('同じ名前のクラスがすでに存在します。')}",
            status_code=303,
        )

    session.add(
        Classroom(
            name=name_clean, display_order=max(1, display_order), updated_at=utc_now()
        )
    )
    commit_with_retry(session)
    invalidate_classrooms_cache()
    return RedirectResponse(
        f"/settings/setup-wizard?step=2&msg={quote(f'クラス「{name_clean}」を追加しました。')}",
        status_code=303,
    )


@router.post("/setup-wizard/staff")
def setup_wizard_add_staff(
    display_name: str = Form(...),
    email: str = Form(...),
    staff_role: str = Form("can_edit"),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    """Step 3: 最小入力（氏名・メール・役割）で職員を即時追加する。"""
    from urllib.parse import quote

    from models import User

    require_live_admin(session, current_user)
    name_clean = display_name.strip()
    email_clean = email.strip()
    if not name_clean or not email_clean or "@" not in email_clean:
        return RedirectResponse(
            f"/settings/setup-wizard?step=3&err={quote('氏名と有効なメールアドレスを入力してください。')}",
            status_code=303,
        )
    if session.exec(select(User).where(User.email == email_clean)).first():
        return RedirectResponse(
            f"/settings/setup-wizard?step=3&err={quote('このメールアドレスはすでに登録されています。')}",
            status_code=303,
        )
    role_clean = (
        staff_role if staff_role in {"admin", "can_edit", "view_only"} else "can_edit"
    )
    session.add(
        User(
            display_name=name_clean,
            email=email_clean,
            staff_role=role_clean,
            can_manage_child_records=role_clean in {"admin", "can_edit"},
            provisioning_source="manual",
            staff_sort_order=100,
            is_calendar_admin=role_clean == "admin",
            is_active=True,
        )
    )
    commit_with_retry(session)
    return RedirectResponse(
        f"/settings/setup-wizard?step=3&msg={quote(f'職員「{name_clean}」を登録しました。')}",
        status_code=303,
    )
