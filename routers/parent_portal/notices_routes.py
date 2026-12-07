from __future__ import annotations

from typing import Optional

from fastapi import APIRouter, Depends, HTTPException, Query, Request
from fastapi.responses import FileResponse, HTMLResponse, RedirectResponse
from sqlalchemy.orm import selectinload
from sqlmodel import Session, select

from database import commit_with_retry, get_session
from models import Child, Notice, NoticeAttachment, NoticeRead, ParentNotification
from notice_content import notice_attachment_path, render_notice_body_html
from time_utils import utc_now

router = APIRouter()


@router.get("/notices", response_class=HTMLResponse)
def parent_notice_list(
    request: Request,
    category: Optional[str] = Query(default=None),
    unread: Optional[bool] = Query(default=None),
    actionable: Optional[bool] = Query(default=None),
    session: Session = Depends(get_session),
):
    from routers.parent_portal import (
        _get_parent_account,
        _load_parent_updates,
        _load_urgent_surveys,
        templates,
    )

    current_parent_user = _get_parent_account(request, session)
    if not current_parent_user:
        return RedirectResponse(url="/parent-portal/login", status_code=303)

    updates = _load_parent_updates(session, current_parent_user, include_surveys=True)
    urgent_surveys = _load_urgent_surveys(session, current_parent_user)

    if not category:
        updates = [u for u in updates if u["kind"] != "survey"]
    if category:
        if category == "notice":
            updates = [u for u in updates if u["kind"] == "notice"]
        elif category == "survey":
            updates = [u for u in updates if u["kind"] == "survey"]
        elif category == "notification":
            updates = [u for u in updates if u["kind"] == "parent_notification"]
    if unread:
        updates = [u for u in updates if u["is_unread"]]
    if actionable:
        updates = [u for u in updates if u.get("is_important") or u["kind"] == "survey"]

    return templates.TemplateResponse(
        request,
        "parent_portal/notices.html",
        {
            "request": request,
            "current_parent_user": current_parent_user,
            "parent_portal_mode": True,
            "updates": updates,
            "urgent_surveys": urgent_surveys,
            "selected_category": category or "all",
            "selected_unread": bool(unread),
            "selected_actionable": bool(actionable),
        },
    )


@router.get("/notifications/{notification_id}", response_class=HTMLResponse)
def parent_notification_detail(
    request: Request,
    notification_id: int,
    session: Session = Depends(get_session),
):
    from routers.parent_portal import _get_parent_account, templates

    current_parent_user = _get_parent_account(request, session)
    if not current_parent_user:
        return RedirectResponse(
            url=f"/parent-portal/login?redirect=/parent-portal/notifications/{notification_id}",
            status_code=303,
        )

    notification = session.exec(
        select(ParentNotification).where(
            ParentNotification.id == notification_id,
            ParentNotification.parent_account_id == current_parent_user.id,
        )
    ).first()
    if not notification:
        raise HTTPException(status_code=404, detail="通知が見つかりません")

    if not notification.is_read:
        notification.is_read = True
        notification.read_at = utc_now()
        session.add(notification)
        commit_with_retry(session)
        session.refresh(notification)

    return templates.TemplateResponse(
        request,
        "parent_portal/notification_detail.html",
        {
            "request": request,
            "current_parent_user": current_parent_user,
            "parent_portal_mode": True,
            "notification": notification,
            "child": session.get(Child, notification.child_id) if notification.child_id else None,
        },
    )


@router.get("/notices/{notice_id}", response_class=HTMLResponse)
def parent_notice_detail(
    request: Request,
    notice_id: int,
    session: Session = Depends(get_session),
):
    from routers.parent_portal import (
        _get_parent_account,
        _notice_is_active,
        _notice_matches_account,
        templates,
    )

    current_parent_user = _get_parent_account(request, session)
    if not current_parent_user:
        return RedirectResponse(url="/parent-portal/login", status_code=303)

    notice = session.exec(
        select(Notice)
        .options(
            selectinload(Notice.targets),
            selectinload(Notice.reads),
            selectinload(Notice.attachments),
        )
        .where(Notice.id == notice_id)
    ).first()
    if not notice or not _notice_is_active(notice, utc_now()) or not _notice_matches_account(notice, current_parent_user):
        raise HTTPException(status_code=404, detail="お知らせが見つかりません")

    existing_read = session.exec(
        select(NoticeRead).where(
            NoticeRead.notice_id == notice_id,
            NoticeRead.parent_account_id == current_parent_user.id,
        )
    ).first()
    if not existing_read:
        session.add(
            NoticeRead(
                notice_id=notice_id,
                parent_account_id=current_parent_user.id,
                read_at=utc_now(),
            )
        )
        commit_with_retry(session)

    return templates.TemplateResponse(
        request,
        "parent_portal/notice_detail.html",
        {
            "request": request,
            "current_parent_user": current_parent_user,
            "parent_portal_mode": True,
            "notice": notice,
            "notice_body_html": render_notice_body_html(notice.body, notice.body_html),
        },
    )


@router.get("/notices/attachments/{attachment_id}")
def parent_notice_attachment(
    request: Request,
    attachment_id: int,
    download: bool = Query(default=False),
    session: Session = Depends(get_session),
):
    from routers.parent_portal import (
        _get_parent_account,
        _notice_is_active,
        _notice_matches_account,
    )

    current_parent_user = _get_parent_account(request, session)
    if not current_parent_user:
        return RedirectResponse(url="/parent-portal/login", status_code=303)

    attachment = session.get(NoticeAttachment, attachment_id)
    if attachment is None:
        raise HTTPException(status_code=404, detail="添付ファイルが見つかりません。")
    notice = session.exec(
        select(Notice)
        .options(selectinload(Notice.targets))
        .where(Notice.id == attachment.notice_id)
    ).first()
    if (
        notice is None
        or not _notice_is_active(notice, utc_now())
        or not _notice_matches_account(notice, current_parent_user)
    ):
        raise HTTPException(status_code=404, detail="添付ファイルが見つかりません。")

    path = notice_attachment_path(attachment.storage_path)
    if path is None or not path.exists():
        raise HTTPException(status_code=404, detail="添付ファイルの保存先が見つかりません。")
    return FileResponse(
        path,
        media_type=attachment.content_type,
        filename=attachment.original_filename,
        content_disposition_type="attachment" if download else "inline",
    )
