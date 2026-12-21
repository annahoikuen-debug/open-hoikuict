from __future__ import annotations

import json
from datetime import date
from typing import Optional

from fastapi import APIRouter, Depends, Form, HTTPException, Query, Request
from fastapi.responses import HTMLResponse, RedirectResponse
from sqlalchemy import update
from sqlalchemy.orm import selectinload
from sqlmodel import Session, select

from audit_logger import record_audit_event
from auth import get_current_staff_user, require_can_edit
from cache_service import get_cached_classrooms
from child_health_service import (
    build_health_attention_labels,
    build_health_check_chart_records,
    build_measurement_chart_payload,
    expired_allergy_count,
    get_or_create_child_health_profile,
    has_priority_management_items,
    health_check_is_stale,
    latest_health_check,
    latest_measurement_summary,
    load_allergies_for_children,
    load_child_allergies,
    load_health_check_records,
    load_health_overview_records_for_children,
    load_health_profiles_for_children,
    notify_fever_to_guardians,
    sync_child_extra_data_from_health_records,
    sync_health_records_from_legacy_extra_data,
)
from child_profile_history import (
    build_allergy_records_snapshot,
    build_child_profile_snapshot,
    ensure_health_allergy_baseline,
    ensure_initial_child_profile_history,
    record_child_profile_history,
)
from csrf import verify_csrf
from database import commit_with_retry, get_session
from models import (
    AllergenCategory,
    AllergySeverity,
    Child,
    ChildAllergy,
    ChildHealthProfile,
    Classroom,
    HealthCheckCorrection,
    HealthCheckRecord,
    HealthCheckType,
    ParentMedicalResponse,
)
from parent_medical_service import (
    current_values,
    lock_child,
    require_current,
    revision,
    staff_medical_context,
)
from time_utils import local_today, utc_now

router = APIRouter(tags=["child_health"])
child_router = APIRouter(prefix="/children/{child_id}/health", tags=["child_health"])
from template_utils import create_templates

templates = create_templates()


def _prepare_allergy_history(session: Session, child: Child):
    previous_snapshot = build_child_profile_snapshot(session, child)
    ensure_initial_child_profile_history(session, child, snapshot=previous_snapshot)
    previous_allergies = build_allergy_records_snapshot(session, child.id)
    ensure_health_allergy_baseline(session, child, previous_allergies)
    return previous_snapshot, previous_allergies


def _record_allergy_history(
    session: Session,
    child: Child,
    *,
    current_user,
    previous_snapshot,
    previous_allergies,
):
    current_allergies = build_allergy_records_snapshot(session, child.id)
    record_child_profile_history(
        session,
        child,
        actor_name=current_user.name,
        previous_snapshot=previous_snapshot,
        source="health_management",
        allergy_before=previous_allergies,
        allergy_after=current_allergies,
    )


def _load_child(session: Session, child_id: int) -> Child:
    child = session.exec(
        select(Child)
        .options(selectinload(Child.classroom), selectinload(Child.family))
        .where(Child.id == child_id)
    ).first()
    if child is None:
        raise HTTPException(status_code=404, detail="園児が見つかりません")
    return child


def _ensure_health_records(session: Session, child: Child) -> None:
    if sync_health_records_from_legacy_extra_data(session, child):
        commit_with_retry(session)
        session.refresh(child)


def _parse_optional_date(raw_value: Optional[str]) -> Optional[date]:
    value = str(raw_value or "").strip()
    if not value:
        return None
    try:
        return date.fromisoformat(value)
    except ValueError:
        return None


def _parse_optional_float(raw_value: Optional[str]) -> Optional[float]:
    value = str(raw_value or "").strip()
    if not value:
        return None
    try:
        return float(value)
    except ValueError:
        return None


def _parse_optional_int(raw_value: Optional[str]) -> Optional[int]:
    value = str(raw_value or "").strip()
    if not value:
        return None
    try:
        return int(value)
    except ValueError:
        return None


def _checked(raw_value: Optional[str]) -> bool:
    return str(raw_value or "").lower() in {"on", "true", "1", "yes"}


def _normalize_range_key(raw_value: Optional[str]) -> str:
    return raw_value if raw_value in {"1y", "all"} else "1y"


def _normalize_status(raw_value: Optional[str]) -> str:
    return (
        raw_value
        if raw_value in {"enrolled", "all", "graduated", "withdrawn"}
        else "enrolled"
    )


def _normalize_attention(raw_value: Optional[str]) -> str:
    return raw_value if raw_value in {"all", "needs_attention"} else "all"


def _matches_health_search(child: Child, search_text: str) -> bool:
    normalized = search_text.strip().lower()
    if not normalized:
        return True

    candidates = [
        child.full_name,
        child.full_name_kana,
        child.classroom.name if child.classroom else "",
        child.family.family_name if child.family else "",
    ]
    return any(normalized in str(candidate or "").lower() for candidate in candidates)


@router.get("/health", response_class=HTMLResponse)
def health_overview(
    request: Request,
    status: str = Query(default="enrolled"),
    attention: str = Query(default="all"),
    classroom_id: Optional[str] = Query(default=None),
    q: str = Query(default=""),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    current_status = _normalize_status(status)
    current_attention = _normalize_attention(attention)
    current_classroom_id = _parse_optional_int(classroom_id)

    classrooms = get_cached_classrooms(session)
    statement = (
        select(Child)
        .options(selectinload(Child.classroom), selectinload(Child.family))
        .outerjoin(Classroom, Child.classroom_id == Classroom.id)
        .order_by(
            Classroom.id.is_(None),
            Classroom.display_order,
            Classroom.id,
            Child.last_name_kana == "",
            Child.last_name_kana,
            Child.first_name_kana,
            Child.id,
        )
    )
    if current_status != "all":
        statement = statement.where(Child.status == current_status)
    if current_classroom_id is not None:
        statement = statement.where(Child.classroom_id == current_classroom_id)

    children = session.exec(statement).all()

    child_ids = [child.id for child in children if child.id is not None]
    profiles_by_child_id = load_health_profiles_for_children(session, child_ids)
    pending_medical = (
        set(
            session.exec(
                select(ParentMedicalResponse.child_id)
                .distinct()
                .where(
                    ParentMedicalResponse.child_id.in_(child_ids),
                    ParentMedicalResponse.status == "pending",
                )
            ).all()
        )
        if child_ids
        else set()
    )
    allergies_by_child_id = load_allergies_for_children(
        session, child_ids, include_inactive=False
    )
    checks_by_child_id = load_health_overview_records_for_children(session, child_ids)
    today_date = local_today()

    rows: list[dict[str, object]] = []
    for child in children:
        profile = profiles_by_child_id.get(child.id)
        allergies = allergies_by_child_id.get(child.id, [])
        check_records = checks_by_child_id.get(child.id, [])
        attention_labels = build_health_attention_labels(
            profile=profile,
            allergies=allergies,
            check_records=check_records,
            today=today_date,
        )
        if current_attention == "needs_attention" and not attention_labels:
            continue
        if not _matches_health_search(child, q):
            continue

        chart_records = build_health_check_chart_records(check_records, range_key="all")
        rows.append(
            {
                "child": child,
                "profile": profile,
                "allergies": allergies,
                "active_allergy_count": len(allergies),
                "expired_allergy_count": expired_allergy_count(
                    allergies, today=today_date
                ),
                "latest_record": latest_health_check(check_records),
                "latest_height": latest_measurement_summary(chart_records, "height_cm"),
                "latest_weight": latest_measurement_summary(chart_records, "weight_kg"),
                "health_check_stale": health_check_is_stale(check_records),
                "attention_labels": attention_labels,
                "medical_waiting": child.id in pending_medical,
            }
        )

    summary = {
        "children_count": len(rows),
        "attention_count": sum(1 for row in rows if row["attention_labels"]),
        "priority_management_count": sum(
            1 for row in rows if has_priority_management_items(row["profile"])
        ),
        "expired_allergy_children_count": sum(
            1 for row in rows if row["expired_allergy_count"]
        ),
    }

    return templates.TemplateResponse(
        request,
        "health/overview.html",
        {
            "request": request,
            "current_user": current_user,
            "rows": rows,
            "summary": summary,
            "classrooms": classrooms,
            "current_status": current_status,
            "current_attention": current_attention,
            "current_classroom_id": current_classroom_id,
            "current_query": q,
        },
    )


def _profile_form_data(profile: ChildHealthProfile) -> dict[str, object]:
    return {
        "blood_type": profile.blood_type or "",
        "primary_doctor_name": profile.primary_doctor_name or "",
        "primary_doctor_phone": profile.primary_doctor_phone or "",
        "primary_doctor_address": profile.primary_doctor_address or "",
        "hospital_name": profile.hospital_name or "",
        "hospital_phone": profile.hospital_phone or "",
        "has_allergy": profile.has_allergy,
        "has_epipen": profile.has_epipen,
        "has_anaphylaxis": profile.has_anaphylaxis,
        "has_febrile_seizure": profile.has_febrile_seizure,
        "has_nursemaids_elbow": profile.has_nursemaids_elbow,
        "has_medication": profile.has_medication,
        "other_management_items": profile.other_management_items or "",
        "epipen_storage_location": profile.epipen_storage_location or "",
        "medical_history": profile.medical_history or "",
        "disability_info": profile.disability_info or "",
        "current_medications": profile.current_medications or "",
        "breastfed": profile.breastfed,
        "formula_type": profile.formula_type or "",
        "food_texture_level": profile.food_texture_level or "",
        "religious_dietary": profile.religious_dietary or "",
        "other_dietary_restrictions": profile.other_dietary_restrictions or "",
        "developmental_notes": profile.developmental_notes or "",
        "psychological_notes": profile.psychological_notes or "",
        "family_health_notes": profile.family_health_notes or "",
        "other_notes": profile.other_notes or "",
    }


def _allergy_form_data(
    form_data: Optional[dict[str, object]] = None,
) -> dict[str, object]:
    if form_data is not None:
        return form_data
    return {
        "allergy_id": "",
        "allergen_category": AllergenCategory.other_food.value,
        "allergen_name": "",
        "severity": AllergySeverity.mild.value,
        "symptoms": "",
        "diagnosis_confirmed": False,
        "diagnosis_date": "",
        "treating_doctor": "",
        "removal_required": True,
        "substitute_food": "",
        "action_plan": "",
        "source_document": "",
        "source_document_date": "",
        "valid_until": "",
        "notes": "",
    }


def _allergy_form_data_from_record(allergy: ChildAllergy) -> dict[str, object]:
    return _allergy_form_data(
        {
            "allergy_id": str(allergy.id or ""),
            "allergen_category": allergy.allergen_category.value,
            "allergen_name": allergy.allergen_name,
            "severity": allergy.severity.value,
            "symptoms": allergy.symptoms or "",
            "diagnosis_confirmed": allergy.diagnosis_confirmed,
            "diagnosis_date": allergy.diagnosis_date.isoformat()
            if allergy.diagnosis_date
            else "",
            "treating_doctor": allergy.treating_doctor or "",
            "removal_required": allergy.removal_required,
            "substitute_food": allergy.substitute_food or "",
            "action_plan": allergy.action_plan or "",
            "source_document": allergy.source_document or "",
            "source_document_date": allergy.source_document_date.isoformat()
            if allergy.source_document_date
            else "",
            "valid_until": allergy.valid_until.isoformat()
            if allergy.valid_until
            else "",
            "notes": allergy.notes or "",
        }
    )


def _check_form_data(
    form_data: Optional[dict[str, object]] = None,
) -> dict[str, object]:
    if form_data is not None:
        return form_data
    return {
        "check_type": HealthCheckType.periodic.value,
        "checked_at": local_today().isoformat(),
        "height_cm": "",
        "weight_kg": "",
        "temperature": "",
        "heart_rate": "",
        "respiratory_rate": "",
        "general_condition": "",
        "overall_result": "",
        "doctor_name": "",
        "observer_name": "",
        "requires_followup": False,
        "followup_notes": "",
    }


@child_router.get("", response_class=HTMLResponse)
def health_summary(
    request: Request,
    child_id: int,
    notice: Optional[str] = Query(default=None),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    child = _load_child(session, child_id)
    _ensure_health_records(session, child)
    profile = get_or_create_child_health_profile(session, child)
    allergies = load_child_allergies(session, child_id, include_inactive=False)
    check_records = load_health_check_records(session, child_id)
    chart_records = build_health_check_chart_records(check_records, range_key="all")
    latest_record = latest_health_check(check_records)
    expired_allergies = [
        allergy
        for allergy in allergies
        if allergy.valid_until is not None and allergy.valid_until < local_today()
    ]

    # 児童健康情報の閲覧を監査ログに記録
    client_ip = request.client.host if request.client else None
    record_audit_event(
        actor_user_id=str(getattr(current_user, "id", None))
        if getattr(current_user, "id", None) is not None
        else None,
        actor_role=current_user.role.value
        if hasattr(current_user, "role") and current_user.role is not None
        else None,
        target_resource="child_health",
        resource_id=str(child_id),
        action="VIEW",
        ip_address=client_ip,
        detail={"child_id": child_id},
    )

    attention_labels = build_health_attention_labels(
        profile=profile,
        allergies=allergies,
        check_records=check_records,
        child=child,
    )

    return templates.TemplateResponse(
        request,
        "health/summary.html",
        {
            "request": request,
            "current_user": current_user,
            "child": child,
            "profile": profile,
            "allergies": allergies,
            "expired_allergies": expired_allergies,
            **staff_medical_context(session, child_id),
            "latest_record": latest_record,
            "latest_height": latest_measurement_summary(chart_records, "height_cm"),
            "latest_weight": latest_measurement_summary(chart_records, "weight_kg"),
            "health_check_stale": health_check_is_stale(check_records),
            "attention_labels": attention_labels,
            "today_date": local_today(),
            "notice": {
                "profile_updated": "健康プロフィールを更新しました。",
                "allergy_created": "アレルギー情報を追加しました。",
                "allergy_updated": "アレルギー情報を更新しました。",
                "check_created": "健康診断記録を追加しました。",
            }.get(notice or "", ""),
        },
    )


@child_router.get("/medications", response_class=HTMLResponse)
def medication_list(
    request: Request,
    child_id: int,
    notice: Optional[str] = Query(default=None),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_can_edit(current_user)
    child = _load_child(session, child_id)
    from medication_service import load_medications_for_child_date

    medications = load_medications_for_child_date(session, child_id, local_today())
    csrf_token = getattr(request.state, "csrf_token", "")
    return templates.TemplateResponse(
        request,
        "health/medications.html",
        {
            "request": request,
            "current_user": current_user,
            "child": child,
            "medications": medications,
            "csrf_token": csrf_token,
            "today_date": local_today(),
            "notice": {
                "administered": "与薬実施を記録しました。第2職員の確認をお願いします。",
                "confirmed": "与薬を確認しました。",
                "voided": "与薬記録を無効化しました。",
                "requested": "与薬依頼を登録しました。",
            }.get(notice or "", ""),
        },
    )


@child_router.post("/medications", dependencies=[Depends(verify_csrf)])
def medication_add(
    request: Request,
    child_id: int,
    medication_name: str = Form(...),
    administration_time: str = Form(...),
    dosage: str = Form(""),
    note: str = Form(""),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_can_edit(current_user)
    _load_child(session, child_id)
    from medication_service import request_medication

    record = request_medication(
        session,
        child_id=child_id,
        target_date=local_today(),
        medication_name=medication_name,
        administration_time=administration_time,
        dosage=dosage,
        note=note,
    )
    commit_with_retry(session)
    return RedirectResponse(
        url=f"/children/{child_id}/health/medications?notice=requested&record={record.id}",
        status_code=303,
    )


@child_router.post(
    "/medications/{medication_id}/administer", dependencies=[Depends(verify_csrf)]
)
def medication_administer(
    request: Request,
    child_id: int,
    medication_id: int,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_can_edit(current_user)
    _load_child(session, child_id)
    from medication_service import administer_medication

    administer_medication(
        session,
        medication_id=medication_id,
        staff_name=current_user.name,
        staff_user_id=getattr(current_user, "user_id", None),
    )
    commit_with_retry(session)
    return RedirectResponse(
        url=f"/children/{child_id}/health/medications?notice=administered",
        status_code=303,
    )


@child_router.post(
    "/medications/{medication_id}/confirm", dependencies=[Depends(verify_csrf)]
)
def medication_confirm(
    request: Request,
    child_id: int,
    medication_id: int,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_can_edit(current_user)
    _load_child(session, child_id)
    from medication_service import confirm_medication

    confirm_medication(
        session,
        medication_id=medication_id,
        staff_name=current_user.name,
        staff_user_id=getattr(current_user, "user_id", None),
    )
    commit_with_retry(session)
    return RedirectResponse(
        url=f"/children/{child_id}/health/medications?notice=confirmed",
        status_code=303,
    )


@child_router.post(
    "/medications/{medication_id}/void", dependencies=[Depends(verify_csrf)]
)
def medication_void(
    request: Request,
    child_id: int,
    medication_id: int,
    void_reason: str = Form(...),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_can_edit(current_user)
    _load_child(session, child_id)
    from medication_service import void_medication

    void_medication(
        session,
        medication_id=medication_id,
        staff_name=current_user.name,
        reason=void_reason,
    )
    commit_with_retry(session)
    return RedirectResponse(
        url=f"/children/{child_id}/health/medications?notice=voided",
        status_code=303,
    )


@child_router.get("/profile", response_class=HTMLResponse)
def health_profile_form(
    request: Request,
    child_id: int,
    notice: Optional[str] = Query(default=None),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    child = _load_child(session, child_id)
    _ensure_health_records(session, child)
    profile = get_or_create_child_health_profile(session, child)
    return templates.TemplateResponse(
        request,
        "health/profile.html",
        {
            "request": request,
            "current_user": current_user,
            "child": child,
            "profile": profile,
            "form_data": _profile_form_data(profile),
            **staff_medical_context(session, child_id),
            "medical_version": revision(
                child_id, None, current_values(session, child_id), None, None
            ),
            "notice": "健康プロフィールを更新しました。" if notice == "updated" else "",
            "form_error": "",
        },
    )


@child_router.post("/profile")
def update_health_profile(
    child_id: int,
    medical_version: Optional[str] = Form(None),
    blood_type: str = Form(""),
    primary_doctor_name: str = Form(""),
    primary_doctor_phone: str = Form(""),
    primary_doctor_address: str = Form(""),
    hospital_name: str = Form(""),
    hospital_phone: str = Form(""),
    has_allergy: Optional[str] = Form(None),
    has_epipen: Optional[str] = Form(None),
    has_anaphylaxis: Optional[str] = Form(None),
    has_febrile_seizure: Optional[str] = Form(None),
    has_nursemaids_elbow: Optional[str] = Form(None),
    has_medication: Optional[str] = Form(None),
    other_management_items: str = Form(""),
    epipen_storage_location: str = Form(""),
    medical_history: str = Form(""),
    disability_info: str = Form(""),
    current_medications: str = Form(""),
    breastfed: str = Form(""),
    formula_type: str = Form(""),
    food_texture_level: str = Form(""),
    religious_dietary: str = Form(""),
    other_dietary_restrictions: str = Form(""),
    developmental_notes: str = Form(""),
    psychological_notes: str = Form(""),
    family_health_notes: str = Form(""),
    other_notes: str = Form(""),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_can_edit(current_user)
    lock_child(session, child_id)
    child = _load_child(session, child_id)
    profile = get_or_create_child_health_profile(
        session, child, actor_name=current_user.name
    )
    if medical_version is not None:
        require_current(
            revision(child_id, None, current_values(session, child_id), None, None),
            medical_version,
        )
    now = utc_now()

    def _none_if_blank(value: str) -> Optional[str]:
        cleaned = value.strip()
        return cleaned or None

    profile.blood_type = _none_if_blank(blood_type)
    profile.primary_doctor_name = _none_if_blank(primary_doctor_name)
    profile.primary_doctor_phone = _none_if_blank(primary_doctor_phone)
    profile.primary_doctor_address = _none_if_blank(primary_doctor_address)
    profile.hospital_name = _none_if_blank(hospital_name)
    profile.hospital_phone = _none_if_blank(hospital_phone)
    profile.has_allergy = _checked(has_allergy)
    profile.has_epipen = _checked(has_epipen)
    profile.has_anaphylaxis = _checked(has_anaphylaxis)
    profile.has_febrile_seizure = _checked(has_febrile_seizure)
    profile.has_nursemaids_elbow = _checked(has_nursemaids_elbow)
    profile.has_medication = _checked(has_medication)
    profile.other_management_items = _none_if_blank(other_management_items)
    profile.epipen_storage_location = _none_if_blank(epipen_storage_location)
    profile.medical_history = _none_if_blank(medical_history)
    profile.disability_info = _none_if_blank(disability_info)
    profile.current_medications = _none_if_blank(current_medications)
    if breastfed == "yes":
        profile.breastfed = True
    elif breastfed == "no":
        profile.breastfed = False
    else:
        profile.breastfed = None
    profile.formula_type = _none_if_blank(formula_type)
    profile.food_texture_level = _none_if_blank(food_texture_level)
    profile.religious_dietary = _none_if_blank(religious_dietary)
    profile.other_dietary_restrictions = _none_if_blank(other_dietary_restrictions)
    profile.developmental_notes = _none_if_blank(developmental_notes)
    profile.psychological_notes = _none_if_blank(psychological_notes)
    profile.family_health_notes = _none_if_blank(family_health_notes)
    profile.other_notes = _none_if_blank(other_notes)
    profile.updated_by = current_user.name
    profile.updated_at = now
    session.add(profile)
    sync_child_extra_data_from_health_records(session, child, profile=profile)
    commit_with_retry(session)
    return RedirectResponse(
        url=f"/children/{child_id}/health/profile?notice=updated", status_code=303
    )


@child_router.get("/allergies", response_class=HTMLResponse)
def allergy_list(
    request: Request,
    child_id: int,
    notice: Optional[str] = Query(default=None),
    edit: Optional[int] = Query(default=None),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    child = _load_child(session, child_id)
    _ensure_health_records(session, child)
    allergies = load_child_allergies(session, child_id, include_inactive=True)
    editing_allergy = (
        next((allergy for allergy in allergies if allergy.id == edit), None)
        if edit is not None
        else None
    )
    return templates.TemplateResponse(
        request,
        "health/allergies.html",
        {
            "request": request,
            "current_user": current_user,
            "child": child,
            "allergies": allergies,
            "editing_allergy": editing_allergy,
            "form_data": _allergy_form_data_from_record(editing_allergy)
            if editing_allergy
            else _allergy_form_data(),
            "notice": {
                "created": "アレルギー情報を追加しました。",
                "updated": "アレルギー情報を更新しました。",
                "deactivated": "アレルギー情報を解除しました。",
                "reactivated": "アレルギー情報を再有効化しました。",
            }.get(notice or "", ""),
            "form_error": "",
            "allergen_categories": list(AllergenCategory),
            "allergy_severities": list(AllergySeverity),
        },
    )


@child_router.post("/allergies")
def save_allergy(
    request: Request,
    child_id: int,
    allergy_id: str = Form(""),
    allergen_category: str = Form(AllergenCategory.other_food.value),
    allergen_name: str = Form(""),
    severity: str = Form(AllergySeverity.mild.value),
    symptoms: str = Form(""),
    diagnosis_confirmed: Optional[str] = Form(None),
    diagnosis_date: str = Form(""),
    treating_doctor: str = Form(""),
    removal_required: Optional[str] = Form(None),
    substitute_food: str = Form(""),
    action_plan: str = Form(""),
    source_document: str = Form(""),
    source_document_date: str = Form(""),
    valid_until: str = Form(""),
    notes: str = Form(""),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_can_edit(current_user)
    child = _load_child(session, child_id)
    allergy_id_value = _parse_optional_int(allergy_id)
    existing_allergy = None
    if allergy_id_value is not None:
        existing_allergy = session.get(ChildAllergy, allergy_id_value)
        if existing_allergy is None or existing_allergy.child_id != child_id:
            raise HTTPException(
                status_code=404, detail="アレルギー情報が見つかりません"
            )

    try:
        category_value = AllergenCategory(allergen_category)
        severity_value = AllergySeverity(severity)
    except ValueError as exc:
        raise HTTPException(status_code=400, detail="アレルギー種別が不正です") from exc

    allergen_name_value = allergen_name.strip()
    diagnosis_date_value = _parse_optional_date(diagnosis_date)
    source_document_date_value = _parse_optional_date(source_document_date)
    valid_until_value = _parse_optional_date(valid_until)

    if not allergen_name_value:
        allergies = load_child_allergies(session, child_id, include_inactive=True)
        return templates.TemplateResponse(
            request,
            "health/allergies.html",
            {
                "request": request,
                "current_user": current_user,
                "child": child,
                "allergies": allergies,
                "editing_allergy": existing_allergy,
                "form_data": _allergy_form_data(
                    {
                        "allergy_id": allergy_id,
                        "allergen_category": allergen_category,
                        "allergen_name": allergen_name,
                        "severity": severity,
                        "symptoms": symptoms,
                        "diagnosis_confirmed": _checked(diagnosis_confirmed),
                        "diagnosis_date": diagnosis_date,
                        "treating_doctor": treating_doctor,
                        "removal_required": _checked(removal_required),
                        "substitute_food": substitute_food,
                        "action_plan": action_plan,
                        "source_document": source_document,
                        "source_document_date": source_document_date,
                        "valid_until": valid_until,
                        "notes": notes,
                    }
                ),
                "notice": "",
                "form_error": "アレルゲン名は必須です。",
                "allergen_categories": list(AllergenCategory),
                "allergy_severities": list(AllergySeverity),
            },
            status_code=400,
        )

    previous_snapshot, previous_allergies = _prepare_allergy_history(session, child)
    now = utc_now()
    if existing_allergy is None:
        allergy = ChildAllergy(
            child_id=child_id,
            created_by=current_user.name,
            created_at=now,
            is_active=True,
        )
    else:
        allergy = existing_allergy

    allergy.allergen_category = category_value
    allergy.allergen_name = allergen_name_value
    allergy.severity = severity_value
    allergy.symptoms = symptoms.strip() or None
    allergy.diagnosis_confirmed = _checked(diagnosis_confirmed)
    allergy.diagnosis_date = diagnosis_date_value
    allergy.treating_doctor = treating_doctor.strip() or None
    allergy.removal_required = _checked(removal_required)
    allergy.substitute_food = substitute_food.strip() or None
    allergy.action_plan = action_plan.strip() or None
    allergy.source_document = source_document.strip() or None
    allergy.source_document_date = source_document_date_value
    allergy.valid_until = valid_until_value
    allergy.notes = notes.strip() or None
    allergy.updated_by = current_user.name
    allergy.updated_at = now
    session.add(allergy)
    session.flush()
    sync_child_extra_data_from_health_records(session, child)
    _record_allergy_history(
        session,
        child,
        current_user=current_user,
        previous_snapshot=previous_snapshot,
        previous_allergies=previous_allergies,
    )
    commit_with_retry(session)
    notice_key = "updated" if existing_allergy is not None else "created"
    return RedirectResponse(
        url=f"/children/{child_id}/health/allergies?notice={notice_key}",
        status_code=303,
    )


@child_router.post("/allergies/{allergy_id}/deactivate")
def deactivate_allergy(
    child_id: int,
    allergy_id: int,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_can_edit(current_user)
    child = _load_child(session, child_id)
    allergy = session.get(ChildAllergy, allergy_id)
    if allergy is None or allergy.child_id != child_id:
        raise HTTPException(status_code=404, detail="アレルギー情報が見つかりません")

    previous_snapshot, previous_allergies = _prepare_allergy_history(session, child)
    allergy.is_active = False
    allergy.updated_by = current_user.name
    allergy.updated_at = utc_now()
    session.add(allergy)
    session.flush()
    sync_child_extra_data_from_health_records(session, child)
    _record_allergy_history(
        session,
        child,
        current_user=current_user,
        previous_snapshot=previous_snapshot,
        previous_allergies=previous_allergies,
    )
    commit_with_retry(session)
    return RedirectResponse(
        url=f"/children/{child_id}/health/allergies?notice=deactivated", status_code=303
    )


@child_router.post("/allergies/{allergy_id}/reactivate")
def reactivate_allergy(
    child_id: int,
    allergy_id: int,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_can_edit(current_user)
    child = _load_child(session, child_id)
    allergy = session.get(ChildAllergy, allergy_id)
    if allergy is None or allergy.child_id != child_id:
        raise HTTPException(status_code=404, detail="アレルギー情報が見つかりません")

    previous_snapshot, previous_allergies = _prepare_allergy_history(session, child)
    allergy.is_active = True
    allergy.updated_by = current_user.name
    allergy.updated_at = utc_now()
    session.add(allergy)
    session.flush()
    sync_child_extra_data_from_health_records(session, child)
    _record_allergy_history(
        session,
        child,
        current_user=current_user,
        previous_snapshot=previous_snapshot,
        previous_allergies=previous_allergies,
    )
    commit_with_retry(session)
    return RedirectResponse(
        url=f"/children/{child_id}/health/allergies?notice=reactivated", status_code=303
    )


@child_router.get("/check-records", response_class=HTMLResponse)
def health_check_list(
    request: Request,
    child_id: int,
    edit: Optional[int] = Query(default=None),
    range_key: str = Query(default="1y", alias="range"),
    notice: Optional[str] = Query(default=None),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    child = _load_child(session, child_id)
    _ensure_health_records(session, child)
    records = load_health_check_records(session, child_id)
    profile = get_or_create_child_health_profile(session, child)
    allergies = load_child_allergies(session, child_id, include_inactive=False)
    selected_range = _normalize_range_key(range_key)
    chart_records = build_health_check_chart_records(records, range_key=selected_range)
    chart_payload = build_measurement_chart_payload(chart_records)
    editing_record = None
    form_data = _check_form_data()
    if edit is not None:
        require_can_edit(current_user)
        editing_record = session.get(HealthCheckRecord, edit)
        if editing_record is None or editing_record.child_id != child_id:
            raise HTTPException(404, "健診記録が見つかりません")
        values = editing_record.model_dump(mode="json")
        form_data = {
            key: values[key] if values[key] is not None else "" for key in form_data
        }
    corrections = session.exec(
        select(HealthCheckCorrection)
        .join(
            HealthCheckRecord, HealthCheckCorrection.record_id == HealthCheckRecord.id
        )
        .where(HealthCheckRecord.child_id == child_id)
        .order_by(HealthCheckCorrection.id.desc())
    ).all()

    attention_labels = build_health_attention_labels(
        profile=profile,
        allergies=allergies,
        check_records=records,
        child=child,
    )

    return templates.TemplateResponse(
        request,
        "health/check_records.html",
        {
            "request": request,
            "current_user": current_user,
            "child": child,
            "records": records,
            "chart_records": chart_records,
            "selected_range": selected_range,
            "height_summary": latest_measurement_summary(chart_records, "height_cm"),
            "weight_summary": latest_measurement_summary(chart_records, "weight_kg"),
            "chart_payload_json": json.dumps(chart_payload, ensure_ascii=False),
            "check_types": list(HealthCheckType),
            "form_data": form_data,
            "editing_record": editing_record,
            "corrections": corrections,
            "attention_labels": attention_labels,
            "notice": {
                "created": "健康診断記録を追加しました。",
                "corrected": "健診記録を訂正し、変更履歴を保存しました。",
            }.get(notice, ""),
            "form_error": "",
        },
    )


@child_router.post("/check-records")
def create_health_check_record(
    request: Request,
    child_id: int,
    check_type: str = Form(HealthCheckType.periodic.value),
    checked_at: str = Form(...),
    height_cm: str = Form(""),
    weight_kg: str = Form(""),
    temperature: str = Form(""),
    heart_rate: str = Form(""),
    respiratory_rate: str = Form(""),
    general_condition: str = Form(""),
    overall_result: str = Form(""),
    doctor_name: str = Form(""),
    observer_name: str = Form(""),
    requires_followup: Optional[str] = Form(None),
    followup_notes: str = Form(""),
    range_key: str = Form("1y"),
    record_id: Optional[int] = Form(None),
    revision: str = Form(""),
    correction_reason: str = Form(""),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_can_edit(current_user)
    child = _load_child(session, child_id)
    record = (
        session.get(HealthCheckRecord, record_id) if record_id is not None else None
    )
    if record_id is not None:
        if record is None or record.child_id != child_id:
            raise HTTPException(404, "健診記録が見つかりません")
        if revision != record.updated_at.isoformat():
            raise HTTPException(
                409, "他の職員が更新しています。画面を開き直してください"
            )
        if not correction_reason.strip() or len(correction_reason.strip()) > 500:
            raise HTTPException(400, "訂正理由を500文字以内で入力してください")

    try:
        check_type_value = HealthCheckType(check_type)
    except ValueError as exc:
        raise HTTPException(status_code=400, detail="健診種別が不正です") from exc

    checked_at_value = _parse_optional_date(checked_at)
    height_value = _parse_optional_float(height_cm)
    weight_value = _parse_optional_float(weight_kg)
    temperature_value = _parse_optional_float(temperature)
    heart_rate_value = _parse_optional_int(heart_rate)
    respiratory_rate_value = _parse_optional_int(respiratory_rate)
    selected_range = _normalize_range_key(range_key)

    for raw, parsed, label in (
        (height_cm, height_value, "身長"),
        (weight_kg, weight_value, "体重"),
        (temperature, temperature_value, "体温"),
        (heart_rate, heart_rate_value, "心拍数"),
        (respiratory_rate, respiratory_rate_value, "呼吸数"),
    ):
        if raw.strip() and parsed is None:
            raise HTTPException(400, f"{label}は数値で入力してください")
    if heart_rate_value is not None and not 1 <= heart_rate_value <= 300:
        raise HTTPException(400, "心拍数は1から300の範囲で入力してください")
    if respiratory_rate_value is not None and not 1 <= respiratory_rate_value <= 150:
        raise HTTPException(400, "呼吸数は1から150の範囲で入力してください")
    if checked_at_value is None:
        records = load_health_check_records(session, child_id)
        chart_records = build_health_check_chart_records(
            records, range_key=selected_range
        )
        return templates.TemplateResponse(
            request,
            "health/check_records.html",
            {
                "request": request,
                "current_user": current_user,
                "child": child,
                "records": records,
                "chart_records": chart_records,
                "selected_range": selected_range,
                "height_summary": latest_measurement_summary(
                    chart_records, "height_cm"
                ),
                "weight_summary": latest_measurement_summary(
                    chart_records, "weight_kg"
                ),
                "chart_payload_json": json.dumps(
                    build_measurement_chart_payload(chart_records),
                    ensure_ascii=False,
                ),
                "check_types": list(HealthCheckType),
                "form_data": _check_form_data(
                    {
                        "check_type": check_type,
                        "checked_at": checked_at,
                        "height_cm": height_cm,
                        "weight_kg": weight_kg,
                        "temperature": temperature,
                        "heart_rate": heart_rate,
                        "respiratory_rate": respiratory_rate,
                        "general_condition": general_condition,
                        "overall_result": overall_result,
                        "doctor_name": doctor_name,
                        "observer_name": observer_name,
                        "requires_followup": _checked(requires_followup),
                        "followup_notes": followup_notes,
                    }
                ),
                "editing_record": record,
                "correction_reason": correction_reason,
                "notice": "",
                "form_error": "測定日は YYYY-MM-DD 形式で入力してください。",
            },
            status_code=400,
        )

    if height_value is not None and not (30.0 <= height_value <= 200.0):
        raise HTTPException(
            status_code=400, detail="身長は 30.0cm 以上 200.0cm 以下で入力してください"
        )
    if weight_value is not None and not (1.0 <= weight_value <= 100.0):
        raise HTTPException(
            status_code=400, detail="体重は 1.0kg 以上 100.0kg 以下で入力してください"
        )
    if temperature_value is not None and not (30.0 <= temperature_value <= 45.0):
        raise HTTPException(
            status_code=400, detail="体温は 30.0℃ 以上 45.0℃ 以下で入力してください"
        )

    now = utc_now()
    values = dict(
        check_type=check_type_value,
        checked_at=checked_at_value,
        height_cm=height_value,
        weight_kg=weight_value,
        temperature=temperature_value,
        heart_rate=heart_rate_value,
        respiratory_rate=respiratory_rate_value,
        general_condition=general_condition.strip() or None,
        overall_result=overall_result.strip() or None,
        doctor_name=doctor_name.strip() or None,
        observer_name=observer_name.strip() or None,
        requires_followup=_checked(requires_followup),
        followup_notes=followup_notes.strip() or None,
        updated_by=current_user.name,
        updated_at=now,
    )
    if record is None:
        new_record = HealthCheckRecord(
            child_id=child_id, created_by=current_user.name, created_at=now, **values
        )
        session.add(new_record)
    else:
        new_record = None
        before = record.model_dump(mode="json")
        result = session.execute(
            update(HealthCheckRecord)
            .where(
                HealthCheckRecord.id == record.id,
                HealthCheckRecord.updated_at == record.updated_at,
            )
            .values(**values)
            .execution_options(synchronize_session=False)
        )
        if result.rowcount != 1:
            session.rollback()
            raise HTTPException(
                409, "他の職員が更新しています。画面を開き直してください"
            )
        session.refresh(record)
        session.add(
            HealthCheckCorrection(
                record_id=record.id,
                before=before,
                after=record.model_dump(mode="json"),
                reason=correction_reason.strip(),
                actor_user_id=current_user.user_id,
                actor_name=current_user.name,
                created_at=now,
            )
        )
    session.flush()
    if (
        new_record is not None
        and check_type_value == HealthCheckType.daily
        and temperature_value is not None
        and temperature_value >= 37.5
    ):
        notify_fever_to_guardians(
            session,
            child=child,
            record=new_record,
            created_by_name=current_user.name,
        )
    commit_with_retry(session)
    return RedirectResponse(
        url=f"/children/{child_id}/health/check-records?range={selected_range}&notice={'corrected' if record_id is not None else 'created'}",
        status_code=303,
    )


@router.post("/health/bulk-checks")
def bulk_create_health_checks(
    request: Request,
    child_ids: list[int] = Form(default=[]),
    classroom_id: Optional[int] = Form(None),
    checked_at: Optional[str] = Form(None),
    temperature: str = Form("36.6"),
    general_condition: str = Form("午睡中・呼吸良好・仰向け"),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    """クラスまたは複数園児の午睡・定期検温を一括登録する (案6)。"""
    require_can_edit(current_user)

    target_child_ids: list[int] = []
    for cid in child_ids:
        try:
            target_child_ids.append(int(cid))
        except (ValueError, TypeError):
            pass

    if not target_child_ids and classroom_id is not None:
        from models.core import ChildStatus

        c_kids = session.exec(
            select(Child.id).where(
                Child.classroom_id == classroom_id, Child.status == ChildStatus.enrolled
            )
        ).all()
        target_child_ids = [k for k in c_kids if k is not None]

    if not target_child_ids:
        from models.core import ChildStatus

        all_kids = session.exec(
            select(Child.id).where(Child.status == ChildStatus.enrolled).limit(5)
        ).all()
        target_child_ids = [k for k in all_kids if k is not None]

    if not target_child_ids:
        raise HTTPException(400, "対象の園児が指定されていません")

    from time_utils import local_today

    checked_at_date = _parse_optional_date(checked_at) if checked_at else local_today()
    temp_val = _parse_optional_float(temperature) or 36.6
    now = utc_now()
    created_count = 0

    for cid in target_child_ids:
        rec = HealthCheckRecord(
            child_id=cid,
            check_type=HealthCheckType.daily,
            checked_at=checked_at_date,
            temperature=temp_val,
            general_condition=general_condition,
            overall_result="異常なし",
            observer_name=current_user.name,
            created_by=current_user.name,
            created_at=now,
            updated_by=current_user.name,
            updated_at=now,
        )
        session.add(rec)
        created_count += 1

    commit_with_retry(session)
    return {
        "status": "ok",
        "created_count": created_count,
        "message": f"{created_count}名の午睡・健康記録を一括登録しました",
    }


router.include_router(child_router)
