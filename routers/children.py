from __future__ import annotations

from datetime import date
from typing import Any, Optional, cast

from fastapi import APIRouter, Depends, Form, HTTPException, Query, Request
from fastapi.responses import HTMLResponse, RedirectResponse
from sqlalchemy.orm import selectinload
from sqlmodel import Session, col, select

from auth import get_current_staff_user, require_can_edit, require_child_record_manager
from cache_service import invalidate_children_cache
from child_care_certification_service import current_certification, list_certifications
from child_health_service import sync_health_records_from_legacy_extra_data
from child_profile_changes import RELATIONSHIP_OPTIONS
from child_profile_history import (
    allergy_change_labels,
    allergy_items_for_history,
    annotate_legacy_parent_request_histories,
    build_child_profile_snapshot,
    changed_field_labels,
    ensure_initial_child_profile_history,
    profile_groups_for_history,
    record_child_profile_history,
)
from child_records.access import (
    can_view_observation_records,
    can_view_progress_records,
)
from child_records.settings import effective_config
from database import commit_with_retry, get_session
from family_emergency import base_editor_context, child_orders, load_orders, save_order
from family_support import (
    apply_family_shared_data,
    build_family_form_data,
    build_family_payload,
    create_family_for_child,
    family_form_data_from_child,
    family_form_data_from_family,
    guardians_data_from_payload,
    move_child_to_family,
    sync_parent_child_links,
)
from models import (
    CHILD_FIELDS,
    CareNeedReason,
    CareTimeCategory,
    Child,
    ChildCareCertification,
    ChildEmergencyOrder,
    ChildProfileHistory,
    ChildSex,
    ChildStatus,
    Classroom,
    Family,
    ParentChildLink,
    ParentRegistrationRequest,
)
from profile_photos import (
    PhotoUploads,
    apply_family_photo_edits,
    photo_response,
    photo_uploads,
    save_photo,
)
from time_utils import format_jst_datetime, local_today, utc_now

router = APIRouter(prefix="/children", tags=["children"])
from template_utils import create_templates

templates = create_templates()
SORT_OPTIONS = {
    "name": "名前",
    "birth_date": "生年月日",
}
SORT_ORDER_OPTIONS = {
    "asc": "昇順",
    "desc": "降順",
}


def _current_certifications_for_children(
    session: Session,
    children: list[Child],
) -> dict[int, ChildCareCertification]:
    child_ids = [child.id for child in children if child.id is not None]
    if not child_ids:
        return {}

    target_date = local_today()
    rows = session.exec(
        select(ChildCareCertification)
        .options(selectinload(cast(Any, ChildCareCertification.reasons)))
        .where(
            col(ChildCareCertification.child_id).in_(child_ids),
            ChildCareCertification.is_active == True,  # noqa: E712
            ChildCareCertification.effective_from <= target_date,
        )
        .order_by(
            col(ChildCareCertification.effective_from).desc(),
            col(ChildCareCertification.id).desc(),
        )
    ).all()

    candidates: dict[int, list[ChildCareCertification]] = {}
    for certification in rows:
        if (
            certification.effective_to is None
            or certification.effective_to >= target_date
        ):
            candidates.setdefault(certification.child_id, []).append(certification)

    # 重複認定は不正状態のため、料金計算と同様に有効認定なしとして表示する。
    return {
        child_id: matches[0]
        for child_id, matches in candidates.items()
        if len(matches) == 1
    }


def _parse_date(raw: Optional[str]) -> Optional[date]:
    if not raw or not raw.strip():
        return None
    try:
        return date.fromisoformat(raw.strip())
    except ValueError:
        return None


def _parse_optional_int(raw: Optional[str]) -> Optional[int]:
    if raw is None:
        return None
    try:
        return int(str(raw).strip())
    except (TypeError, ValueError):
        return None


def _all_children(session: Session) -> list[Child]:
    return list(
        session.exec(
            select(Child)
            .options(selectinload(cast(Any, Child.family)))
            .order_by(Child.last_name_kana, Child.first_name_kana)
        ).all()
    )


def _all_classrooms(session: Session) -> list[Classroom]:
    return list(
        session.exec(
            select(Classroom).order_by(col(Classroom.display_order), col(Classroom.id))
        ).all()
    )


def _apply_child_sort(statement, sort_by: str, sort_order: str):
    sort_direction = sort_order if sort_order in SORT_ORDER_OPTIONS else "asc"
    if sort_by == "birth_date":
        return statement.order_by(
            col(Child.birth_date).asc()
            if sort_direction == "asc"
            else col(Child.birth_date).desc(),
            col(Child.last_name_kana).asc()
            if sort_direction == "asc"
            else col(Child.last_name_kana).desc(),
            col(Child.first_name_kana).asc()
            if sort_direction == "asc"
            else col(Child.first_name_kana).desc(),
        )

    return statement.order_by(
        col(Child.last_name_kana).asc()
        if sort_direction == "asc"
        else col(Child.last_name_kana).desc(),
        col(Child.first_name_kana).asc()
        if sort_direction == "asc"
        else col(Child.first_name_kana).desc(),
        col(Child.birth_date).asc()
        if sort_direction == "asc"
        else col(Child.birth_date).desc(),
    )


def _all_families(session: Session) -> list[Family]:
    return list(
        session.exec(
            select(Family)
            .options(
                selectinload(cast(Any, Family.children)),
                selectinload(cast(Any, Family.parent_accounts)),
            )
            .order_by(Family.family_name, col(Family.id))
        ).all()
    )


def _load_child(session: Session, child_id: int) -> Child:
    child = session.exec(
        select(Child)
        .options(
            selectinload(cast(Any, Child.classroom)),
            selectinload(cast(Any, Child.guardians)),
            selectinload(cast(Any, Child.older_sibling)).selectinload(
                cast(Any, Child.classroom)
            ),
            selectinload(cast(Any, Child.younger_siblings)).selectinload(
                cast(Any, Child.classroom)
            ),
            selectinload(cast(Any, Child.family))
            .selectinload(cast(Any, Family.children))
            .selectinload(cast(Any, Child.classroom)),
            selectinload(cast(Any, Child.family)).selectinload(
                cast(Any, Family.parent_accounts)
            ),
        )
        .where(Child.id == child_id)
    ).first()
    if not child:
        raise HTTPException(status_code=404, detail="園児が見つかりません")
    return child


def _sorted_family_children(child: Child) -> list[Child]:
    if not child.family or not child.family.children:
        return []
    return sorted(
        child.family.children,
        key=lambda item: (
            item.birth_date,
            item.last_name_kana,
            item.first_name_kana,
            item.id or 0,
        ),
    )


def _sibling_relationships(child: Optional[Child]) -> list[dict[str, object]]:
    if not child:
        return []

    relationships: list[dict[str, object]] = []
    if child.older_sibling:
        relationships.append({"label": "兄姉", "child": child.older_sibling})

    younger_siblings = sorted(
        child.younger_siblings,
        key=lambda item: (
            item.birth_date or date.max,
            item.last_name_kana or "",
            item.first_name_kana or "",
            item.id or 0,
        ),
    )
    relationships.extend(
        {"label": "弟妹", "child": sibling} for sibling in younger_siblings
    )
    return relationships


def _load_family(session: Session, raw_selection: Optional[str]) -> Optional[Family]:
    if not raw_selection or raw_selection == "new":
        return None
    try:
        family_id = int(raw_selection)
    except (TypeError, ValueError):
        return None
    return session.get(Family, family_id)


def _selected_family_value(child: Optional[Child], selected_family: Optional[Family]):
    if selected_family and selected_family.id is not None:
        return selected_family.id
    if child and child.family_id is not None:
        return child.family_id
    return "new"


def _base_form_context(
    request: Request,
    *,
    child: Optional[Child],
    all_children: list[Child],
    classrooms: list[Classroom],
    families: list[Family],
    selected_family_value: str,
    family_form_data: dict[str, object],
    current_user,
    action_url: str,
    submit_label: str,
    page_title: str,
    form_error: str = "",
    form_data: Optional[dict[str, str]] = None,
    older_sibling_id: Optional[int] = None,
    inherit_from: Optional[Child] = None,
):
    relationship_child = child or inherit_from
    base_family = (
        child.family
        if child and child.family
        else inherit_from.family
        if inherit_from and inherit_from.family
        else None
    )
    sibling_children = []
    if base_family and base_family.children:
        excluded_id = child.id if child else None
        sibling_children = [
            family_child
            for family_child in sorted(
                base_family.children,
                key=lambda item: (
                    item.birth_date,
                    item.last_name_kana,
                    item.first_name_kana,
                ),
            )
            if family_child.id != excluded_id
        ]
    return templates.TemplateResponse(
        request,
        "children/form.html",
        {
            "request": request,
            "child": child,
            "all_children": all_children,
            "classrooms": classrooms,
            "families": families,
            "selected_family_value": selected_family_value,
            "family_form_data": family_form_data,
            "form_data": form_data or {},
            "action_url": action_url,
            "submit_label": submit_label,
            "page_title": page_title,
            "form_error": form_error,
            "older_sibling_id": older_sibling_id,
            "inherit_from": inherit_from,
            "show_family_selection": child is None and inherit_from is None,
            "sibling_relationships": _sibling_relationships(relationship_child),
            "siblings": sibling_children,
            "family_context_child": child or inherit_from,
            "current_user": current_user,
            "relationship_options": RELATIONSHIP_OPTIONS,
        },
    )


@router.get("/", response_class=HTMLResponse)
def list_children(
    request: Request,
    status: Optional[str] = Query(default="enrolled"),
    fields: list[str] = Query(default=[]),
    sort_by: str = Query(default="birth_date"),
    sort_order: str = Query(default="desc"),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    stmt = select(Child).options(
        selectinload(cast(Any, Child.classroom)),
        selectinload(cast(Any, Child.guardians)),
        selectinload(cast(Any, Child.family)).selectinload(
            cast(Any, Family.parent_accounts)
        ),
        selectinload(cast(Any, Child.older_sibling)),
        selectinload(cast(Any, Child.parent_links)).selectinload(
            cast(Any, ParentChildLink.parent_account)
        ),
    )
    if status and status != "all":
        stmt = stmt.where(Child.status == status)
    stmt = _apply_child_sort(stmt, sort_by, sort_order)
    children = session.exec(stmt).all()
    current_certifications = _current_certifications_for_children(session, children)

    if not fields:
        fields = [str(field["key"]) for field in CHILD_FIELDS if field["default"]]

    return templates.TemplateResponse(
        request,
        "children/list.html",
        {
            "request": request,
            "children": children,
            "current_certifications": current_certifications,
            "all_fields": CHILD_FIELDS,
            "selected_fields": fields,
            "current_status": status,
            "current_sort_by": sort_by if sort_by in SORT_OPTIONS else "name",
            "current_sort_order": sort_order
            if sort_order in SORT_ORDER_OPTIONS
            else "asc",
            "sort_options": SORT_OPTIONS,
            "sort_order_options": SORT_ORDER_OPTIONS,
            "total": len(children),
            "current_user": current_user,
        },
    )


@router.get("/table", response_class=HTMLResponse)
def children_table(
    request: Request,
    status: Optional[str] = Query(default="enrolled"),
    fields: list[str] = Query(default=[]),
    sort_by: str = Query(default="birth_date"),
    sort_order: str = Query(default="desc"),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    stmt = select(Child).options(
        selectinload(cast(Any, Child.classroom)),
        selectinload(cast(Any, Child.guardians)),
        selectinload(cast(Any, Child.family)).selectinload(
            cast(Any, Family.parent_accounts)
        ),
        selectinload(cast(Any, Child.older_sibling)),
        selectinload(cast(Any, Child.parent_links)).selectinload(
            cast(Any, ParentChildLink.parent_account)
        ),
    )
    if status and status != "all":
        stmt = stmt.where(Child.status == status)
    stmt = _apply_child_sort(stmt, sort_by, sort_order)
    children = session.exec(stmt).all()
    current_certifications = _current_certifications_for_children(session, children)

    if not fields:
        fields = [str(field["key"]) for field in CHILD_FIELDS if field["default"]]

    field_labels = {field["key"]: field["label"] for field in CHILD_FIELDS}
    return templates.TemplateResponse(
        request,
        "children/_table.html",
        {
            "request": request,
            "children": children,
            "current_certifications": current_certifications,
            "selected_fields": fields,
            "field_labels": field_labels,
            "total": len(children),
            "current_user": current_user,
        },
    )


@router.get("/new", response_class=HTMLResponse)
def new_child_form(
    request: Request,
    sibling_id: Optional[int] = Query(default=None),
    family_id: Optional[int] = Query(default=None),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_child_record_manager(current_user)
    inherit_from = _load_child(session, sibling_id) if sibling_id else None
    selected_family = (
        session.get(Family, family_id)
        if family_id
        else (inherit_from.family if inherit_from else None)
    )
    family_form_data = (
        family_form_data_from_family(selected_family)
        if selected_family
        else family_form_data_from_child(inherit_from)
        if inherit_from
        else family_form_data_from_family(None)
    )

    return _base_form_context(
        request,
        child=None,
        all_children=_all_children(session),
        classrooms=_all_classrooms(session),
        families=_all_families(session),
        selected_family_value=_selected_family_value(None, selected_family),
        family_form_data=family_form_data,
        current_user=current_user,
        action_url="/children/",
        submit_label="登録する",
        page_title="園児を追加",
        older_sibling_id=sibling_id,
        inherit_from=inherit_from,
    )


def _build_form_input(
    *,
    last_name: str,
    first_name: str,
    last_name_kana: str,
    first_name_kana: str,
    birth_date: Optional[str],
    enrollment_date: Optional[str],
    withdrawal_date: Optional[str],
    status: str,
    classroom_id: Optional[str],
    allergy: str,
    medical_notes: str,
    sex: Optional[ChildSex] = None,
) -> dict[str, str]:
    return {
        "last_name": last_name,
        "first_name": first_name,
        "last_name_kana": last_name_kana,
        "first_name_kana": first_name_kana,
        "sex": (sex or ChildSex.not_set).value,
        "birth_date": birth_date or "",
        "enrollment_date": enrollment_date or "",
        "withdrawal_date": withdrawal_date or "",
        "status": status,
        "classroom_id": classroom_id or "",
        "allergy": allergy,
        "medical_notes": medical_notes,
    }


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


def _family_form_data_from_input(
    *,
    family_name: str,
    home_address: str,
    home_phone: str,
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
) -> dict[str, object]:
    return build_family_form_data(
        family_name=family_name,
        home_address=home_address,
        home_phone=home_phone,
        guardians_data=_guardians_data_from_form(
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
        ),
    )


def _family_payload_from_input(
    *,
    family_name: str,
    home_address: str,
    home_phone: str,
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
) -> dict[str, object]:
    return build_family_payload(
        family_name=family_name,
        home_address=home_address,
        home_phone=home_phone,
        guardians_data=_guardians_data_from_form(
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
        ),
    )


def _selected_classroom_id_value(classroom_id: Optional[int]) -> str:
    return str(classroom_id) if classroom_id is not None else ""


def _resolve_classroom(
    session: Session, raw_classroom_id: Optional[str]
) -> tuple[Optional[Classroom], Optional[str]]:
    classroom_id = _parse_optional_int(raw_classroom_id)
    if classroom_id is None:
        return None, None

    classroom = session.get(Classroom, classroom_id)
    if not classroom:
        return None, "選択されたクラスが見つかりません。"
    return classroom, None


@router.post("/")
def create_child(
    request: Request,
    current_user=Depends(get_current_staff_user),
    last_name: str = Form(...),
    first_name: str = Form(...),
    last_name_kana: str = Form(...),
    first_name_kana: str = Form(...),
    registration_verification_name: str = Form(""),
    registration_verification_name_type: str = Form(""),
    sex: Optional[ChildSex] = Form(None),
    photos: PhotoUploads = Depends(photo_uploads),
    birth_date: Optional[str] = Form(None),
    enrollment_date: Optional[str] = Form(None),
    withdrawal_date: Optional[str] = Form(None),
    status: str = Form("enrolled"),
    classroom_id: str = Form(""),
    allergy: str = Form(""),
    medical_notes: str = Form(""),
    older_sibling_id: Optional[str] = Form(None),
    family_selection: str = Form("new"),
    family_name: str = Form(""),
    home_address: str = Form(""),
    home_phone: str = Form(""),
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
):
    require_child_record_manager(current_user)
    photo_error = ""
    try:
        photo_edits = photos.validate()
    except ValueError as exc:
        photo_error = str(exc)
        photo_edits = {}
    parsed_birth_date = _parse_date(birth_date)
    parsed_enrollment_date = _parse_date(enrollment_date)
    parsed_withdrawal_date = _parse_date(withdrawal_date)
    selected_family = _load_family(session, family_selection)
    selected_classroom, classroom_error = _resolve_classroom(session, classroom_id)

    if (
        photo_error
        or not parsed_birth_date
        or not parsed_enrollment_date
        or classroom_error
    ):
        return _base_form_context(
            request,
            child=None,
            all_children=_all_children(session),
            classrooms=_all_classrooms(session),
            families=_all_families(session),
            selected_family_value=_selected_family_value(None, selected_family),
            family_form_data=_family_form_data_from_input(
                family_name=family_name,
                home_address=home_address,
                home_phone=home_phone,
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
            ),
            current_user=current_user,
            action_url="/children/",
            submit_label="登録する",
            page_title="園児を追加",
            form_error=photo_error or classroom_error or "生年月日と入園日は必須です。",
            form_data=_build_form_input(
                last_name=last_name,
                first_name=first_name,
                last_name_kana=last_name_kana,
                first_name_kana=first_name_kana,
                sex=sex,
                birth_date=birth_date,
                enrollment_date=enrollment_date,
                withdrawal_date=withdrawal_date,
                status=status,
                classroom_id=classroom_id,
                allergy=allergy,
                medical_notes=medical_notes,
            ),
            older_sibling_id=int(older_sibling_id)
            if older_sibling_id and older_sibling_id.isdigit()
            else None,
        )

    try:
        normalized_status = ChildStatus(status)
    except ValueError:
        normalized_status = ChildStatus.enrolled

    allergies = [
        item.strip() for item in allergy.replace("、", ",").split(",") if item.strip()
    ]
    child = Child(
        last_name=last_name.strip(),
        first_name=first_name.strip(),
        last_name_kana=last_name_kana.strip(),
        first_name_kana=first_name_kana.strip(),
        registration_verification_name=registration_verification_name.strip() or None,
        registration_verification_name_type=registration_verification_name_type
        if registration_verification_name_type in {"kana", "latin"}
        else None,
        sex=sex or ChildSex.not_set,
        birth_date=parsed_birth_date,
        enrollment_date=parsed_enrollment_date,
        withdrawal_date=parsed_withdrawal_date,
        status=normalized_status,
        classroom_id=selected_classroom.id if selected_classroom else None,
        older_sibling_id=int(older_sibling_id)
        if older_sibling_id and older_sibling_id.isdigit()
        else None,
        extra_data={"allergy": allergies, "medical_notes": medical_notes or ""},
    )
    session.add(child)
    session.flush()

    if selected_family:
        move_child_to_family(session, child, selected_family)
        family = selected_family
    else:
        family = create_family_for_child(
            session,
            child,
            family_name=(family_name or "").strip() or f"{child.last_name}家",
        )

    apply_family_shared_data(
        session,
        family,
        _family_payload_from_input(
            family_name=(family_name or "").strip() or family.family_name,
            home_address=home_address,
            home_phone=home_phone,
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
        ),
    )

    if "child" in photo_edits:
        child.photo_id = save_photo(session, photo_edits["child"], child_id=child.id)
        session.add(child)
    apply_family_photo_edits(session, family, photo_edits)
    sync_health_records_from_legacy_extra_data(
        session, child, actor_name=current_user.name
    )
    record_child_profile_history(
        session,
        child,
        actor_name=current_user.name,
        action="created",
        recorded_at=child.created_at,
    )
    from pims_service import sync_core_child_to_pims

    sync_core_child_to_pims(session, child)
    commit_with_retry(session)
    invalidate_children_cache()
    return RedirectResponse(url="/children/", status_code=303)


def _history_presentation(history: ChildProfileHistory) -> dict[str, object]:
    snapshot = history.snapshot or {}
    source = snapshot.get("_history_source")
    is_parent_request = source == "parent_request"
    is_health_management = source == "health_management"
    if history.action == "created":
        action_label = "新規登録"
    elif is_parent_request:
        action_label = "保護者申請"
    elif history.action == "health_baseline":
        action_label = "健康管理・初期状態"
    elif is_health_management:
        action_label = "健康管理"
    else:
        action_label = "更新"

    if is_parent_request:
        actor_label = f"承認: {history.actor_name}"
    elif is_health_management and history.action != "health_baseline":
        actor_label = f"更新: {history.actor_name}"
    else:
        actor_label = history.actor_name

    if history.action == "created":
        changed_labels = ["プロフィール一式"]
    elif history.action == "health_baseline":
        changed_labels = ["アレルギー詳細一式"]
    elif is_health_management:
        changed_labels = allergy_change_labels(history) or changed_field_labels(history)
    else:
        changed_labels = changed_field_labels(history)

    return {
        "history": history,
        "is_parent_request": is_parent_request,
        "is_health_management": is_health_management,
        "action_label": action_label,
        "actor_label": actor_label,
        "requester_label": (
            f"申請者: {snapshot.get('_requester_name', '保護者')}"
            if is_parent_request
            else ""
        ),
        "recorded_at_label": format_jst_datetime(history.recorded_at) + " JST",
        "changed_labels": changed_labels,
    }


@router.get("/{child_id}/history", response_class=HTMLResponse)
def child_profile_history_list(
    request: Request,
    child_id: int,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_child_record_manager(current_user)
    child = _load_child(session, child_id)
    ensure_initial_child_profile_history(session, child)
    annotate_legacy_parent_request_histories(session, child_id)
    commit_with_retry(session)

    histories = session.exec(
        select(ChildProfileHistory)
        .where(ChildProfileHistory.child_id == child_id)
        .order_by(
            col(ChildProfileHistory.recorded_at).desc(),
            col(ChildProfileHistory.id).desc(),
        )
    ).all()
    history_items = [_history_presentation(history) for history in histories]
    return templates.TemplateResponse(
        request,
        "children/history_list.html",
        {
            "request": request,
            "child": child,
            "history_items": history_items,
            "current_user": current_user,
        },
    )


@router.get("/{child_id}/history/{history_id}", response_class=HTMLResponse)
def child_profile_history_detail(
    request: Request,
    child_id: int,
    history_id: int,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_child_record_manager(current_user)
    child = _load_child(session, child_id)
    if annotate_legacy_parent_request_histories(session, child_id):
        commit_with_retry(session)
    history = session.exec(
        select(ChildProfileHistory).where(
            ChildProfileHistory.id == history_id,
            ChildProfileHistory.child_id == child_id,
        )
    ).first()
    if not history:
        raise HTTPException(status_code=404, detail="変更履歴が見つかりません")

    presentation = _history_presentation(history)
    allergy_items = allergy_items_for_history(history)
    allergy_field_change_count = sum(
        1 for item in allergy_items for field in item["fields"] if field["changed"]
    )

    return templates.TemplateResponse(
        request,
        "children/history_detail.html",
        {
            "request": request,
            "child": child,
            "history": history,
            "action_label": presentation["action_label"],
            "is_parent_request": presentation["is_parent_request"],
            "is_health_management": presentation["is_health_management"],
            "requester_name": (history.snapshot or {}).get("_requester_name", "保護者"),
            "recorded_at_label": format_jst_datetime(history.recorded_at) + " JST",
            "profile_groups": profile_groups_for_history(history),
            "show_allergy_details": "_allergy_records" in (history.snapshot or {}),
            "allergy_items": allergy_items,
            "changed_count": len(history.changes or {}) + allergy_field_change_count,
            "current_user": current_user,
        },
    )


@router.get("/{child_id}", response_class=HTMLResponse)
def child_detail(
    request: Request,
    child_id: int,
    child_records_denied: bool = Query(default=False),
    care_message: str = Query(default=""),
    care_error: str = Query(default=""),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    child = _load_child(session, child_id)
    family_children = _sorted_family_children(child)
    emergency_day = local_today()
    from parent_account_lifecycle import parent_lifecycle_states

    family_parent_accounts = (
        sorted(
            child.family.parent_accounts,
            key=lambda account: (account.display_name or "", account.id or 0),
        )
        if child.family and child.family.parent_accounts
        else []
    )
    guardian_profiles = child.family.guardian_profiles() if child.family else []
    assert child.id is not None
    care_certifications = list_certifications(session, child.id)
    active_care_certification = current_certification(session, child.id)
    config, _ = effective_config(session)

    return templates.TemplateResponse(
        request,
        "children/detail.html",
        {
            "request": request,
            "child": child,
            "current_user": current_user,
            "guardian_profiles": guardian_profiles,
            "care_certifications": care_certifications,
            "active_care_certification": active_care_certification,
            "care_time_categories": list(CareTimeCategory),
            "care_need_reasons": list(CareNeedReason),
            "care_message": care_message,
            "care_error": care_error,
            "family_children": family_children,
            "emergency_day": emergency_day,
            "emergency": load_orders(session, child, emergency_day),
            "emergency_history": session.exec(
                child_orders(child)
                .order_by(None)
                .order_by(
                    col(ChildEmergencyOrder.updated_at).desc(),
                    col(ChildEmergencyOrder.revision).desc(),
                )
            ).all(),
            "family_parent_accounts": family_parent_accounts,
            "parent_lifecycle_states": parent_lifecycle_states(
                session, family_parent_accounts
            ),
            "family_parent_accounts_by_id": {
                account.id: account for account in family_parent_accounts
            },
            "can_access_observation_records": can_view_observation_records(
                session,
                current_user,
                child,
            ),
            "can_view_progress_records": can_view_progress_records(
                session,
                current_user,
                child,
                config,
            ),
            "child_records_denied": child_records_denied,
        },
    )


@router.get("/{child_id}/edit", response_class=HTMLResponse)
def edit_child_form(
    request: Request,
    child_id: int,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_child_record_manager(current_user)
    child = _load_child(session, child_id)
    return _base_form_context(
        request,
        child=child,
        all_children=_all_children(session),
        classrooms=_all_classrooms(session),
        families=_all_families(session),
        selected_family_value=_selected_family_value(child, child.family),
        family_form_data=family_form_data_from_child(child),
        current_user=current_user,
        action_url=f"/children/{child_id}/edit",
        submit_label="更新する",
        page_title=f"{child.full_name} を編集",
    )


@router.post("/{child_id}/edit")
def update_child(
    request: Request,
    child_id: int,
    current_user=Depends(get_current_staff_user),
    last_name: str = Form(...),
    first_name: str = Form(...),
    last_name_kana: str = Form(...),
    first_name_kana: str = Form(...),
    registration_verification_name: str = Form(""),
    registration_verification_name_type: str = Form(""),
    sex: Optional[ChildSex] = Form(None),
    photos: PhotoUploads = Depends(photo_uploads),
    birth_date: Optional[str] = Form(None),
    enrollment_date: Optional[str] = Form(None),
    withdrawal_date: Optional[str] = Form(None),
    status: str = Form("enrolled"),
    classroom_id: str = Form(""),
    allergy: str = Form(""),
    medical_notes: str = Form(""),
    family_selection: str = Form("new"),
    family_name: str = Form(""),
    home_address: str = Form(""),
    home_phone: str = Form(""),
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
):
    require_child_record_manager(current_user)
    child = _load_child(session, child_id)
    previous_snapshot = build_child_profile_snapshot(session, child)
    ensure_initial_child_profile_history(session, child, snapshot=previous_snapshot)
    old_family_id = child.family_id
    old_registration_identity = (
        child.registration_verification_name,
        child.registration_verification_name_type,
        child.birth_date,
    )
    photo_error = ""
    try:
        photo_edits = photos.validate()
    except ValueError as exc:
        photo_error = str(exc)
        photo_edits = {}
    parsed_birth_date = _parse_date(birth_date)
    parsed_enrollment_date = _parse_date(enrollment_date)
    parsed_withdrawal_date = _parse_date(withdrawal_date)
    selected_family = _load_family(session, family_selection)
    selected_classroom, classroom_error = _resolve_classroom(session, classroom_id)

    if (
        photo_error
        or not parsed_birth_date
        or not parsed_enrollment_date
        or classroom_error
    ):
        return _base_form_context(
            request,
            child=child,
            all_children=_all_children(session),
            classrooms=_all_classrooms(session),
            families=_all_families(session),
            selected_family_value=_selected_family_value(child, selected_family),
            family_form_data=_family_form_data_from_input(
                family_name=family_name,
                home_address=home_address,
                home_phone=home_phone,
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
            ),
            current_user=current_user,
            action_url=f"/children/{child_id}/edit",
            submit_label="更新する",
            page_title=f"{child.full_name} を編集",
            form_error=photo_error or classroom_error or "生年月日と入園日は必須です。",
            form_data=_build_form_input(
                last_name=last_name,
                first_name=first_name,
                last_name_kana=last_name_kana,
                first_name_kana=first_name_kana,
                sex=sex,
                birth_date=birth_date,
                enrollment_date=enrollment_date,
                withdrawal_date=withdrawal_date,
                status=status,
                classroom_id=classroom_id,
                allergy=allergy,
                medical_notes=medical_notes,
            ),
        )

    try:
        normalized_status = ChildStatus(status)
    except ValueError:
        normalized_status = ChildStatus.enrolled

    allergies = [
        item.strip() for item in allergy.replace("、", ",").split(",") if item.strip()
    ]
    child.last_name = last_name.strip()
    child.first_name = first_name.strip()
    child.last_name_kana = last_name_kana.strip()
    child.first_name_kana = first_name_kana.strip()
    child.registration_verification_name = (
        registration_verification_name.strip() or None
    )
    child.registration_verification_name_type = (
        registration_verification_name_type
        if registration_verification_name_type in {"kana", "latin"}
        else None
    )
    if sex is not None:
        child.sex = sex
    child.birth_date = parsed_birth_date
    child.enrollment_date = parsed_enrollment_date
    child.withdrawal_date = parsed_withdrawal_date
    child.status = normalized_status
    child.classroom_id = selected_classroom.id if selected_classroom else None
    child.extra_data = {"allergy": allergies, "medical_notes": medical_notes or ""}
    child.updated_at = utc_now()
    session.add(child)
    session.flush()
    if old_registration_identity != (
        child.registration_verification_name,
        child.registration_verification_name_type,
        child.birth_date,
    ):
        linked_parent_ids = session.exec(
            select(ParentChildLink.parent_account_id).where(
                ParentChildLink.child_id == child.id
            )
        ).all()
        if linked_parent_ids:
            for registration in session.exec(
                select(ParentRegistrationRequest).where(
                    col(ParentRegistrationRequest.parent_account_id).in_(
                        linked_parent_ids
                    ),
                    col(ParentRegistrationRequest.status).in_(
                        ["invited", "pending_review", "approved"]
                    ),
                )
            ).all():
                registration.status = "cancelled"
                registration.invitation_token_hash = None
                registration.completion_token_hash = None
                registration.updated_at = utc_now()
                session.add(registration)

    if selected_family:
        move_child_to_family(session, child, selected_family)
        family = selected_family
    else:
        if old_family_id is not None:
            child.family_id = None
            session.add(child)
            session.flush()
        family = create_family_for_child(
            session,
            child,
            family_name=(family_name or "").strip() or f"{child.last_name}家",
        )

    apply_family_shared_data(
        session,
        family,
        _family_payload_from_input(
            family_name=(family_name or "").strip() or family.family_name,
            home_address=home_address,
            home_phone=home_phone,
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
        ),
    )

    if old_family_id and old_family_id != family.id:
        previous_family = session.exec(
            select(Family)
            .options(
                selectinload(cast(Any, Family.children)),
                selectinload(cast(Any, Family.parent_accounts)),
            )
            .where(Family.id == old_family_id)
        ).first()
        if previous_family:
            sync_parent_child_links(session, previous_family)

    if "child" in photo_edits:
        child.photo_id = save_photo(session, photo_edits["child"], child_id=child.id)
        session.add(child)
    apply_family_photo_edits(session, family, photo_edits)
    sync_health_records_from_legacy_extra_data(
        session, child, actor_name=current_user.name
    )
    record_child_profile_history(
        session,
        child,
        actor_name=current_user.name,
        previous_snapshot=previous_snapshot,
    )
    from pims_service import sync_core_child_to_pims

    sync_core_child_to_pims(session, child)
    commit_with_retry(session)
    invalidate_children_cache()
    return RedirectResponse(url="/children/", status_code=303)


@router.get("/photos/{photo_id}")
def get_profile_photo(
    photo_id: str,
    current_user=Depends(get_current_staff_user),
    session: Session = Depends(get_session),
):
    return photo_response(session, photo_id)


def _oral_order_page(
    request,
    session,
    staff,
    child,
    target_day,
    *,
    use_usual=False,
    attempted=None,
    informant="",
    error="",
    status=200,
):
    state = load_orders(session, child, target_day)
    editor = base_editor_context(child, state, True)
    if target_day:
        usual, answer = state["usual"], state["answer"]
        candidates = usual.contacts if usual else []
        initial = (
            answer.contacts
            if answer and answer.mode != "withdraw" and not use_usual
            else candidates
        )
        editor = dict(
            candidates=candidates, initial=initial or [{"label": "", "phone": ""}]
        )
    today_answer = (
        load_orders(session, child, local_today())["answer"] if not target_day else None
    )
    return templates.TemplateResponse(
        request,
        "children/emergency_oral.html",
        dict(
            request=request,
            current_user=staff,
            child=child,
            emergency=state,
            target_day=target_day,
            has_today_answer=today_answer and today_answer.mode != "withdraw",
            informant=informant,
            form_data=attempted or {},
            error=error,
            **editor,
        ),
        status_code=status,
        headers={"Cache-Control": "private, no-store"},
    )


@router.get("/{child_id}/emergency-contacts/oral", response_class=HTMLResponse)
def oral_order(
    request: Request,
    child_id: int,
    scope: str = "day",
    day: Optional[date] = None,
    usual: bool = False,
    session: Session = Depends(get_session),
    staff=Depends(get_current_staff_user),
):
    require_can_edit(staff)
    if scope not in ("base", "day"):
        raise HTTPException(400, "記録する連絡順を選んでください。")
    child = _load_child(session, child_id)
    return _oral_order_page(
        request,
        session,
        staff,
        child,
        None if scope == "base" else day or local_today(),
        use_usual=usual,
    )


@router.post("/{child_id}/emergency-contacts/oral")
def save_oral_order(
    request: Request,
    child_id: int,
    scope: str = Form(...),
    day: Optional[date] = Form(None),
    informant: str = Form(""),
    base_revision: int = Form(...),
    day_revision: int = Form(0),
    emergency_label: list[str] = Form(default=[]),
    emergency_phone: list[str] = Form(default=[]),
    session: Session = Depends(get_session),
    staff=Depends(get_current_staff_user),
):
    require_can_edit(staff)
    child = _load_child(session, child_id)
    if scope not in ("base", "day") or (scope == "day") != (day is not None):
        raise HTTPException(400, "記録する日と連絡順を選んでください。")
    informant = informant.strip()
    try:
        if not informant or len(informant) > 80:
            raise HTTPException(400, "伝えてくれた方を80文字以内で入力してください。")
        save_order(
            session,
            child,
            day,
            "change" if day else "base",
            emergency_label,
            emergency_phone,
            base_revision,
            day_revision,
            author=staff.name,
            actor_id=str(staff.user_id) if staff.user_id else None,
            source="oral",
            informant=informant,
        )
        commit_with_retry(session)
    except HTTPException as exc:
        session.rollback()
        return _oral_order_page(
            request,
            session,
            staff,
            child,
            day,
            informant=informant,
            attempted=dict(
                emergency_rows=list(zip(emergency_label, emergency_phone)),
                base_revision=base_revision,
                day_revision=day_revision,
            ),
            error=str(exc.detail),
            status=exc.status_code,
        )
    return RedirectResponse(f"/children/{child_id}#family-emergency", status_code=303)
