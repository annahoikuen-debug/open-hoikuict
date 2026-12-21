from __future__ import annotations

from datetime import datetime
from typing import Annotated
from uuid import UUID

from fastapi import APIRouter, File, Form, HTTPException, Request, UploadFile
from fastapi.responses import HTMLResponse, RedirectResponse, Response
from pydantic import BaseModel
from sqlmodel import select

from child_records.access import can_create_progress_record, can_view_progress_records
from child_records.settings import effective_config
from database import commit_with_retry
from models import Child, User
from time_utils import (
    ensure_utc_from_local,
    local_naive_now,
    parse_local_datetime_input,
)

from ..auth_adapter import (
    CurrentUser,
    StaffUser,
    require_actor,
    require_admin,
    require_can_edit,
)
from ..contracts import DocumentStatus, DocumentType, normalize_status
from ..db_models import PlanDocumentAttachmentRow
from ..serializers import document_to_dict
from ..services import daily_plan_revisions, reflection_reviews
from ..services.daily_reflections import (
    reflection_for_document,
    reflection_state,
    reflection_state_label,
    reminder_time,
)
from ..services.monthly_access import EDIT_REASON, can_edit_monthly_document
from ..services.monthly_review import MonthlyReviewIncompleteError
from ..services.weekly_review import WeeklyReviewIncompleteError
from ..store import (
    ConcurrentUpdateError,
    DocumentRepositoryDep,
    ExecutionChangeError,
    InvalidScheduleEditError,
    InvalidStatusTransitionError,
    NoReviewRecipientsError,
    SqlModelDocumentRepository,
)
from ..templating import render_template
from .reflections import router as reflection_router

router = APIRouter(tags=["documents"])

REASON_LABELS = {
    "weather": "天候",
    "child_state": "子どもの様子",
    "safety": "安全",
    "staffing": "職員体制",
    "facility": "施設・設備",
    "other": "その他",
}

IMPACT_LABELS = {
    "minor": "軽微（記録のみ）",
    "significant": "重要（事後確認）",
    "critical": "重大（即時共有・事後確認）",
}


class ExecutionChangePayload(BaseModel):
    affected_block_key: str | None = None
    reason_code: str
    reason_note: str | None = None
    impact_level: str
    changed_at: datetime
    after_heading: str
    after_time_label: str = ""
    after_details: str


class ExecutionChangeConfirmationPayload(BaseModel):
    comment: str | None = None


class ExecutionChangeCorrectionPayload(BaseModel):
    changed_at: datetime
    correction_note: str
    after_heading: str
    after_time_label: str = ""
    after_details: str


def _progress_child(document, repository: SqlModelDocumentRepository) -> Child | None:
    if (
        document.document_type != DocumentType.CHILD_PROGRESS_RECORD
        or document.child_id is None
    ):
        return None
    return repository.session.get(Child, document.child_id)


def _can_view_document(
    document,
    user: StaffUser,
    repository: SqlModelDocumentRepository,
) -> bool:
    if (
        document.monthly_sheet is not None
        or document.annual_sheet is not None
        or document.weekly_sheet is not None
    ) and not user.actor_ref:
        return False
    if document.nursery_ref != user.nursery_ref:
        return False
    if document.annual_sheet:
        from models import Classroom

        classroom = repository.session.get(
            Classroom, document.annual_sheet["classroom_id"]
        )
        return user.can_access_classroom(
            classroom.name if classroom else document.classroom_ref
        )
    if document.document_type == DocumentType.CHILD_PROGRESS_RECORD:
        child = _progress_child(document, repository)
        if child is None:
            return False
        config, _ = effective_config(repository.session)
        return can_view_progress_records(repository.session, user, child, config)
    return user.can_access_classroom(document.classroom_ref)


def _can_edit_document(
    document,
    user: StaffUser,
    repository: SqlModelDocumentRepository,
) -> bool:
    if not user.can_edit:
        return False
    if document.document_type == DocumentType.MONTHLY_PLAN:
        return can_edit_monthly_document(repository.session, user, document)
    if document.document_type != DocumentType.CHILD_PROGRESS_RECORD:
        return True
    child = _progress_child(document, repository)
    return child is not None and can_create_progress_record(
        repository.session,
        user,
        child,
    )


def _require_document_edit_access(
    document,
    user: StaffUser,
    repository: SqlModelDocumentRepository,
    request: Request,
) -> None:
    require_can_edit(user, request)
    if not _can_edit_document(document, user, repository):
        raise HTTPException(
            status_code=403,
            detail=EDIT_REASON
            if document.document_type == DocumentType.MONTHLY_PLAN
            else "この園児の児童票を編集できません",
        )


def _can_write_daily_plan(document, user: StaffUser) -> bool:
    if (
        document.document_type == DocumentType.DAILY_PLAN
        and document.daily_revision_phase in {"editing", "pending"}
    ):
        return user.can_edit and user.actor_ref == document.actor_ref
    return user.can_edit


def _require_plan_write_access(document, user, repository, request) -> None:
    _require_document_edit_access(document, user, repository, request)
    if not _can_write_daily_plan(document, user):
        raise HTTPException(
            403,
            "修正に戻した日案の編集・再依頼・取り下げは、日案の作成者が行ってください",
        )


def _document_write_response(updated, request, repository):
    if updated is None:
        raise HTTPException(404, "文書が見つかりません")
    if (
        updated.document_type == DocumentType.DAILY_PLAN
        and "application/json" in request.headers.get("accept", "")
    ):
        return {
            "document_id": updated.id,
            "status": updated.status.value,
            "lock_version": repository.lock_version(updated.id),
        }
    return RedirectResponse(url=f"/plans/documents/{updated.id}", status_code=303)


def _visible_document(
    document_id: int,
    user: StaffUser,
    repository: SqlModelDocumentRepository,
):
    document = repository.get(document_id)
    if document is None:
        raise HTTPException(status_code=404, detail="文書が見つかりません")
    if not _can_view_document(document, user, repository):
        raise HTTPException(status_code=404, detail="文書が見つかりません")
    return document


def _visible_document_with_version(document_id, user, repository):
    # A decision must never use a newer lock token than the body the reviewer saw.
    head = repository.head(document_id)
    # Opening a legacy document initializes its head at version 1.
    version = head.lock_version if head else 1
    return _visible_document(document_id, user, repository), version


def _visible_document_reference(
    document_ref: str,
    user: StaffUser,
    repository: SqlModelDocumentRepository,
):
    document = (
        repository.get(int(document_ref))
        if document_ref.isdigit()
        else repository.get_by_public_id(document_ref)
    )
    if document is None:
        raise HTTPException(status_code=404, detail="文書が見つかりません")
    return _visible_document(document.id, user, repository)


def _lock_version(raw_value: str | int | None) -> int:
    try:
        value = int(raw_value or 0)
    except (TypeError, ValueError) as exc:
        raise HTTPException(
            status_code=409, detail="画面を再読み込みしてください"
        ) from exc
    if value < 1:
        raise HTTPException(status_code=409, detail="画面を再読み込みしてください")
    return value


def _raise_repository_error(exc: Exception) -> None:
    if isinstance(exc, ConcurrentUpdateError):
        raise HTTPException(status_code=409, detail=str(exc)) from exc
    if isinstance(exc, (InvalidStatusTransitionError, ExecutionChangeError)):
        raise HTTPException(status_code=409, detail=str(exc)) from exc
    raise exc


def _change_to_dict(change) -> dict[str, object]:
    return {
        "id": change.id,
        "document_id": change.document_id,
        "base_revision_id": change.base_revision_id,
        "approval_state_at_change": change.approval_state_at_change,
        "affected_block_key": change.affected_block_key,
        "reason_code": change.reason_code,
        "reason_label": REASON_LABELS.get(change.reason_code, change.reason_code),
        "reason_note": change.reason_note,
        "impact_level": change.impact_level,
        "impact_label": IMPACT_LABELS.get(change.impact_level, change.impact_level),
        "before_snapshot": change.before_snapshot,
        "after_snapshot": change.after_snapshot,
        "changed_at": change.changed_at.isoformat(),
        "recorded_by": change.recorded_by,
        "recorded_at": change.recorded_at.isoformat(),
        "confirmation_status": change.confirmation_status,
        "confirmed_by": change.confirmed_by,
        "confirmed_at": change.confirmed_at.isoformat()
        if change.confirmed_at
        else None,
        "confirmation_comment": change.confirmation_comment,
        "corrects_change_id": change.corrects_change_id,
    }


def _reflection_status_html(reflection) -> str:
    state = reflection_state(reflection)
    return (
        f'<span class="reflection-status reflection-status--{state}">'
        f"{reflection_state_label(reflection)}</span>"
    )


def _review_details(
    repository: DocumentRepositoryDep, document_id: int, status: DocumentStatus
) -> dict | None:
    action = repository.latest_action(document_id, status.value)
    if action is None:
        return None

    actor_name = (action.actor_name or "").strip()
    if not actor_name and action.actor_ref.startswith("staff:"):
        try:
            user_id = UUID(action.actor_ref.removeprefix("staff:"))
        except ValueError:
            user_id = None
        if user_id is not None:
            approving_user = repository.session.get(User, user_id)
            if approving_user is not None:
                actor_name = approving_user.display_name

    return {
        "actor_name": actor_name or "不明",
        "decided_at": action.created_at,
        "comment": action.comment,
    }


@router.get("/legacy/")
def legacy_plans(
    request: Request, user: CurrentUser, repository: DocumentRepositoryDep
):
    require_actor(user, request)
    classroom_refs = None if user.is_admin else user.classroom_refs
    documents = repository.list(
        nursery_ref=user.nursery_ref, classroom_refs=classroom_refs
    )
    legacy = [
        document
        for document in documents
        if document.plan_format_label == "旧式"
        and _can_view_document(document, user, repository)
    ]
    return render_template(request, "legacy.html", user=user, documents=legacy)


@router.get("/documents/")
def list_documents(
    request: Request, user: CurrentUser, repository: DocumentRepositoryDep
):
    classroom_refs = None if user.is_admin else user.classroom_refs
    documents = repository.list(
        nursery_ref=user.nursery_ref, classroom_refs=classroom_refs
    )
    documents = [
        document
        for document in documents
        if _can_view_document(document, user, repository)
    ]
    return render_template(
        request,
        "documents/list.html",
        user=user,
        documents=documents,
    )


@router.get("/documents/{document_id}")
def document_detail(
    document_id: int,
    request: Request,
    user: CurrentUser,
    repository: DocumentRepositoryDep,
):
    return _document_detail_response(document_id, request, user, repository)


def _document_detail_response(
    document_id,
    request,
    user,
    repository,
    *,
    review_missing=None,
    weekly_review_error=None,
):
    document, lock_version = _visible_document_with_version(
        document_id, user, repository
    )
    monthly_boot = None
    annual_boot = None
    if document.annual_sheet is not None:
        from .annual_library import _context as annual_context

        annual_boot = annual_context(
            user,
            repository,
            document.annual_sheet["classroom_id"],
            document.school_year,
            document.id,
        )
        annual_boot["editable"] = False
    if document.monthly_sheet is not None:
        from .monthly_library import _context

        monthly_boot = _context(
            user,
            repository,
            document.monthly_sheet["classroom_id"],
            document.target_month,
            document.monthly_sheet["age"],
            document.id,
        )
        monthly_boot["editable"] = False
        monthly_boot["edit_reason"] = "閲覧中です。修正は月案の編集画面から行います。"
        monthly_boot["base_token"] = None
    reflection = (
        reflection_for_document(repository.session, document_id)
        if document.document_type == DocumentType.DAILY_PLAN
        else None
    )
    attachments = repository.session.exec(
        select(PlanDocumentAttachmentRow)
        .where(PlanDocumentAttachmentRow.plan_document_id == document_id)
        .order_by(PlanDocumentAttachmentRow.created_at)
    ).all()
    return render_template(
        request,
        "documents/detail.html",
        user=user,
        document=document,
        attachments=attachments,
        monthly_boot=monthly_boot,
        monthly_review_missing=review_missing,
        weekly_review_error=weekly_review_error,
        annual_boot=annual_boot,
        status_options=list(DocumentStatus),
        lock_version=lock_version,
        revisions=repository.revisions(document_id)
        if document.document_type != DocumentType.DAILY_PLAN
        else [],
        execution_changes=repository.list_execution_changes(document_id),
        approval_details=_review_details(
            repository, document_id, DocumentStatus.APPROVED
        ),
        rejection_details=(
            _review_details(repository, document_id, DocumentStatus.REJECTED)
            if document.status == DocumentStatus.REJECTED
            else None
        ),
        reason_labels=REASON_LABELS,
        impact_labels=IMPACT_LABELS,
        changed_at_default=local_naive_now().strftime("%Y-%m-%dT%H:%M"),
        reflection=reflection,
        reflection_review=reflection_reviews.state(repository.session, document, -1)
        if document.document_type == DocumentType.DAILY_PLAN
        else None,
        reflection_state=reflection_state(reflection),
        reflection_state_label=reflection_state_label(reflection),
        reflection_reminder_time=reminder_time().strftime("%H:%M"),
        can_edit_document=_can_edit_document(document, user, repository),
        daily_plan_can_edit=_can_write_daily_plan(document, user),
        daily_revision=(
            daily_plan_revisions.review_context(repository.session, document)
            if document.document_type == DocumentType.DAILY_PLAN
            else None
        ),
    )


@router.post("/documents/{document_id}/reflection/draft", response_class=HTMLResponse)
def save_reflection_draft(
    document_id: int,
    request: Request,
    user: CurrentUser,
    repository: DocumentRepositoryDep,
    reflection_body: Annotated[str, Form()] = "",
    reflection_version: Annotated[int, Form(ge=0)] = 0,
):
    document = _visible_document(document_id, user, repository)
    _require_document_edit_access(document, user, repository, request)
    if document.document_type != DocumentType.DAILY_PLAN:
        raise HTTPException(status_code=404, detail="日案が見つかりません")
    reflection_reviews.begin(repository.session)
    reflection_reviews.save_draft(
        repository.session,
        document,
        -1,
        [reflection_body],
        reflection_version,
        user.actor_ref,
    )
    commit_with_retry(repository.session)
    reflection = reflection_for_document(repository.session, document_id)
    return HTMLResponse(_reflection_status_html(reflection))


@router.post("/documents/{document_id}/reflection")
def submit_daily_reflection(
    document_id: int,
    request: Request,
    user: CurrentUser,
    repository: DocumentRepositoryDep,
    reflection_body: Annotated[str, Form()] = "",
    action: Annotated[str, Form()] = "submit",
    reflection_version: Annotated[int, Form(ge=0)] = 0,
):
    document = _visible_document(document_id, user, repository)
    _require_document_edit_access(document, user, repository, request)
    if document.document_type != DocumentType.DAILY_PLAN:
        raise HTTPException(status_code=404, detail="日案が見つかりません")
    if action == "submit" and not reflection_body.strip():
        raise HTTPException(422, "振り返りを入力してください")
    reflection_reviews.begin(repository.session)
    reflection_reviews.save_draft(
        repository.session,
        document,
        -1,
        [reflection_body],
        reflection_version,
        user.actor_ref,
    )
    commit_with_retry(repository.session)
    target = (
        f"/plans/documents/{document_id}/reflections/-1/confirm"
        if action == "submit"
        else reflection_reviews.input_url(document_id, -1)
    )
    return RedirectResponse(url=target, status_code=303)


@router.get("/documents/{document_id}/edit")
def edit_document_form(
    document_id: int,
    request: Request,
    user: CurrentUser,
    repository: DocumentRepositoryDep,
):
    document, lock_version = _visible_document_with_version(
        document_id, user, repository
    )
    _require_plan_write_access(document, user, repository, request)
    if not document.can_edit_body:
        raise HTTPException(status_code=409, detail="この状態の文書は修正できません")
    if document.document_type == DocumentType.CHILD_PROGRESS_RECORD:
        return RedirectResponse(
            f"/children/{document.child_id}/progress-records/new?document_id={document.id}",
            status_code=303,
        )
    if document.monthly_sheet is not None:
        return RedirectResponse(
            f"/plans/monthly-library?document_id={document.id}", status_code=303
        )
    if document.weekly_sheet is not None:
        return RedirectResponse(
            f"/plans/weekly-library?document_id={document.id}", status_code=303
        )
    if document.annual_sheet is not None:
        return RedirectResponse(
            f"/plans/annual-library?document_id={document.id}", status_code=303
        )
    return render_template(
        request,
        "documents/edit.html",
        user=user,
        document=document,
        lock_version=lock_version,
        confirmation_items_text="\n".join(document.confirmation_items),
        daily_revision=(
            daily_plan_revisions.review_context(repository.session, document)
            if document.document_type == DocumentType.DAILY_PLAN
            else None
        ),
    )


@router.post("/documents/{document_id}")
async def update_document(
    document_id: int,
    request: Request,
    user: CurrentUser,
    repository: DocumentRepositoryDep,
):
    document = _visible_document(document_id, user, repository)
    if document.monthly_sheet is not None:
        raise HTTPException(
            status_code=409, detail="帳票の月案編集画面から保存してください"
        )
    if document.weekly_sheet is not None:
        raise HTTPException(
            status_code=409, detail="帳票の週案編集画面から保存してください"
        )
    if document.annual_sheet is not None:
        raise HTTPException(
            status_code=409, detail="帳票の年案編集画面から保存してください"
        )
    _require_plan_write_access(document, user, repository, request)
    if not document.can_edit_body:
        raise HTTPException(status_code=409, detail="この状態の文書は修正できません")

    form = await request.form()
    form_values = {str(key): str(value) for key, value in form.multi_items()}
    title = str(form.get("title") or document.title).strip() or document.title
    owner_name = (
        str(form.get("owner_name") or document.owner_name).strip()
        or document.owner_name
    )
    if "confirmation_items" in form:
        confirmation_items = [
            item.strip()
            for item in str(form.get("confirmation_items") or "").splitlines()
            if item.strip()
        ]
    else:
        confirmation_items = document.confirmation_items
    section_updates: dict[str, dict[str, object]] = {}
    for section in document.sections:
        body_field = f"body_{section.section_key}"
        editor_note_field = f"editor_note_{section.section_key}"
        confirmed = form.get(f"confirmed_{section.section_key}") == "yes"
        section_updates[section.section_key] = {
            "body": str(
                form.get(body_field) if body_field in form else section.body
            ).strip(),
            "editor_note": str(
                form.get(editor_note_field)
                if editor_note_field in form
                else section.editor_note or ""
            ).strip(),
            "needs_confirmation": section.needs_confirmation and not confirmed,
        }

    try:
        updated = repository.update_document(
            document.id,
            title=title,
            owner_name=owner_name,
            confirmation_items=confirmation_items,
            section_updates=section_updates,
            schedule_form=form_values,
            daily_row_keys=[str(key) for key in form.getlist("daily_row_key")]
            if "daily_row_key" in form
            else None,
            expected_lock_version=_lock_version(form.get("lock_version")),
            actor_ref=user.actor_ref or "unknown",
            actor_name=user.name,
        )
    except InvalidScheduleEditError as exc:
        raise HTTPException(status_code=422, detail=str(exc)) from exc
    except (ConcurrentUpdateError, InvalidStatusTransitionError) as exc:
        _raise_repository_error(exc)
    return _document_write_response(updated, request, repository)


@router.post("/documents/{document_id}/reopen")
def reopen_daily_plan(
    document_id: int,
    request: Request,
    user: CurrentUser,
    repository: DocumentRepositoryDep,
    reason: Annotated[str, Form()],
    lock_version: Annotated[str, Form()],
):
    document = _visible_document(document_id, user, repository)
    require_admin(user, request)
    if document.document_type != DocumentType.DAILY_PLAN:
        raise HTTPException(404, "日案が見つかりません")
    reason = reason.strip()
    if not reason or len(reason) > 500:
        raise HTTPException(422, "修正に戻す理由を1～500文字で入力してください")
    try:
        updated = repository.reopen_daily_plan(
            document_id,
            reason=reason,
            expected_lock_version=_lock_version(lock_version),
            actor_ref=user.actor_ref,
            actor_name=user.name,
        )
    except (ConcurrentUpdateError, InvalidStatusTransitionError) as exc:
        _raise_repository_error(exc)
    return _document_write_response(updated, request, repository)


@router.post("/documents/{document_id}/status")
def update_document_status(
    document_id: int,
    request: Request,
    user: CurrentUser,
    repository: DocumentRepositoryDep,
    status: Annotated[str, Form()],
    lock_version: Annotated[str, Form()],
    comment: Annotated[str, Form()] = "",
):
    document = _visible_document(document_id, user, repository)
    try:
        target_status = normalize_status(status)
    except ValueError as exc:
        raise HTTPException(422, "文書の状態が不正です") from exc
    if target_status in {
        DocumentStatus.APPROVED,
        DocumentStatus.REJECTED,
        DocumentStatus.ARCHIVED,
    }:
        require_admin(user, request)
    else:
        _require_plan_write_access(document, user, repository, request)
    try:
        updated = repository.update_status(
            document.id,
            target_status,
            expected_lock_version=_lock_version(lock_version),
            actor_ref=user.actor_ref or "unknown",
            actor_name=user.name,
            comment=comment,
        )
    except MonthlyReviewIncompleteError as exc:
        if "application/json" in request.headers.get("accept", ""):
            from .monthly_library import _context

            latest = _context(
                user,
                repository,
                document.monthly_sheet["classroom_id"],
                document.target_month,
                document.monthly_sheet["age"],
                document.id,
            )
            raise HTTPException(
                422,
                {
                    "kind": "monthly_review_incomplete",
                    "missing": exc.missing,
                    "latest": latest,
                },
            ) from exc
        response = _document_detail_response(
            document_id, request, user, repository, review_missing=exc.missing
        )
        response.status_code = 422
        return response
    except WeeklyReviewIncompleteError as exc:
        if "application/json" in request.headers.get("accept", ""):
            raise HTTPException(422, str(exc)) from exc
        response = _document_detail_response(
            document_id, request, user, repository, weekly_review_error=str(exc)
        )
        response.status_code = 422
        return response
    except NoReviewRecipientsError:
        if (
            document.document_type == DocumentType.DAILY_PLAN
            and "application/json" in request.headers.get("accept", "")
        ):
            raise HTTPException(409, "承認を依頼できる職員がいません")
        return RedirectResponse(
            f"/plans/documents/{document_id}?review_error=no_recipient#review-status",
            status_code=303,
        )
    except (ConcurrentUpdateError, InvalidStatusTransitionError) as exc:
        _raise_repository_error(exc)
    if updated is None:
        raise HTTPException(status_code=404, detail="文書が見つかりません")
    if document.monthly_sheet is not None and "application/json" in request.headers.get(
        "accept", ""
    ):
        return {"document_id": updated.id, "status": updated.status.value}
    if document.weekly_sheet is not None and "application/json" in request.headers.get(
        "accept", ""
    ):
        return {
            "document_id": updated.id,
            "status": updated.status.value,
            "lock_version": repository.lock_version(updated.id),
        }
    return _document_write_response(updated, request, repository)


@router.post("/documents/{document_id}/execution-changes")
def create_execution_change(
    document_id: int,
    request: Request,
    user: CurrentUser,
    repository: DocumentRepositoryDep,
    affected_block_key: Annotated[str, Form()] = "",
    reason_code: Annotated[str, Form()] = "weather",
    reason_note: Annotated[str, Form()] = "",
    impact_level: Annotated[str, Form()] = "minor",
    changed_at: Annotated[str, Form()] = "",
    after_heading: Annotated[str, Form()] = "",
    after_time_label: Annotated[str, Form()] = "",
    after_details: Annotated[str, Form()] = "",
):
    document = _visible_document(document_id, user, repository)
    _require_document_edit_access(document, user, repository, request)
    if document.document_type != DocumentType.DAILY_PLAN:
        raise HTTPException(status_code=409, detail="日案だけ実施変更を登録できます")
    parsed_changed_at = ensure_utc_from_local(
        parse_local_datetime_input(changed_at) or local_naive_now()
    )
    try:
        repository.create_execution_change(
            document_id,
            affected_block_key=affected_block_key.strip() or None,
            reason_code=reason_code,
            reason_note=reason_note,
            impact_level=impact_level,
            after_snapshot={
                "heading": after_heading.strip(),
                "time_label": after_time_label.strip(),
                "details": after_details.strip(),
            },
            changed_at=parsed_changed_at,
            actor_ref=user.actor_ref or "unknown",
        )
    except ExecutionChangeError as exc:
        _raise_repository_error(exc)
    return RedirectResponse(url=f"/plans/documents/{document_id}", status_code=303)


@router.post("/documents/{document_id}/execution-changes/{change_id}/confirm")
def confirm_execution_change(
    document_id: int,
    change_id: int,
    request: Request,
    user: CurrentUser,
    repository: DocumentRepositoryDep,
    confirmation_comment: Annotated[str, Form()] = "",
):
    _visible_document(document_id, user, repository)
    require_admin(user, request)
    try:
        repository.confirm_execution_change(
            document_id,
            change_id,
            actor_ref=user.actor_ref or "unknown",
            comment=confirmation_comment,
        )
    except ExecutionChangeError as exc:
        _raise_repository_error(exc)
    return RedirectResponse(url=f"/plans/documents/{document_id}", status_code=303)


@router.post("/documents/{document_id}/execution-changes/{change_id}/corrections")
def correct_execution_change(
    document_id: int,
    change_id: int,
    request: Request,
    user: CurrentUser,
    repository: DocumentRepositoryDep,
    changed_at: Annotated[str, Form()] = "",
    after_heading: Annotated[str, Form()] = "",
    after_time_label: Annotated[str, Form()] = "",
    after_details: Annotated[str, Form()] = "",
    correction_note: Annotated[str, Form()] = "",
):
    document = _visible_document(document_id, user, repository)
    _require_document_edit_access(document, user, repository, request)
    original = next(
        (
            item
            for item in repository.list_execution_changes(document_id)
            if item.id == change_id
        ),
        None,
    )
    if original is None:
        raise HTTPException(status_code=404, detail="実施変更が見つかりません")
    if not correction_note.strip():
        raise HTTPException(status_code=422, detail="訂正理由を入力してください")
    parsed_changed_at = ensure_utc_from_local(
        parse_local_datetime_input(changed_at) or local_naive_now()
    )
    try:
        repository.create_execution_change(
            document_id,
            affected_block_key=original.affected_block_key,
            reason_code=original.reason_code,
            reason_note=f"訂正: {correction_note.strip()}",
            impact_level=original.impact_level,
            after_snapshot={
                "heading": after_heading.strip(),
                "time_label": after_time_label.strip(),
                "details": after_details.strip(),
            },
            changed_at=parsed_changed_at,
            actor_ref=user.actor_ref or "unknown",
            corrects_change_id=change_id,
        )
    except ExecutionChangeError as exc:
        _raise_repository_error(exc)
    return RedirectResponse(url=f"/plans/documents/{document_id}", status_code=303)


@router.get("/api/documents/{document_id}")
def document_json(
    document_id: int,
    user: CurrentUser,
    repository: DocumentRepositoryDep,
):
    document = _visible_document(document_id, user, repository)
    payload = document_to_dict(document)
    head = repository.head(document_id)
    if head is not None:
        payload["public_id"] = head.public_id
        payload["lock_version"] = head.lock_version
        payload["current_revision_id"] = head.current_revision_id
        payload["review_revision_id"] = head.review_revision_id
        payload["approved_revision_id"] = head.approved_revision_id
    return payload


@router.get("/api/daily/{document_ref}/execution-changes")
def execution_changes_json(
    document_ref: str,
    user: CurrentUser,
    repository: DocumentRepositoryDep,
):
    document = _visible_document_reference(document_ref, user, repository)
    if document.document_type != DocumentType.DAILY_PLAN:
        raise HTTPException(status_code=404, detail="日案が見つかりません")
    return {
        "items": [
            _change_to_dict(item)
            for item in repository.list_execution_changes(document.id)
        ]
    }


@router.post("/api/daily/{document_ref}/execution-changes", status_code=201)
def create_execution_change_json(
    document_ref: str,
    payload: ExecutionChangePayload,
    request: Request,
    user: CurrentUser,
    repository: DocumentRepositoryDep,
):
    document = _visible_document_reference(document_ref, user, repository)
    _require_document_edit_access(document, user, repository, request)
    if document.document_type != DocumentType.DAILY_PLAN:
        raise HTTPException(status_code=404, detail="日案が見つかりません")
    try:
        change = repository.create_execution_change(
            document.id,
            affected_block_key=payload.affected_block_key,
            reason_code=payload.reason_code,
            reason_note=payload.reason_note,
            impact_level=payload.impact_level,
            after_snapshot={
                "heading": payload.after_heading.strip(),
                "time_label": payload.after_time_label.strip(),
                "details": payload.after_details.strip(),
            },
            changed_at=ensure_utc_from_local(payload.changed_at),
            actor_ref=user.actor_ref or "unknown",
        )
    except ExecutionChangeError as exc:
        _raise_repository_error(exc)
    return _change_to_dict(change)


@router.post("/api/daily/{document_ref}/execution-changes/{change_id}/confirm")
def confirm_execution_change_json(
    document_ref: str,
    change_id: int,
    payload: ExecutionChangeConfirmationPayload,
    request: Request,
    user: CurrentUser,
    repository: DocumentRepositoryDep,
):
    document = _visible_document_reference(document_ref, user, repository)
    require_admin(user, request)
    try:
        change = repository.confirm_execution_change(
            document.id,
            change_id,
            actor_ref=user.actor_ref or "unknown",
            comment=payload.comment,
        )
    except ExecutionChangeError as exc:
        _raise_repository_error(exc)
    return _change_to_dict(change)


@router.post(
    "/api/daily/{document_ref}/execution-changes/{change_id}/corrections",
    status_code=201,
)
def correct_execution_change_json(
    document_ref: str,
    change_id: int,
    payload: ExecutionChangeCorrectionPayload,
    request: Request,
    user: CurrentUser,
    repository: DocumentRepositoryDep,
):
    document = _visible_document_reference(document_ref, user, repository)
    _require_document_edit_access(document, user, repository, request)
    original = next(
        (
            item
            for item in repository.list_execution_changes(document.id)
            if item.id == change_id
        ),
        None,
    )
    if original is None:
        raise HTTPException(status_code=404, detail="実施変更が見つかりません")
    if not payload.correction_note.strip():
        raise HTTPException(status_code=422, detail="訂正理由を入力してください")
    try:
        change = repository.create_execution_change(
            document.id,
            affected_block_key=original.affected_block_key,
            reason_code=original.reason_code,
            reason_note=f"訂正: {payload.correction_note.strip()}",
            impact_level=original.impact_level,
            after_snapshot={
                "heading": payload.after_heading.strip(),
                "time_label": payload.after_time_label.strip(),
                "details": payload.after_details.strip(),
            },
            changed_at=ensure_utc_from_local(payload.changed_at),
            actor_ref=user.actor_ref or "unknown",
            corrects_change_id=change_id,
        )
    except ExecutionChangeError as exc:
        _raise_repository_error(exc)
    return _change_to_dict(change)


router.include_router(reflection_router)


# ==========================================
# P2-2: 指導案（日案・月案）図表・画像添付機能
# ==========================================


@router.get("/documents/{document_id}/attachments")
def list_document_attachments(
    document_id: int,
    user: CurrentUser,
    repository: DocumentRepositoryDep,
):
    """指導案の添付図表一覧を返す (P2-2)。"""
    _visible_document(document_id, user, repository)
    rows = repository.session.exec(
        select(PlanDocumentAttachmentRow)
        .where(PlanDocumentAttachmentRow.plan_document_id == document_id)
        .order_by(PlanDocumentAttachmentRow.created_at)
    ).all()
    return [
        {
            "id": r.id,
            "file_name": r.file_name,
            "content_type": r.content_type,
            "caption": r.caption or "",
            "layout_position": r.layout_position,
            "file_size": r.file_size,
            "created_at": r.created_at.isoformat(),
        }
        for r in rows
    ]


@router.post("/documents/{document_id}/attachments")
async def upload_document_attachment(
    document_id: int,
    request: Request,
    user: CurrentUser,
    repository: DocumentRepositoryDep,
    file: UploadFile = File(...),
    caption: str = Form(default=""),
    layout_position: str = Form(default="appendix"),
):
    """指導案に参考図表・環境構成画像を添付する (P2-2)。"""
    document = _visible_document(document_id, user, repository)
    if not _can_edit_document(document, user, repository):
        raise HTTPException(
            status_code=403, detail="この文書を編集する権限がありません"
        )

    content_type = file.content_type or "image/png"
    if content_type not in {"image/png", "image/jpeg", "image/webp", "image/gif"}:
        raise HTTPException(
            status_code=400, detail="JPEG, PNG, WebP 形式の画像を選択してください"
        )

    content = await file.read()
    if len(content) > 5 * 1024 * 1024:
        raise HTTPException(
            status_code=400, detail="ファイルサイズは 5MB 以内にしてください"
        )
    if len(content) == 0:
        raise HTTPException(
            status_code=400, detail="空のファイルはアップロードできません"
        )

    attachment = PlanDocumentAttachmentRow(
        plan_document_id=document_id,
        file_name=file.filename or "attachment.png",
        content_type=content_type,
        caption=caption.strip() if caption else None,
        layout_position=layout_position
        if layout_position in {"appendix", "inline"}
        else "appendix",
        file_size=len(content),
        content=content,
    )
    repository.session.add(attachment)
    commit_with_retry(repository.session)

    if "application/json" in request.headers.get("accept", ""):
        return {
            "status": "ok",
            "attachment_id": attachment.id,
            "file_name": attachment.file_name,
            "caption": attachment.caption or "",
        }
    return RedirectResponse(
        url=f"/plans/documents/{document_id}?message=図表画像を添付しました",
        status_code=303,
    )


@router.get("/documents/{document_id}/attachments/{attachment_id}")
def get_document_attachment_image(
    document_id: int,
    attachment_id: str,
    user: CurrentUser,
    repository: DocumentRepositoryDep,
):
    """指導案の添付画像バイナリを返す (P2-2)。"""
    _visible_document(document_id, user, repository)
    att = repository.session.get(PlanDocumentAttachmentRow, attachment_id)
    if not att or att.plan_document_id != document_id:
        raise HTTPException(status_code=404, detail="添付ファイルが見つかりません")
    return Response(
        content=att.content,
        media_type=att.content_type,
        headers={"Cache-Control": "private, max-age=86400"},
    )


@router.post("/documents/{document_id}/attachments/{attachment_id}/delete")
def delete_document_attachment(
    document_id: int,
    attachment_id: str,
    user: CurrentUser,
    repository: DocumentRepositoryDep,
):
    """指導案の添付画像を削除する (P2-2)。"""
    document = _visible_document(document_id, user, repository)
    if not _can_edit_document(document, user, repository):
        raise HTTPException(
            status_code=403, detail="この文書を編集する権限がありません"
        )

    att = repository.session.get(PlanDocumentAttachmentRow, attachment_id)
    if not att or att.plan_document_id != document_id:
        raise HTTPException(status_code=404, detail="添付ファイルが見つかりません")

    repository.session.delete(att)
    commit_with_retry(repository.session)
    return RedirectResponse(
        url=f"/plans/documents/{document_id}?message=添付画像を削除しました",
        status_code=303,
    )
