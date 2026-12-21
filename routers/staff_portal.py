from __future__ import annotations

import logging
import os
from datetime import datetime
from typing import Optional

from fastapi import APIRouter, Depends, Query, Request
from fastapi.responses import HTMLResponse, RedirectResponse
from sqlalchemy.orm import selectinload
from sqlmodel import Session, select

from auth import get_optional_current_staff_user, parent_auth_is_local_password
from calendar_service import localize_datetime
from database import get_session
from facility_settings_service import get_simple_mode_tiles, is_simple_mode_enabled
from models import (
    ChildProfileChangeRequest,
    ChildProfileChangeRequestStatus,
    DocumentReviewRequest,
    Notice,
    NoticeStatus,
    User,
)
from parent_auth import list_pending_parent_registrations
from plan_docs.auth_adapter import DEFAULT_NURSERY_REF
from plan_docs.contracts import DOCUMENT_TYPE_LABELS
from plan_docs.services.review_notifications import (
    REVIEW_OUTCOME,
    list_pending_review_documents,
    list_review_notifications,
)
from staff_portal_service import (
    build_attendance_summaries,
    build_schedule_items,
    build_timeline_messages,
    build_unanswered_survey_items,
    classroom_scope,
    format_portal_date,
    greeting_for,
    next_schedule_item,
)
from template_utils import create_templates
from time_utils import local_now, utc_now

router = APIRouter(tags=["staff-portal"])
templates = create_templates()
logger = logging.getLogger(__name__)


def _no_store(response):
    response.headers["Cache-Control"] = "private, no-store"
    return response


def build_next_action_recommendation(local_current: datetime) -> dict[str, object]:
    """時間帯連動のネクスト・アクション案内（改善案9: デイリールーチン・コマンドバー）"""
    hour = local_current.hour
    minute = local_current.minute
    time_float = hour + minute / 60.0

    if 7.0 <= time_float < 10.0:
        return {
            "phase": "morning",
            "time_badge": "07:00〜10:00 朝の登園・点呼時間帯",
            "icon": "🌅",
            "headline": "朝の点呼と出欠・体温突合を行いましょう",
            "primary_action": {
                "title": "出欠確認（スマートHUD）を開く",
                "url": "/attendance-checks/",
                "badge": "最優先点呼",
                "desc": "登園打刻と保護者連絡の自動突合・一括出席確定",
            },
            "secondary_actions": [
                {"title": "日次連絡の確認", "url": "/daily-contacts/"},
                {"title": "登降園打刻", "url": "/attendance/"},
            ],
        }
    elif 10.0 <= time_float < 12.5:
        return {
            "phase": "daytime",
            "time_badge": "10:00〜12:30 午前活動・給食配膳時間帯",
            "icon": "🏃",
            "headline": "体調変化の確認と給食配膳・アレルギーチェックを行いましょう",
            "primary_action": {
                "title": "日次連絡・健康確認を開く",
                "url": "/daily-contacts/",
                "badge": "健康確認",
                "desc": "保護者からの体調特記・アレルギー除去食の確認",
            },
            "secondary_actions": [
                {"title": "出欠確認（未確認チェック）", "url": "/attendance-checks/"},
                {"title": "健康管理・与薬", "url": "/health"},
            ],
        }
    elif 12.5 <= time_float < 15.0:
        return {
            "phase": "nap",
            "time_badge": "12:30〜15:00 午睡・連絡帳作成時間帯",
            "icon": "💤",
            "headline": "定期午睡チェック（SIDS予防）と連絡帳返信を行いましょう",
            "primary_action": {
                "title": "健康・午睡チェックを開く",
                "url": "/nap-checks",
                "badge": "定期記録",
                "desc": "5分ごとの体位・呼吸記録・一括検温登録",
            },
            "secondary_actions": [
                {"title": "連絡帳の返信作成", "url": "/daily-contacts/"},
                {"title": "指導計画（月案/週案）", "url": "/plans/"},
            ],
        }
    elif 15.0 <= time_float < 20.0:
        return {
            "phase": "evening",
            "time_badge": "15:00〜20:00 お迎え・降園ラッシュ時間帯",
            "icon": "🌆",
            "headline": "お迎え申告の確認と降園打刻・延長保育集計を行いましょう",
            "primary_action": {
                "title": "登降園管理（降園打刻）を開く",
                "url": "/attendance/",
                "badge": "降園受付",
                "desc": "お迎え予定の照合・QR降園打刻・延長保育発生チェック",
            },
            "secondary_actions": [
                {"title": "延長保育料金の確認", "url": "/extended-care-fees/"},
                {"title": "明日の予定カレンダー", "url": "/calendar"},
            ],
        }
    else:
        return {
            "phase": "night",
            "time_badge": "閉園・翌日準備時間帯",
            "icon": "🌙",
            "headline": "明日の登園予定・行事と引き継ぎ事項を確認しましょう",
            "primary_action": {
                "title": "カレンダー・行事予定を開く",
                "url": "/calendar",
                "badge": "事前確認",
                "desc": "明日の行事・職員シフト・出勤予定の確認",
            },
            "secondary_actions": [
                {"title": "職員ルーム（引き継ぎ）", "url": "/staff-rooms/"},
                {"title": "出欠確認（事前準備）", "url": "/attendance-checks/"},
            ],
        }


def _build_tile_badges(
    session: Session, staff_user: User, target_date, now
) -> dict[str, int]:
    """ダッシュボードタイルごとの未読・未処理件数バッジを集計する。

    新規テーブル・スキーマ変更は行わず、既存のクエリ結果のみを利用する。
    """
    badges: dict[str, int] = {}

    # 要確認：出欠点呼・要調査園児・未回答アンケート
    attendance_attention_count = 0
    try:
        summaries = build_attendance_summaries(
            session,
            [],
            target_date,
            attention_limit=0,
        )
        attendance_attention_count = sum(
            getattr(item, "attention_count", 0) for item in summaries
        )
    except Exception:
        attendance_attention_count = 0

    try:
        survey_pending_count = 0
        _, survey_pending_count = build_unanswered_survey_items(
            session, staff_user, now
        )
    except Exception:
        survey_pending_count = 0

    badges["attendance_checks"] = attendance_attention_count
    badges["attention"] = attendance_attention_count + survey_pending_count

    # お知らせ：未読の計画文書・児童票通知
    try:
        nursery_ref = os.getenv("HOIKU_NURSERY_REF", DEFAULT_NURSERY_REF)
        plan_notifications = list_review_notifications(
            session,
            recipient_user_id=staff_user.id,
            nursery_ref=nursery_ref,
        )
        badges["notices"] = sum(
            1 for notification in plan_notifications if notification.read_at is None
        )
    except Exception:
        badges["notices"] = 0

    # 文書確認：差し戻しありの文書確認依頼
    try:
        returned_document_reviews = session.exec(
            select(DocumentReviewRequest).where(
                DocumentReviewRequest.requested_by_user_id == staff_user.id,
                DocumentReviewRequest.status == "returned",
                DocumentReviewRequest.return_acknowledged_at.is_(None),
            )
        ).all()
        badges["document_reviews"] = len(returned_document_reviews)
    except Exception:
        badges["document_reviews"] = 0

    # 承認待ち：管理者のみ
    if staff_user.staff_role == "admin":
        try:
            pending_notices = session.exec(
                select(Notice).where(Notice.status == NoticeStatus.pending_approval)
            ).all()
        except Exception:
            pending_notices = []
        try:
            pending_child_change_requests = session.exec(
                select(ChildProfileChangeRequest).where(
                    ChildProfileChangeRequest.status
                    == ChildProfileChangeRequestStatus.pending
                )
            ).all()
        except Exception:
            pending_child_change_requests = []
        badges["settings"] = len(pending_notices) + len(pending_child_change_requests)
    else:
        badges["settings"] = 0

    # その他のタイルは 0 件扱い（既存情報源がないため）
    for key in (
        "attendance",
        "daily_contacts",
        "health",
        "plans",
        "calendar",
        "staff_rooms",
        "children",
        "child_records",
        "staff_users",
        "billing",
        "reports",
    ):
        badges.setdefault(key, 0)

    return badges


def _render_login_prompt(request: Request):
    current = local_now()
    response = templates.TemplateResponse(
        request,
        "portal/login_prompt.html",
        {
            "request": request,
            "current_time": current.strftime("%H:%M"),
            "timezone_name": "Asia/Tokyo",
        },
    )
    return _no_store(response)


def _render_staff_home(
    request: Request,
    *,
    current_user,
    staff_user: User,
    session: Session,
    scope: str,
    simple: Optional[str] = None,
):
    now = utc_now()
    local_current = localize_datetime(now, staff_user.timezone)
    target_date = local_current.date()
    show_all = scope == "all"

    assignment_views = []
    classrooms = []
    attendance_summaries = []
    schedule_items = []
    timeline_messages = []
    attendance_error = ""
    schedule_error = ""
    attention_error = ""
    timeline_error = ""
    plan_notification_error = ""
    approval_queue_errors = []
    schedule_remaining_count = 0
    survey_pending_count = 0
    plan_notifications = []
    pending_plan_documents = []
    pending_notices = []
    pending_child_change_requests = []
    pending_parent_registrations = []
    returned_document_reviews = []
    returned_review_error = ""

    try:
        classrooms, assignment_views = classroom_scope(
            session,
            staff_user,
            target_date,
            show_all=show_all,
        )
        if staff_user.staff_role == "admin" and not assignment_views:
            show_all = True
        attendance_summaries = build_attendance_summaries(
            session,
            classrooms[:3] if not show_all else classrooms,
            target_date,
            attention_limit=0,
        )
    except Exception:
        logger.exception(
            "staff portal attendance load failed",
            extra={"staff_user_id": str(staff_user.id)},
        )
        attendance_error = "出席情報を取得できませんでした。再読み込みしてください。"

    try:
        schedule_items, schedule_remaining_count = build_schedule_items(
            session,
            staff_user,
            target_date,
            now,
        )
    except Exception:
        logger.exception(
            "staff portal schedule load failed",
            extra={"staff_user_id": str(staff_user.id)},
        )
        schedule_error = "予定を取得できませんでした。再読み込みしてください。"

    try:
        _survey_items, survey_pending_count = build_unanswered_survey_items(
            session,
            staff_user,
            now,
        )
    except Exception:
        logger.exception(
            "staff portal attention load failed",
            extra={"staff_user_id": str(staff_user.id)},
        )
        attention_error = "要確認情報を取得できませんでした。再読み込みしてください。"

    try:
        timeline_messages = build_timeline_messages(session)
    except Exception:
        logger.exception(
            "staff portal timeline load failed",
            extra={"staff_user_id": str(staff_user.id)},
        )
        timeline_error = "タイムラインを取得できませんでした。再読み込みしてください。"

    try:
        nursery_ref = os.getenv("HOIKU_NURSERY_REF", DEFAULT_NURSERY_REF)
        plan_notifications = list_review_notifications(
            session,
            recipient_user_id=staff_user.id,
            nursery_ref=nursery_ref,
        )
        if staff_user.staff_role == "admin":
            pending_plan_documents = list_pending_review_documents(
                session,
                nursery_ref=nursery_ref,
            )
            # Review requests are represented by the authoritative queue above.
            plan_notifications = [
                notification
                for notification in plan_notifications
                if notification.notification_kind == REVIEW_OUTCOME
            ]
    except Exception:
        logger.exception(
            "staff portal plan notification load failed",
            extra={"staff_user_id": str(staff_user.id)},
        )
        plan_notification_error = (
            "帳票通知を取得できませんでした。再読み込みしてください。"
        )
        if staff_user.staff_role == "admin":
            approval_queue_errors.append(plan_notification_error)

    try:
        returned_document_reviews = session.exec(
            select(DocumentReviewRequest).where(
                DocumentReviewRequest.requested_by_user_id == staff_user.id,
                DocumentReviewRequest.status == "returned",
                DocumentReviewRequest.return_acknowledged_at.is_(None),
            )
        ).all()
    except Exception:
        logger.exception(
            "staff portal returned document reviews load failed",
            extra={"staff_user_id": str(staff_user.id)},
        )
        returned_review_error = "文書の確認依頼の差し戻し情報を取得できませんでした。再読み込みしてください。"

    returned_documents = []
    other_plan_notifications = []
    for notification in plan_notifications:
        if (
            notification.notification_kind == REVIEW_OUTCOME
            and notification.decision_status == "rejected"
        ):
            returned_documents.append(
                {
                    "kind_label": "計画文書・児童票",
                    "title": notification.document_title,
                    "decided_by_name": notification.decided_by_name
                    or notification.requested_by_name,
                    "note": notification.decision_comment,
                    "returned_at": notification.created_at,
                    "open_action": f"/plans/notifications/{notification.id}/open",
                    "dismiss_url": f"/plans/notifications/{notification.id}/dismiss",
                }
            )
        else:
            other_plan_notifications.append(notification)
    plan_notifications = other_plan_notifications
    for item in returned_document_reviews:
        returned_documents.append(
            {
                "kind_label": "文書の確認依頼",
                "title": item.title,
                "decided_by_name": item.decided_by_name or "管理者",
                "note": item.decision_note,
                "returned_at": item.decided_at or item.created_at,
                "url": f"/document-reviews/{item.id}",
                "dismiss_url": f"/document-reviews/{item.id}/dismiss-return",
            }
        )
    returned_documents.sort(key=lambda item: item["returned_at"], reverse=True)

    if staff_user.staff_role == "admin":
        try:
            pending_notices = session.exec(
                select(Notice)
                .options(selectinload(Notice.workflow_actions))
                .where(Notice.status == NoticeStatus.pending_approval)
                .order_by(Notice.updated_at.desc())
            ).all()
        except Exception:
            logger.exception(
                "staff portal notice approval queue load failed",
                extra={"staff_user_id": str(staff_user.id)},
            )
            approval_queue_errors.append("お知らせの承認依頼を取得できませんでした。")

        try:
            pending_child_change_requests = session.exec(
                select(ChildProfileChangeRequest)
                .options(
                    selectinload(ChildProfileChangeRequest.child),
                    selectinload(ChildProfileChangeRequest.parent_account),
                )
                .where(
                    ChildProfileChangeRequest.status
                    == ChildProfileChangeRequestStatus.pending
                )
                .order_by(ChildProfileChangeRequest.submitted_at.desc())
            ).all()
        except Exception:
            logger.exception(
                "staff portal child profile approval queue load failed",
                extra={"staff_user_id": str(staff_user.id)},
            )
            approval_queue_errors.append(
                "園児情報変更の承認依頼を取得できませんでした。"
            )

        if parent_auth_is_local_password():
            try:
                pending_parent_registrations = list_pending_parent_registrations(
                    session
                )
            except Exception:
                logger.exception(
                    "staff portal parent registration approval queue load failed",
                    extra={"staff_user_id": str(staff_user.id)},
                )
                approval_queue_errors.append(
                    "保護者の初回登録の承認依頼を取得できませんでした。"
                )

    approval_queue_items = []
    for document in pending_plan_documents:
        approval_queue_items.append(
            {
                "kind": "plan",
                "kind_label": DOCUMENT_TYPE_LABELS.get(
                    document.document_type, document.document_type
                ),
                "title": document.title,
                "requester_name": document.owner_name,
                "requested_at": document.updated_at,
                "url": f"/plans/documents/{document.id}",
            }
        )
    for notice in pending_notices:
        submitted_actions = [
            action for action in notice.workflow_actions if action.action == "submitted"
        ]
        latest_submission = max(
            submitted_actions,
            key=lambda action: (action.created_at, action.id or 0),
            default=None,
        )
        approval_queue_items.append(
            {
                "kind": "notice",
                "kind_label": "お知らせ",
                "title": notice.title,
                "requester_name": (
                    latest_submission.actor_name
                    if latest_submission is not None
                    else notice.created_by or "職員"
                ),
                "requested_at": (
                    latest_submission.created_at
                    if latest_submission is not None
                    else notice.updated_at
                ),
                "url": f"/notices/{notice.id}/preview",
            }
        )
    for change_request in pending_child_change_requests:
        child_name = (
            change_request.child.full_name
            if change_request.child is not None
            else f"園児ID {change_request.child_id}"
        )
        requester_name = (
            change_request.parent_account.display_name
            if change_request.parent_account is not None
            else "保護者"
        )
        approval_queue_items.append(
            {
                "kind": "child_change",
                "kind_label": "園児情報変更",
                "title": f"{child_name}さんの変更申請",
                "requester_name": requester_name,
                "requested_at": change_request.submitted_at,
                "url": f"/child-change-requests/{change_request.id}",
            }
        )
    for registration in pending_parent_registrations:
        approval_queue_items.append(
            {
                "kind": "parent_registration",
                "kind_label": "保護者の初回登録",
                "title": (
                    f"{registration.child_name}さんの初回入力"
                    if registration.child_name
                    else f"{registration.display_name}さんの登録申請"
                ),
                "requested_at": registration.submitted_at or registration.created_at,
                "url": f"/parent-accounts/{registration.parent_account_id}/authentication#registration-{registration.registration_id}",
            }
        )
    if current_user.is_admin:
        for item in session.exec(
            select(DocumentReviewRequest).where(
                DocumentReviewRequest.status == "pending"
            )
        ).all():
            approval_queue_items.append(
                {
                    "kind": "document_review",
                    "kind_label": "文書の確認依頼",
                    "title": item.title,
                    "requester_name": item.requested_by_name,
                    "requested_at": item.created_at,
                    "url": f"/document-reviews/{item.id}",
                }
            )
    approval_queue_items.sort(key=lambda item: item["requested_at"], reverse=True)

    attendance_attention_count = sum(
        item.attention_count for item in attendance_summaries
    )
    attention_count = attendance_attention_count + survey_pending_count
    assignment_names = [item.classroom.name for item in assignment_views]
    display_assignment_names = assignment_names[:3]
    assignment_remaining_count = max(
        len(assignment_names) - len(display_assignment_names), 0
    )
    classroom_remaining_count = max(len(classrooms) - len(attendance_summaries), 0)

    from terminal_monitor_service import terminal_statuses

    terminal_alerts = (
        [row for row in terminal_statuses(session) if row["stale"]]
        if current_user.is_admin
        else []
    )

    is_simple_mode_feature_enabled = is_simple_mode_enabled(session)
    show_simple_mode = (
        (simple == "1") if simple in ("0", "1") else is_simple_mode_feature_enabled
    )
    simple_tiles = get_simple_mode_tiles(session)
    next_action = build_next_action_recommendation(local_current)
    tile_badges = _build_tile_badges(session, staff_user, target_date, now)

    response = templates.TemplateResponse(
        request,
        "portal/index.html",
        {
            "request": request,
            "current_user": current_user,
            "staff_record": staff_user,
            "greeting": greeting_for(local_current),
            "terminal_alerts": terminal_alerts,
            "portal_date": format_portal_date(target_date),
            "target_date": target_date,
            "updated_time": local_current.strftime("%H:%M"),
            "assignment_names": display_assignment_names,
            "assignment_remaining_count": assignment_remaining_count,
            "attendance_summaries": attendance_summaries,
            "classroom_remaining_count": classroom_remaining_count,
            "attendance_error": attendance_error,
            "schedule_items": schedule_items,
            "schedule_remaining_count": schedule_remaining_count,
            "schedule_error": schedule_error,
            "next_schedule": next_schedule_item(schedule_items),
            "attention_count": attention_count,
            "attention_error": attention_error,
            "attention_url": "/staff/attention?scope=all"
            if show_all
            else "/staff/attention",
            "timeline_messages": timeline_messages,
            "timeline_error": timeline_error,
            "plan_notifications": plan_notifications,
            "unread_plan_notification_count": sum(
                1 for notification in plan_notifications if notification.read_at is None
            ),
            "plan_notification_error": plan_notification_error,
            "returned_documents": returned_documents,
            "returned_document_count": len(returned_documents),
            "returned_review_error": returned_review_error,
            "approval_queue_items": approval_queue_items,
            "approval_queue_count": len(approval_queue_items),
            "approval_queue_errors": approval_queue_errors,
            "present_count": sum(item.present_count for item in attendance_summaries),
            "show_all": show_all,
            "can_show_all": True,
            "is_simple_mode_feature_enabled": is_simple_mode_feature_enabled,
            "show_simple_mode": show_simple_mode,
            "simple_tiles": simple_tiles,
            "next_action": next_action,
            "simple_param": "1" if show_simple_mode else "0",
            "tile_badges": tile_badges,
        },
    )
    return _no_store(response)


def _render_staff_attention(
    request: Request,
    *,
    current_user,
    staff_user: User,
    session: Session,
    scope: str,
):
    now = utc_now()
    local_current = localize_datetime(now, staff_user.timezone)
    target_date = local_current.date()
    show_all = staff_user.staff_role == "admin" and scope == "all"
    error_message = ""
    attendance_items = []
    survey_items = []

    try:
        classrooms, assignment_views = classroom_scope(
            session,
            staff_user,
            target_date,
            show_all=show_all,
        )
        if staff_user.staff_role == "admin" and not assignment_views:
            show_all = True
            classrooms, assignment_views = classroom_scope(
                session,
                staff_user,
                target_date,
                show_all=True,
            )
        summaries = build_attendance_summaries(
            session,
            classrooms,
            target_date,
            attention_limit=None,
        )
        attendance_items = [
            detail for summary in summaries for detail in summary.attention_items
        ]
        survey_items, _pending_count = build_unanswered_survey_items(
            session,
            staff_user,
            now,
            limit=None,
        )
    except Exception:
        logger.exception(
            "staff attention page load failed",
            extra={"staff_user_id": str(staff_user.id)},
        )
        error_message = "要確認情報を取得できませんでした。再読み込みしてください。"

    attention_items = attendance_items + survey_items
    response = templates.TemplateResponse(
        request,
        "portal/attention.html",
        {
            "request": request,
            "current_user": current_user,
            "staff_record": staff_user,
            "portal_date": format_portal_date(target_date),
            "attention_items": attention_items,
            "attention_count": len(attention_items),
            "attendance_attention_count": len(attendance_items),
            "survey_attention_count": len(survey_items),
            "attention_error": error_message,
            "show_all": show_all,
            "can_show_all": staff_user.staff_role == "admin",
        },
    )
    return _no_store(response)


def _portal_response(
    request: Request,
    *,
    current_user,
    session: Session,
    scope: str,
    simple: Optional[str] = None,
):
    if current_user is None or current_user.user_id is None:
        return _render_login_prompt(request)
    staff_user = session.get(User, current_user.user_id)
    if staff_user is None or not staff_user.is_active:
        return _render_login_prompt(request)
    return _render_staff_home(
        request,
        current_user=current_user,
        staff_user=staff_user,
        session=session,
        scope=scope,
        simple=simple,
    )


@router.get("/", response_class=HTMLResponse)
def portal_home(
    request: Request,
    scope: str = Query(default="assigned"),
    simple: Optional[str] = Query(default=None),
    current_user=Depends(get_optional_current_staff_user),
    session: Session = Depends(get_session),
):
    return _portal_response(
        request,
        current_user=current_user,
        session=session,
        scope=scope,
        simple=simple,
    )


@router.get("/staff/portal", response_class=HTMLResponse)
def staff_portal_alias(
    request: Request,
    scope: str = Query(default="assigned"),
    simple: Optional[str] = Query(default=None),
    current_user=Depends(get_optional_current_staff_user),
    session: Session = Depends(get_session),
):
    if current_user is None or current_user.user_id is None:
        return RedirectResponse(
            url="/staff/login?redirect=/staff/portal", status_code=303
        )
    return _portal_response(
        request,
        current_user=current_user,
        session=session,
        scope=scope,
        simple=simple,
    )


@router.get("/staff/attention", response_class=HTMLResponse)
def staff_attention(
    request: Request,
    scope: str = Query(default="assigned"),
    current_user=Depends(get_optional_current_staff_user),
    session: Session = Depends(get_session),
):
    if current_user is None or current_user.user_id is None:
        return RedirectResponse(
            url="/staff/login?redirect=/staff/attention", status_code=303
        )
    staff_user = session.get(User, current_user.user_id)
    if staff_user is None or not staff_user.is_active:
        return RedirectResponse(
            url="/staff/login?redirect=/staff/attention", status_code=303
        )
    return _render_staff_attention(
        request,
        current_user=current_user,
        staff_user=staff_user,
        session=session,
        scope=scope,
    )
