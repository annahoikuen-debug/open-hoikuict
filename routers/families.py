from __future__ import annotations

from urllib.parse import urlencode

from fastapi import APIRouter, Depends, Form, HTTPException, Request
from fastapi.responses import HTMLResponse, RedirectResponse
from sqlalchemy.exc import SQLAlchemyError
from sqlalchemy.orm import selectinload
from sqlmodel import Session, select

from auth import get_current_staff_user, require_child_record_manager
from csrf import verify_csrf
from database import get_session
from family_deletion import (
    NOTICE_COOKIE,
    FamilyDeletionError,
    delete_unused_family,
    dependency_counts,
    issue_notice,
    issue_review,
    read_notice,
    require_family_deletion_manager,
)
from family_support import (
    apply_family_shared_data,
    build_family_payload,
    create_family_for_child,
    family_form_data_from_family,
    guardians_data_from_payload,
    merge_guardian_profiles,
    sync_parent_child_links,
)
from models import Child, Family, FamilyArchiveLog, ParentAccount
from profile_photos import PhotoUploads, apply_family_photo_edits, photo_uploads
from security_config import secure_cookie_enabled
from time_utils import utc_now

router = APIRouter(prefix="/families", tags=["families"])
from template_utils import create_templates

templates = create_templates()


def _parse_ids(raw_values: list[str]) -> list[int]:
    values: list[int] = []
    for raw in raw_values:
        try:
            values.append(int(raw))
        except (TypeError, ValueError):
            continue
    return values


def _all_children(session: Session) -> list[Child]:
    return session.exec(
        select(Child)
        .options(selectinload(Child.family))
        .order_by(Child.last_name_kana, Child.first_name_kana)
    ).all()


def _all_parent_accounts(session: Session) -> list[ParentAccount]:
    return session.exec(
        select(ParentAccount)
        .options(selectinload(ParentAccount.family))
        .order_by(ParentAccount.display_name)
    ).all()


def _load_family(session: Session, family_id: int) -> Family:
    family = session.exec(
        select(Family)
        .options(selectinload(Family.children), selectinload(Family.parent_accounts))
        .where(Family.id == family_id)
    ).first()
    if not family:
        raise HTTPException(status_code=404, detail="家族が見つかりません")
    return family


def _sync_family_by_id(session: Session, family_id: int) -> None:
    family = session.exec(
        select(Family)
        .options(selectinload(Family.children), selectinload(Family.parent_accounts))
        .where(Family.id == family_id)
    ).first()
    if family:
        sync_parent_child_links(session, family)


def _render_form(
    request: Request,
    *,
    current_user,
    family: Family | None,
    action_url: str,
    submit_label: str,
    form_error: str = "",
    form_data: dict[str, object] | None = None,
    selected_child_ids: set[int] | None = None,
    selected_parent_account_ids: set[int] | None = None,
    session: Session,
):
    parent_accounts = _all_parent_accounts(session)
    account_fields = {}
    for account in parent_accounts:
        fields = {
            key: getattr(account, key) or ""
            for key in (
                "email",
                "phone",
                "workplace",
                "workplace_address",
                "workplace_phone",
            )
        }
        name = account.display_name.split(maxsplit=1)
        if len(name) == 2:
            fields.update(last_name=name[0], first_name=name[1])
        kana = (account.registration_verification_name or "").split(maxsplit=1)
        if account.registration_verification_name_type == "kana" and len(kana) == 2:
            fields.update(last_name_kana=kana[0], first_name_kana=kana[1])
        account_fields[str(account.id)] = fields
    return templates.TemplateResponse(
        request,
        "families/form.html",
        {
            "request": request,
            "current_user": current_user,
            "family": family,
            "action_url": action_url,
            "submit_label": submit_label,
            "form_error": form_error,
            "form_data": form_data or family_form_data_from_family(family),
            "children": _all_children(session),
            "parent_accounts": parent_accounts,
            "guardian_account_fields": account_fields,
            "parent_accounts_by_id": {
                account.id: account for account in parent_accounts
            },
            "selected_child_ids": (
                selected_child_ids
                if selected_child_ids is not None
                else ({child.id for child in family.children} if family else set())
            ),
            "selected_parent_account_ids": (
                selected_parent_account_ids
                if selected_parent_account_ids is not None
                else (
                    {account.id for account in family.parent_accounts}
                    if family
                    else set()
                )
            ),
        },
    )


def _guardians_data_from_form(
    *,
    g1_last_name: str,
    g1_first_name: str,
    g1_last_name_kana: str,
    g1_first_name_kana: str,
    g1_relationship: str,
    g1_parent_account_id: str,
    g1_email: str,
    g1_phone: str,
    g1_workplace: str,
    g1_workplace_address: str,
    g1_workplace_phone: str,
    g2_last_name: str,
    g2_first_name: str,
    g2_last_name_kana: str,
    g2_first_name_kana: str,
    g2_relationship: str,
    g2_parent_account_id: str,
    g2_email: str,
    g2_phone: str,
    g2_workplace: str,
    g2_workplace_address: str,
    g2_workplace_phone: str,
) -> list[dict[str, object]]:
    return guardians_data_from_payload(
        {
            "g1_last_name": g1_last_name,
            "g1_first_name": g1_first_name,
            "g1_last_name_kana": g1_last_name_kana,
            "g1_first_name_kana": g1_first_name_kana,
            "g1_relationship": g1_relationship,
            "g1_parent_account_id": g1_parent_account_id,
            "g1_email": g1_email,
            "g1_phone": g1_phone,
            "g1_workplace": g1_workplace,
            "g1_workplace_address": g1_workplace_address,
            "g1_workplace_phone": g1_workplace_phone,
            "g2_last_name": g2_last_name,
            "g2_first_name": g2_first_name,
            "g2_last_name_kana": g2_last_name_kana,
            "g2_first_name_kana": g2_first_name_kana,
            "g2_relationship": g2_relationship,
            "g2_parent_account_id": g2_parent_account_id,
            "g2_email": g2_email,
            "g2_phone": g2_phone,
            "g2_workplace": g2_workplace,
            "g2_workplace_address": g2_workplace_address,
            "g2_workplace_phone": g2_workplace_phone,
        }
    )


def _linked_parent_account_ids(
    guardians_data: list[dict[str, object]],
) -> set[int]:
    linked_ids = {
        int(guardian["parent_account_id"])
        for guardian in guardians_data
        if guardian.get("parent_account_id") is not None
    }
    if len(linked_ids) != sum(
        guardian.get("parent_account_id") is not None for guardian in guardians_data
    ):
        raise HTTPException(
            status_code=400,
            detail="同じ保護者アカウントを複数の保護者へ紐づけることはできません",
        )
    return linked_ids


def _fill_linked_guardian_emails(
    session: Session,
    guardians_data: list[dict[str, object]],
) -> None:
    linked_ids = _linked_parent_account_ids(guardians_data)
    if not linked_ids:
        return
    accounts_by_id = {
        account.id: account
        for account in session.exec(
            select(ParentAccount).where(ParentAccount.id.in_(linked_ids))
        ).all()
    }
    if set(accounts_by_id) != linked_ids:
        raise HTTPException(
            status_code=400, detail="紐づける保護者アカウントが見つかりません"
        )
    for guardian in guardians_data:
        account_id = guardian.get("parent_account_id")
        if account_id is not None and not str(guardian.get("email") or "").strip():
            guardian["email"] = accounts_by_id[int(account_id)].email


@router.get("/", response_class=HTMLResponse)
def family_list(
    request: Request,
    q: str = "",
    scope: str = "active",
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    families = session.exec(
        select(Family)
        .options(selectinload(Family.children), selectinload(Family.parent_accounts))
        .order_by(Family.family_name, Family.id)
    ).all()
    scope = scope if scope in {"active", "archived", "all"} else "active"
    counts = {
        "active": sum(not f.is_archived for f in families),
        "archived": sum(f.is_archived for f in families),
        "all": len(families),
    }
    families = [
        f for f in families if scope == "all" or f.is_archived == (scope == "archived")
    ]
    history = session.exec(select(FamilyArchiveLog).order_by(FamilyArchiveLog.id)).all()
    archive_latest = {item.family_id: item for item in history}
    query = q.strip().casefold()
    if query:
        families = [
            family
            for family in families
            if query
            in " ".join(
                [
                    family.family_name,
                    family.display_code,
                    *(child.full_name for child in family.children),
                    *(
                        f"{child.last_name_kana} {child.first_name_kana}"
                        for child in family.children
                    ),
                    *(account.display_name for account in family.parent_accounts),
                    *(
                        f"{profile.get('last_name', '')} {profile.get('first_name', '')}"
                        for profile in family.guardian_profiles()
                    ),
                ]
            ).casefold()
        ]
    response = templates.TemplateResponse(
        request,
        "families/list.html",
        {
            "request": request,
            "current_user": current_user,
            "families": families,
            "q": q,
            "delete_notice": read_notice(request, current_user),
            "scope": scope,
            "counts": counts,
            "archive_latest": archive_latest,
            "archive_notice": {
                "archive": "家族をアーカイブしました。紐づけと利用状態はそのままです。",
                "restore": "家庭を通常の一覧に戻しました。",
            }.get(request.query_params.get("archive_notice"), ""),
            "family_parent_accounts_by_id": {
                family.id: {account.id: account for account in family.parent_accounts}
                for family in families
            },
        },
    )
    if NOTICE_COOKIE in request.cookies:
        response.delete_cookie(NOTICE_COOKIE, path="/families/")
        response.headers["Cache-Control"] = "private, no-store"
    return response


@router.get("/new", response_class=HTMLResponse)
def new_family_form(
    request: Request,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_child_record_manager(current_user)
    return _render_form(
        request,
        current_user=current_user,
        family=None,
        action_url="/families/",
        submit_label="登録する",
        session=session,
    )


@router.post("/")
def create_family(
    request: Request,
    family_name: str = Form(...),
    photos: PhotoUploads = Depends(photo_uploads),
    home_address: str = Form(""),
    home_phone: str = Form(""),
    child_ids: list[str] = Form(default=[]),
    parent_account_ids: list[str] = Form(default=[]),
    g1_last_name: str = Form(""),
    g1_first_name: str = Form(""),
    g1_last_name_kana: str = Form(""),
    g1_first_name_kana: str = Form(""),
    g1_relationship: str = Form("母"),
    g1_parent_account_id: str = Form(""),
    g1_email: str = Form(""),
    g1_phone: str = Form(""),
    g1_workplace: str = Form(""),
    g1_workplace_address: str = Form(""),
    g1_workplace_phone: str = Form(""),
    g2_last_name: str = Form(""),
    g2_first_name: str = Form(""),
    g2_last_name_kana: str = Form(""),
    g2_first_name_kana: str = Form(""),
    g2_relationship: str = Form("父"),
    g2_parent_account_id: str = Form(""),
    g2_email: str = Form(""),
    g2_phone: str = Form(""),
    g2_workplace: str = Form(""),
    g2_workplace_address: str = Form(""),
    g2_workplace_phone: str = Form(""),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_child_record_manager(current_user)

    try:
        photo_edits = photos.validate()
    except ValueError as exc:
        raise HTTPException(400, str(exc)) from exc
    guardians_data = _guardians_data_from_form(
        g1_last_name=g1_last_name,
        g1_first_name=g1_first_name,
        g1_last_name_kana=g1_last_name_kana,
        g1_first_name_kana=g1_first_name_kana,
        g1_relationship=g1_relationship,
        g1_parent_account_id=g1_parent_account_id,
        g1_email=g1_email,
        g1_phone=g1_phone,
        g1_workplace=g1_workplace,
        g1_workplace_address=g1_workplace_address,
        g1_workplace_phone=g1_workplace_phone,
        g2_last_name=g2_last_name,
        g2_first_name=g2_first_name,
        g2_last_name_kana=g2_last_name_kana,
        g2_first_name_kana=g2_first_name_kana,
        g2_relationship=g2_relationship,
        g2_parent_account_id=g2_parent_account_id,
        g2_email=g2_email,
        g2_phone=g2_phone,
        g2_workplace=g2_workplace,
        g2_workplace_address=g2_workplace_address,
        g2_workplace_phone=g2_workplace_phone,
    )
    selected_parent_account_ids = set(_parse_ids(parent_account_ids))
    selected_parent_account_ids.update(_linked_parent_account_ids(guardians_data))
    _fill_linked_guardian_emails(session, guardians_data)

    family = Family(family_name=family_name.strip())
    session.add(family)
    session.flush()

    selected_child_ids = _parse_ids(child_ids)
    touched_family_ids: set[int] = {family.id}

    for child in session.exec(
        select(Child).where(
            Child.id.in_(selected_child_ids) if selected_child_ids else False
        )
    ).all():
        if child.family_id and child.family_id != family.id:
            touched_family_ids.add(child.family_id)
        child.family_id = family.id
        child.updated_at = utc_now()
        session.add(child)

    for account in session.exec(
        select(ParentAccount).where(
            ParentAccount.id.in_(selected_parent_account_ids)
            if selected_parent_account_ids
            else False
        )
    ).all():
        if account.family_id and account.family_id != family.id:
            touched_family_ids.add(account.family_id)
        account.family_id = family.id
        account.updated_at = utc_now()
        session.add(account)

    apply_family_shared_data(
        session,
        family,
        build_family_payload(
            family_name=family_name,
            home_address=home_address,
            home_phone=home_phone,
            guardians_data=guardians_data,
        ),
    )

    apply_family_photo_edits(session, family, photo_edits, actor_name=current_user.name)
    for touched_family_id in touched_family_ids:
        _sync_family_by_id(session, touched_family_id)

    session.commit()
    return RedirectResponse(url="/families/", status_code=303)


def _render_delete(
    request, session, current_user, family_id, *, q="", error="", status=200
):
    family, dependencies, review_token = None, [], ""
    try:
        family = session.exec(
            select(Family)
            .options(
                selectinload(Family.children), selectinload(Family.parent_accounts)
            )
            .where(Family.id == family_id)
        ).first()
        if family:
            dependencies = dependency_counts(session, family)
            if not any(row.count for row in dependencies):
                review_token = issue_review(request, current_user, family)
        elif not error:
            error, status = "この家族は既に削除されたか、見つかりません。", 404
    except SQLAlchemyError:
        session.rollback()
        family = None
        error, status = (
            "家族情報を確認できませんでした。時間をおいて再度お試しください。",
            503,
        )
    return templates.TemplateResponse(
        request,
        "families/delete.html",
        {
            "current_user": current_user,
            "family": family,
            "dependencies": dependencies,
            "review_token": review_token,
            "q": q,
            "error": error,
            "list_url": "/families/" + ("?" + urlencode({"q": q}) if q else ""),
            "blocked": any(row.count for row in dependencies),
        },
        status_code=status,
        headers={
            "Cache-Control": "private, no-store",
            "Referrer-Policy": "same-origin",
        },
    )


@router.get("/{family_id}/delete", response_class=HTMLResponse)
def review_family_deletion(
    request: Request,
    family_id: int,
    q: str = "",
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_family_deletion_manager(session, current_user)
    return _render_delete(request, session, current_user, family_id, q=q)


@router.post("/{family_id}/delete", dependencies=[Depends(verify_csrf)])
def delete_family(
    request: Request,
    family_id: int,
    q: str = Form(""),
    review_token: str = Form(""),
    confirmed: str = Form(""),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_family_deletion_manager(session, current_user)
    try:
        name, code = delete_unused_family(
            session,
            request=request,
            current_user=current_user,
            family_id=family_id,
            review_token=review_token,
            confirmed=confirmed,
        )
    except FamilyDeletionError as exc:
        return _render_delete(
            request,
            session,
            current_user,
            family_id,
            q=q,
            error=str(exc),
            status=exc.status,
        )
    response = RedirectResponse(
        "/families/" + ("?" + urlencode({"q": q}) if q else ""), status_code=303
    )
    response.set_cookie(
        NOTICE_COOKIE,
        issue_notice(request, current_user, name, code),
        max_age=120,
        httponly=True,
        secure=secure_cookie_enabled(),
        samesite="lax",
        path="/families/",
    )
    return response


@router.get("/{family_id}/edit", response_class=HTMLResponse)
def edit_family_form(
    request: Request,
    family_id: int,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_child_record_manager(current_user)
    family = _load_family(session, family_id)
    return _render_form(
        request,
        current_user=current_user,
        family=family,
        action_url=f"/families/{family_id}/edit",
        submit_label="更新する",
        session=session,
    )


@router.post("/{family_id}/edit")
def update_family(
    request: Request,
    family_id: int,
    family_name: str = Form(...),
    photos: PhotoUploads = Depends(photo_uploads),
    home_address: str = Form(""),
    home_phone: str = Form(""),
    child_ids: list[str] = Form(default=[]),
    parent_account_ids: list[str] = Form(default=[]),
    g1_last_name: str = Form(""),
    g1_first_name: str = Form(""),
    g1_last_name_kana: str = Form(""),
    g1_first_name_kana: str = Form(""),
    g1_relationship: str = Form("母"),
    g1_parent_account_id: str = Form(""),
    g1_email: str = Form(""),
    g1_phone: str = Form(""),
    g1_workplace: str = Form(""),
    g1_workplace_address: str = Form(""),
    g1_workplace_phone: str = Form(""),
    g2_last_name: str = Form(""),
    g2_first_name: str = Form(""),
    g2_last_name_kana: str = Form(""),
    g2_first_name_kana: str = Form(""),
    g2_relationship: str = Form("父"),
    g2_parent_account_id: str = Form(""),
    g2_email: str = Form(""),
    g2_phone: str = Form(""),
    g2_workplace: str = Form(""),
    g2_workplace_address: str = Form(""),
    g2_workplace_phone: str = Form(""),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_child_record_manager(current_user)
    family = _load_family(session, family_id)

    try:
        photo_edits = photos.validate()
    except ValueError as exc:
        raise HTTPException(400, str(exc)) from exc
    guardians_data = _guardians_data_from_form(
        g1_last_name=g1_last_name,
        g1_first_name=g1_first_name,
        g1_last_name_kana=g1_last_name_kana,
        g1_first_name_kana=g1_first_name_kana,
        g1_relationship=g1_relationship,
        g1_parent_account_id=g1_parent_account_id,
        g1_email=g1_email,
        g1_phone=g1_phone,
        g1_workplace=g1_workplace,
        g1_workplace_address=g1_workplace_address,
        g1_workplace_phone=g1_workplace_phone,
        g2_last_name=g2_last_name,
        g2_first_name=g2_first_name,
        g2_last_name_kana=g2_last_name_kana,
        g2_first_name_kana=g2_first_name_kana,
        g2_relationship=g2_relationship,
        g2_parent_account_id=g2_parent_account_id,
        g2_email=g2_email,
        g2_phone=g2_phone,
        g2_workplace=g2_workplace,
        g2_workplace_address=g2_workplace_address,
        g2_workplace_phone=g2_workplace_phone,
    )

    guardians_data = merge_guardian_profiles(family.guardian_profiles(), guardians_data)
    selected_child_ids = set(_parse_ids(child_ids))
    selected_parent_account_ids = set(_parse_ids(parent_account_ids))
    selected_parent_account_ids.update(_linked_parent_account_ids(guardians_data))
    _fill_linked_guardian_emails(session, guardians_data)
    touched_family_ids: set[int] = {family.id}

    current_child_ids = {child.id for child in family.children if child.id is not None}
    current_parent_account_ids = {
        account.id for account in family.parent_accounts if account.id is not None
    }

    for child in list(family.children):
        if child.id not in selected_child_ids:
            child.family_id = None
            child.updated_at = utc_now()
            session.add(child)
            session.flush()
            new_family = create_family_for_child(
                session, child, family_name=f"{child.last_name}家"
            )
            touched_family_ids.add(new_family.id)

    for account in list(family.parent_accounts):
        if account.id not in selected_parent_account_ids:
            account.family_id = None
            account.updated_at = utc_now()
            session.add(account)

    newly_selected_children = selected_child_ids - current_child_ids
    if newly_selected_children:
        for child in session.exec(
            select(Child).where(Child.id.in_(newly_selected_children))
        ).all():
            if child.family_id and child.family_id != family.id:
                touched_family_ids.add(child.family_id)
            child.family_id = family.id
            child.updated_at = utc_now()
            session.add(child)

    newly_selected_accounts = selected_parent_account_ids - current_parent_account_ids
    if newly_selected_accounts:
        for account in session.exec(
            select(ParentAccount).where(ParentAccount.id.in_(newly_selected_accounts))
        ).all():
            if account.family_id and account.family_id != family.id:
                touched_family_ids.add(account.family_id)
            account.family_id = family.id
            account.updated_at = utc_now()
            session.add(account)

    apply_family_shared_data(
        session,
        family,
        build_family_payload(
            family_name=family_name,
            home_address=home_address,
            home_phone=home_phone,
            guardians_data=guardians_data,
        ),
    )

    apply_family_photo_edits(session, family, photo_edits, actor_name=current_user.name)
    for touched_family_id in touched_family_ids:
        _sync_family_by_id(session, touched_family_id)

    session.commit()
    return RedirectResponse(
        url="/families/?scope=archived" if family.is_archived else "/families/",
        status_code=303,
    )


from routers.family_archive import router as archive_router

router.include_router(archive_router)
