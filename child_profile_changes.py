from __future__ import annotations

from datetime import date, datetime
from typing import Any, Optional

from sqlmodel import Session

from family_support import (
    apply_family_shared_data,
    build_family_payload,
    create_family_for_child,
    family_form_data_from_child,
    normalize_family_payload,
    normalized_optional_text,
    normalized_text,
)
from models import Child, ChildSex, ChildStatus
from time_utils import utc_now

EMPTY_VALUE_LABEL = "未登録"
RELATIONSHIP_OPTIONS = ["母", "父", "祖母", "祖父", "その他"]

CHILD_PROFILE_FIELD_LABELS = {
    "last_name": "姓",
    "first_name": "名",
    "last_name_kana": "姓（カナ）",
    "first_name_kana": "名（カナ）",
    "birth_date": "生年月日",
    "sex": "性別（帳票用）",
    "photo_id": "園児の写真",
    "g1_photo_id": "保護者1 写真",
    "g2_photo_id": "保護者2 写真",
    "enrollment_date": "入園日",
    "withdrawal_date": "退園日",
    "status": "在籍状況",
    "home_address": "自宅住所",
    "home_phone": "自宅電話番号",
    "allergy": "アレルギー",
    "medical_notes": "医療メモ",
    "g1_last_name": "保護者1 姓",
    "g1_first_name": "保護者1 名",
    "g1_last_name_kana": "保護者1 姓（カナ）",
    "g1_first_name_kana": "保護者1 名（カナ）",
    "g1_relationship": "保護者1 続柄",
    "g1_parent_account_id": "保護者1 紐づくアカウントID",
    "g1_email": "保護者1 メールアドレス",
    "g1_phone": "保護者1 電話番号",
    "g1_workplace": "保護者1 勤務先",
    "g1_workplace_address": "保護者1 勤務先住所",
    "g1_workplace_phone": "保護者1 勤務先電話番号",
    "g2_last_name": "保護者2 姓",
    "g2_first_name": "保護者2 名",
    "g2_last_name_kana": "保護者2 姓（カナ）",
    "g2_first_name_kana": "保護者2 名（カナ）",
    "g2_relationship": "保護者2 続柄",
    "g2_parent_account_id": "保護者2 紐づくアカウントID",
    "g2_email": "保護者2 メールアドレス",
    "g2_phone": "保護者2 電話番号",
    "g2_workplace": "保護者2 勤務先",
    "g2_workplace_address": "保護者2 勤務先住所",
    "g2_workplace_phone": "保護者2 勤務先電話番号",
}

FIELD_ORDER = list(CHILD_PROFILE_FIELD_LABELS.keys())
CHILD_DATA_FIELD_NAMES = (
    "last_name",
    "first_name",
    "last_name_kana",
    "first_name_kana",
    "birth_date",
    "sex",
    "photo_id",
    "enrollment_date",
    "withdrawal_date",
    "status",
    "allergy",
    "medical_notes",
)


def _normalized_date_text(value: Optional[str]) -> str:
    cleaned = normalized_text(value)
    if not cleaned:
        return ""
    try:
        return date.fromisoformat(cleaned).isoformat()
    except ValueError:
        return cleaned


def _normalized_allergy_text(value: Optional[str]) -> str:
    items = [
        item.strip()
        for item in normalized_text(value).replace("、", ",").split(",")
        if item.strip()
    ]
    return ",".join(items)


def _normalized_status(value: Optional[str]) -> str:
    try:
        return ChildStatus(normalized_text(value) or ChildStatus.enrolled.value).value
    except ValueError:
        return ChildStatus.enrolled.value


def _status_label(value: Optional[str]) -> str:
    try:
        return ChildStatus(value or ChildStatus.enrolled.value).label
    except ValueError:
        return value or EMPTY_VALUE_LABEL


def _display_value(field_name: str, value: Optional[str]) -> str:
    normalized = normalized_text(value)
    if field_name == "status":
        return _status_label(normalized)
    if field_name == "sex":
        return ChildSex(normalized or "not_set").label
    if field_name.endswith("photo_id"):
        return "写真あり" if normalized else "未登録"
    return normalized or EMPTY_VALUE_LABEL


def child_data_from_child(child: Child) -> dict[str, str]:
    extra_data = child.extra_data or {}
    allergies = extra_data.get("allergy", []) if isinstance(extra_data, dict) else []
    medical_notes = (
        extra_data.get("medical_notes", "") if isinstance(extra_data, dict) else ""
    )

    return {
        "last_name": child.last_name,
        "first_name": child.first_name,
        "last_name_kana": child.last_name_kana,
        "first_name_kana": child.first_name_kana,
        "birth_date": child.birth_date.isoformat() if child.birth_date else "",
        "sex": child.sex.value,
        "photo_id": child.photo_id or "",
        "enrollment_date": child.enrollment_date.isoformat()
        if child.enrollment_date
        else "",
        "withdrawal_date": child.withdrawal_date.isoformat()
        if child.withdrawal_date
        else "",
        "status": child.status.value,
        "allergy": ",".join(allergies) if allergies else "",
        "medical_notes": str(medical_notes or ""),
    }


def child_profile_form_data_from_child(child: Child) -> dict[str, Any]:
    child_data = child_data_from_child(child)
    family_data = family_form_data_from_child(child)
    form_data: dict[str, Any] = {
        **child_data,
        "child_data": child_data,
        "home_address": family_data["home_address"],
        "home_phone": family_data["home_phone"],
        "guardians_data": family_data["guardians_data"],
    }
    form_data.update(
        {key: value for key, value in family_data.items() if key.startswith("g")}
    )
    return form_data


def normalize_child_profile_payload(payload: dict[str, Any]) -> dict[str, Any]:
    child_source = (
        payload.get("child_data")
        if isinstance(payload.get("child_data"), dict)
        else payload
    )
    child_data = {
        field_name: normalized_text(child_source.get(field_name))
        for field_name in CHILD_DATA_FIELD_NAMES
    }
    child_data["birth_date"] = _normalized_date_text(child_source.get("birth_date"))
    child_data["enrollment_date"] = _normalized_date_text(
        child_source.get("enrollment_date")
    )
    child_data["withdrawal_date"] = _normalized_date_text(
        child_source.get("withdrawal_date")
    )
    child_data["status"] = _normalized_status(child_source.get("status"))
    child_data["sex"] = child_data["sex"] or "not_set"
    child_data["allergy"] = _normalized_allergy_text(child_source.get("allergy"))
    family_data = normalize_family_payload(payload)

    normalized: dict[str, Any] = {
        **child_data,
        "child_data": child_data,
        "home_address": family_data["home_address"],
        "home_phone": family_data["home_phone"],
        "guardians_data": family_data["guardians_data"],
    }
    normalized.update(
        {key: value for key, value in family_data.items() if key.startswith("g")}
    )
    return normalized


def _structured_child_profile_payload(normalized: dict[str, Any]) -> dict[str, Any]:
    return {
        "child_data": normalized["child_data"],
        "home_address": normalized["home_address"],
        "home_phone": normalized["home_phone"],
        "guardians_data": normalized["guardians_data"],
    }


def build_child_profile_payload(
    *,
    last_name: str,
    first_name: str,
    last_name_kana: str,
    first_name_kana: str,
    birth_date: Optional[str],
    enrollment_date: Optional[str],
    withdrawal_date: Optional[str],
    status: str,
    home_address: Optional[str],
    home_phone: Optional[str],
    allergy: str,
    medical_notes: str,
    g1_last_name: str,
    g1_first_name: str,
    g1_last_name_kana: str,
    g1_first_name_kana: str,
    g1_relationship: str,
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
    g2_email: str,
    g2_phone: str,
    g2_workplace: str,
    g2_workplace_address: str,
    g2_workplace_phone: str,
    child_data: Optional[dict[str, Any]] = None,
    guardians_data: Any = None,
) -> dict[str, Any]:
    payload: dict[str, Any] = {
        "child_data": child_data
        or {
            "last_name": last_name,
            "first_name": first_name,
            "last_name_kana": last_name_kana,
            "first_name_kana": first_name_kana,
            "birth_date": birth_date,
            "enrollment_date": enrollment_date,
            "withdrawal_date": withdrawal_date,
            "status": status,
            "allergy": allergy,
            "medical_notes": medical_notes,
        },
        "home_address": home_address,
        "home_phone": home_phone,
    }

    if guardians_data is not None:
        payload["guardians_data"] = guardians_data
    else:
        payload.update(
            {
                "g1_last_name": g1_last_name,
                "g1_first_name": g1_first_name,
                "g1_last_name_kana": g1_last_name_kana,
                "g1_first_name_kana": g1_first_name_kana,
                "g1_relationship": g1_relationship,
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
                "g2_email": g2_email,
                "g2_phone": g2_phone,
                "g2_workplace": g2_workplace,
                "g2_workplace_address": g2_workplace_address,
                "g2_workplace_phone": g2_workplace_phone,
            }
        )

    normalized = normalize_child_profile_payload(payload)
    return _structured_child_profile_payload(normalized)


def merge_child_profile_form_data(
    child: Child, request_data: Optional[dict[str, Any]] = None
) -> dict[str, Any]:
    form_data = child_profile_form_data_from_child(child)
    if request_data:
        form_data.update(
            normalize_child_profile_payload(
                with_current_photo_fields(child, request_data)
            )
        )
    return form_data


def with_current_photo_fields(child: Child, payload: dict[str, Any]) -> dict[str, Any]:
    """Older clients and pending requests must not clear newly added fields."""
    from copy import deepcopy

    result = deepcopy(payload)
    source = (
        result.get("child_data")
        if isinstance(result.get("child_data"), dict)
        else result
    )
    source.setdefault("sex", child.sex.value)
    source.setdefault("photo_id", child.photo_id or "")
    existing = child.family.guardian_profiles() if child.family else []
    by_order = {p["order"]: p.get("photo_id") for p in existing}
    for profile in result.get("guardians_data", []):
        if profile["order"] in by_order:
            profile.setdefault("photo_id", by_order[profile["order"]])
    return result


def resolve_child_profile_change_payload(
    child: Child,
    payload: Optional[dict[str, Any]],
) -> Optional[dict[str, Any]]:
    """Return a complete current-format payload, including legacy demo requests."""
    if not isinstance(payload, dict) or not payload:
        return None

    current_keys = {
        *CHILD_DATA_FIELD_NAMES,
        "child_data",
        "home_address",
        "home_phone",
        "guardians_data",
        *[key for key in FIELD_ORDER if key.startswith("g")],
    }
    if current_keys.intersection(payload):
        return _structured_child_profile_payload(
            normalize_child_profile_payload(with_current_photo_fields(child, payload))
        )

    # Early demo data stored an emergency contact update as {"phone": "..."}.
    # Rebuild the full payload from the current profile so approval only changes
    # the intended phone number instead of blanking required child fields.
    legacy_phone = normalized_text(payload.get("phone"))
    if not legacy_phone:
        return None

    form_data = child_profile_form_data_from_child(child)
    guardians_data = [dict(item) for item in form_data.get("guardians_data", [])]
    if guardians_data:
        guardians_data[0]["phone"] = legacy_phone
        form_data["guardians_data"] = guardians_data
    else:
        form_data["home_phone"] = legacy_phone

    return _structured_child_profile_payload(normalize_child_profile_payload(form_data))


def validate_child_profile_payload(payload: dict[str, Any]) -> Optional[str]:
    normalized = normalize_child_profile_payload(payload)
    if normalized["sex"] not in {sex.value for sex in ChildSex}:
        return "性別は未設定・男・女から選択してください。"
    if not normalized["birth_date"] or not normalized["enrollment_date"]:
        return "生年月日と入園日は必須です。"
    try:
        date.fromisoformat(normalized["birth_date"])
        date.fromisoformat(normalized["enrollment_date"])
    except ValueError:
        return "生年月日と入園日は YYYY-MM-DD 形式で入力してください。"
    if normalized["withdrawal_date"]:
        try:
            date.fromisoformat(normalized["withdrawal_date"])
        except ValueError:
            return "退園日は YYYY-MM-DD 形式で入力してください。"
    return None


def build_child_profile_change_details(
    child: Child, payload: dict[str, Any]
) -> dict[str, dict[str, str]]:
    current = child_profile_form_data_from_child(child)
    updated = normalize_child_profile_payload(with_current_photo_fields(child, payload))
    details: dict[str, dict[str, str]] = {}
    for field_name in FIELD_ORDER:
        old_value = current.get(field_name, "")
        new_value = updated.get(field_name, "")
        if old_value != new_value:
            details[field_name] = {
                "label": CHILD_PROFILE_FIELD_LABELS[field_name],
                "old": _display_value(field_name, old_value),
                "new": _display_value(field_name, new_value),
            }
            if field_name.endswith("photo_id"):
                details[field_name].update(
                    old_photo_id=old_value or "", new_photo_id=new_value or ""
                )
    return details


def build_child_profile_change_summary(
    parent_name: str, child_name: str, change_details: dict[str, dict[str, str]]
) -> str:
    changed_labels = [detail["label"] for detail in change_details.values()]
    return (
        f"{parent_name} が {child_name} の情報変更を申請: {', '.join(changed_labels)}"
    )


def apply_child_profile_payload(
    session: Session,
    child: Child,
    payload: dict[str, Any],
    *,
    applied_at: Optional[datetime] = None,
) -> dict[str, Any]:
    normalized = normalize_child_profile_payload(
        with_current_photo_fields(child, payload)
    )
    validation_error = validate_child_profile_payload(normalized)
    if validation_error:
        raise ValueError(validation_error)

    now = applied_at or utc_now()
    child.birth_date = date.fromisoformat(normalized["birth_date"])
    child.sex = ChildSex(normalized["sex"])
    child.photo_id = normalized["photo_id"] or None
    child.enrollment_date = date.fromisoformat(normalized["enrollment_date"])
    child.withdrawal_date = (
        date.fromisoformat(normalized["withdrawal_date"])
        if normalized["withdrawal_date"]
        else None
    )
    child.status = ChildStatus(normalized["status"])
    child.last_name = normalized["last_name"]
    child.first_name = normalized["first_name"]
    child.last_name_kana = normalized["last_name_kana"]
    child.first_name_kana = normalized["first_name_kana"]
    child.extra_data = {
        "allergy": [item for item in normalized["allergy"].split(",") if item],
        "medical_notes": normalized["medical_notes"],
    }
    child.updated_at = now
    session.add(child)
    session.flush()

    from child_health_service import sync_health_records_from_legacy_extra_data

    sync_health_records_from_legacy_extra_data(session, child)

    family = create_family_for_child(session, child, family_name=f"{child.last_name}家")
    # Account bindings belong to the staff-managed ledger, not a parent draft.
    current_links = {
        item["order"]: item.get("parent_account_id")
        for item in family.guardian_profiles()
    }
    for profile in normalized["guardians_data"]:
        profile["parent_account_id"] = current_links.get(profile["order"])
    apply_family_shared_data(
        session,
        family,
        build_family_payload(
            family_name=family.family_name,
            home_address=normalized["home_address"],
            home_phone=normalized["home_phone"],
            guardians_data=normalized["guardians_data"],
        ),
        updated_at=now,
    )

    child.home_address = normalized_optional_text(normalized["home_address"])
    child.home_phone = normalized_optional_text(normalized["home_phone"])
    return normalized
