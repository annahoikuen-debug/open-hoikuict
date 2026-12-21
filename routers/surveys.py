from __future__ import annotations

import csv
import io
from datetime import datetime
from typing import Optional
from uuid import UUID

from fastapi import APIRouter, Depends, Form, HTTPException, Query, Request
from fastapi.responses import HTMLResponse, RedirectResponse, StreamingResponse
from sqlalchemy.orm import selectinload
from sqlmodel import Session, select

from auth import get_current_staff_user, require_can_edit
from common.csv_utils import sanitize_csv_cell
from database import commit_with_retry, get_session
from models import (
    Child,
    Classroom,
    Family,
    QuestionType,
    Survey,
    SurveyAnswer,
    SurveyAnswerUnit,
    SurveyAudienceType,
    SurveyQuestion,
    SurveyResultViewer,
    SurveyStatus,
    SurveyTargetType,
    User,
)
from staff_user_service import list_active_staff_users
from survey_result_access import (
    can_view_survey_results,
    require_survey_results,
    viewer_ids,
)
from survey_service import (
    answer_value_for_display,
    eligible_staff_users_for_survey,
    load_existing_survey_answer,
    replace_survey_questions,
    replace_survey_target,
    resolve_staff_answer_scope,
    response_by_question,
    sanitize_csv_header_label,
    survey_effective_status_key,
    survey_effective_status_label,
    target_label,
    unanswered_parent_survey_count,
    validate_survey_definition,
)
from template_utils import create_templates
from time_utils import parse_local_datetime_input, utc_now

router = APIRouter(prefix="/surveys", tags=["surveys"])
templates = create_templates()

QUESTION_ROW_COUNT = 6


@router.get("", include_in_schema=False)
def survey_list_without_trailing_slash():
    return RedirectResponse(url="/surveys/", status_code=307)


def _parse_optional_datetime(raw: str) -> Optional[datetime]:
    try:
        return parse_local_datetime_input(raw)
    except ValueError:
        return None


def _load_survey(session: Session, survey_id: int) -> Survey:
    survey = session.exec(
        select(Survey)
        .options(
            selectinload(Survey.targets),
            selectinload(Survey.questions).selectinload(SurveyQuestion.options),
            selectinload(Survey.answers).selectinload(SurveyAnswer.responses),
        )
        .where(Survey.id == survey_id)
    ).first()
    if survey is None:
        raise HTTPException(status_code=404, detail="アンケートが見つかりません")
    return survey


def _load_reference_data(
    session: Session,
) -> tuple[list[Classroom], list[Child], list[User]]:
    classrooms = session.exec(
        select(Classroom).order_by(Classroom.display_order, Classroom.id)
    ).all()
    children = session.exec(
        select(Child).order_by(Child.last_name_kana, Child.first_name_kana)
    ).all()
    users = list_active_staff_users(session)
    return classrooms, children, users


def _normalize_target_type_for_audience(
    audience_type: SurveyAudienceType,
    target_type: SurveyTargetType,
) -> SurveyTargetType:
    if (
        audience_type == SurveyAudienceType.staff
        and target_type == SurveyTargetType.all
    ):
        return SurveyTargetType.all_staff
    if (
        audience_type == SurveyAudienceType.parent
        and target_type == SurveyTargetType.all_staff
    ):
        return SurveyTargetType.all
    return target_type


def _target_labels(session: Session, surveys: list[Survey]) -> dict[int, str]:
    classrooms, children, users = _load_reference_data(session)
    classrooms_by_id = {item.id: item for item in classrooms if item.id is not None}
    children_by_id = {item.id: item for item in children if item.id is not None}
    users_by_id = {str(item.id): item for item in users}
    return {
        survey.id: target_label(
            survey,
            classrooms_by_id=classrooms_by_id,
            children_by_id=children_by_id,
            users_by_id=users_by_id,
        )
        for survey in surveys
        if survey.id is not None
    }


def _answer_scope_labels(
    session: Session, answers: list[SurveyAnswer]
) -> dict[int, str]:
    families = {item.id: item for item in session.exec(select(Family)).all()}
    children = {item.id: item for item in session.exec(select(Child)).all()}
    users = {item.id: item for item in session.exec(select(User)).all()}
    labels: dict[int, str] = {}
    for answer in answers:
        if answer.id is None:
            continue
        if answer.family_id is not None:
            family = families.get(answer.family_id)
            labels[answer.id] = f"世帯: {family.family_name}" if family else "世帯"
        elif answer.child_id is not None:
            child = children.get(answer.child_id)
            labels[answer.id] = f"園児: {child.full_name}" if child else "園児"
        elif answer.staff_user_id is not None:
            staff_user = users.get(answer.staff_user_id)
            labels[answer.id] = (
                f"職員: {staff_user.display_name}" if staff_user else "職員"
            )
    return labels


def _question_specs_from_form(
    *,
    q1_label: str,
    q1_type: str,
    q1_required: str,
    q1_options: str,
    q2_label: str,
    q2_type: str,
    q2_required: str,
    q2_options: str,
    q3_label: str,
    q3_type: str,
    q3_required: str,
    q3_options: str,
    q4_label: str,
    q4_type: str,
    q4_required: str,
    q4_options: str,
    q5_label: str,
    q5_type: str,
    q5_required: str,
    q5_options: str,
    q6_label: str,
    q6_type: str,
    q6_required: str,
    q6_options: str,
) -> list[dict]:
    raw_rows = [
        (q1_label, q1_type, q1_required, q1_options),
        (q2_label, q2_type, q2_required, q2_options),
        (q3_label, q3_type, q3_required, q3_options),
        (q4_label, q4_type, q4_required, q4_options),
        (q5_label, q5_type, q5_required, q5_options),
        (q6_label, q6_type, q6_required, q6_options),
    ]
    specs: list[dict] = []
    for label, question_type, required, options in raw_rows:
        specs.append(
            {
                "label": label,
                "question_type": question_type,
                "is_required": required == "on",
                "options": [item.strip() for item in (options or "").splitlines()],
            }
        )
    return specs


def _form_context(
    request: Request,
    session: Session,
    *,
    survey: Survey | None,
    action_url: str,
    submit_label: str,
    errors: list[str] | None = None,
    form_data: dict | None = None,
    current_user=None,
):
    classrooms, children, users = _load_reference_data(session)
    question_rows = []
    if survey and survey.questions:
        for question in sorted(
            survey.questions, key=lambda item: (item.order, item.id or 0)
        ):
            question_rows.append(
                {
                    "label": question.label,
                    "question_type": question.question_type.value,
                    "is_required": question.is_required,
                    "options": "\n".join(
                        option.label
                        for option in sorted(
                            question.options, key=lambda item: item.order
                        )
                    ),
                }
            )
    while len(question_rows) < QUESTION_ROW_COUNT:
        question_rows.append(
            {
                "label": "",
                "question_type": QuestionType.text_short.value,
                "is_required": False,
                "options": "",
            }
        )

    selected_target_type = SurveyTargetType.all.value
    selected_target_value = ""
    if survey and survey.targets:
        selected_target_type = survey.targets[0].target_type.value
        selected_target_value = survey.targets[0].target_value or ""

    effective_status_value = survey.status.value if survey else SurveyStatus.draft.value
    if survey and survey_effective_status_key(survey) == SurveyStatus.closed.value:
        effective_status_value = SurveyStatus.closed.value

    if form_data:
        question_rows = form_data.get("question_rows", question_rows)
        selected_target_type = form_data.get("target_type", selected_target_type)
        selected_target_value = form_data.get("target_value", selected_target_value)

    return templates.TemplateResponse(
        request,
        "surveys/form.html",
        {
            "request": request,
            "survey": survey,
            "action_url": action_url,
            "submit_label": submit_label,
            "errors": errors or [],
            "current_user": current_user,
            "status_options": list(SurveyStatus),
            "effective_status_value": effective_status_value,
            "audience_options": list(SurveyAudienceType),
            "answer_unit_options": list(SurveyAnswerUnit),
            "question_type_options": list(QuestionType),
            "classrooms": classrooms,
            "children": children,
            "staff_users": users,
            "result_viewer_ids": viewer_ids(session, survey.id) if survey else set(),
            "question_rows": question_rows[:QUESTION_ROW_COUNT],
            "selected_target_type": selected_target_type,
            "selected_target_value": selected_target_value,
            "form_data": form_data or {},
        },
    )


@router.get("/", response_class=HTMLResponse)
def survey_list(
    request: Request,
    status: str = "",
    audience_type: str = "",
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    statement = (
        select(Survey)
        .options(selectinload(Survey.targets), selectinload(Survey.answers))
        .order_by(Survey.updated_at.desc(), Survey.created_at.desc())
    )
    if audience_type:
        try:
            statement = statement.where(
                Survey.audience_type == SurveyAudienceType(audience_type)
            )
        except ValueError:
            pass
    surveys = session.exec(statement).all()
    valid_status_filters = {
        SurveyStatus.draft.value,
        "scheduled",
        SurveyStatus.published.value,
        SurveyStatus.closed.value,
    }
    if status in valid_status_filters:
        surveys = [
            survey
            for survey in surveys
            if survey_effective_status_key(survey) == status
        ]
    labels = _target_labels(session, surveys)
    status_labels = {
        survey.id: survey_effective_status_label(survey)
        for survey in surveys
        if survey.id is not None
    }
    unanswered_counts: dict[int, int] = {}
    for survey in surveys:
        if survey.audience_type == SurveyAudienceType.staff:
            eligible_users = eligible_staff_users_for_survey(session, survey)
            unanswered_count = 0
            for user in eligible_users:
                scope = resolve_staff_answer_scope(survey, user)
                if (
                    scope is None
                    or load_existing_survey_answer(session, survey, scope) is None
                ):
                    unanswered_count += 1
            unanswered_counts[survey.id] = unanswered_count
        else:
            unanswered_counts[survey.id] = unanswered_parent_survey_count(
                session, survey
            )

    return templates.TemplateResponse(
        request,
        "surveys/list.html",
        {
            "request": request,
            "surveys": surveys,
            "result_access": {
                survey.id: can_view_survey_results(session, survey.id, current_user)
                for survey in surveys
            },
            "target_labels": labels,
            "status_labels": status_labels,
            "unanswered_counts": unanswered_counts,
            "current_user": current_user,
            "selected_status": status,
            "selected_audience_type": audience_type,
            "status_filter_options": [
                {"value": SurveyStatus.draft.value, "label": "下書き"},
                {"value": "scheduled", "label": "公開前"},
                {"value": SurveyStatus.published.value, "label": "公開中"},
                {"value": SurveyStatus.closed.value, "label": "公開終了"},
            ],
            "audience_options": list(SurveyAudienceType),
        },
    )


@router.get("/new", response_class=HTMLResponse)
def new_survey_form(
    request: Request,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_can_edit(current_user)
    return _form_context(
        request,
        session,
        survey=None,
        action_url="/surveys/",
        submit_label="作成する",
        current_user=current_user,
    )


@router.post("/")
def create_survey(
    request: Request,
    title: str = Form(...),
    description: str = Form(""),
    status: str = Form("draft"),
    audience_type: str = Form("parent"),
    answer_unit: str = Form("family"),
    opens_at: str = Form(""),
    closes_at: str = Form(""),
    target_type: str = Form("all"),
    target_classroom_id: str = Form(""),
    target_child_id: str = Form(""),
    target_staff_role: str = Form(""),
    target_staff_user_id: str = Form(""),
    q1_label: str = Form(""),
    q1_type: str = Form("text_short"),
    q1_required: str = Form(""),
    q1_options: str = Form(""),
    q2_label: str = Form(""),
    q2_type: str = Form("text_short"),
    q2_required: str = Form(""),
    q2_options: str = Form(""),
    q3_label: str = Form(""),
    q3_type: str = Form("text_short"),
    q3_required: str = Form(""),
    q3_options: str = Form(""),
    q4_label: str = Form(""),
    q4_type: str = Form("text_short"),
    q4_required: str = Form(""),
    q4_options: str = Form(""),
    q5_label: str = Form(""),
    q5_type: str = Form("text_short"),
    q5_required: str = Form(""),
    q5_options: str = Form(""),
    q6_label: str = Form(""),
    q6_type: str = Form("text_short"),
    q6_required: str = Form(""),
    q6_options: str = Form(""),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_can_edit(current_user)
    try:
        normalized_audience = SurveyAudienceType(audience_type)
    except ValueError:
        normalized_audience = SurveyAudienceType.parent
    try:
        normalized_answer_unit = SurveyAnswerUnit(answer_unit)
    except ValueError:
        normalized_answer_unit = SurveyAnswerUnit.family
    if normalized_audience == SurveyAudienceType.staff:
        normalized_answer_unit = SurveyAnswerUnit.staff_user
    try:
        normalized_status = SurveyStatus(status)
    except ValueError:
        normalized_status = SurveyStatus.draft
    try:
        normalized_target_type = SurveyTargetType(target_type)
    except ValueError:
        normalized_target_type = (
            SurveyTargetType.all
            if normalized_audience == SurveyAudienceType.parent
            else SurveyTargetType.all_staff
        )
    normalized_target_type = _normalize_target_type_for_audience(
        normalized_audience, normalized_target_type
    )

    target_value = {
        SurveyTargetType.classroom: target_classroom_id,
        SurveyTargetType.child: target_child_id,
        SurveyTargetType.staff_role: target_staff_role,
        SurveyTargetType.staff_user: target_staff_user_id,
    }.get(normalized_target_type, "")
    question_specs = _question_specs_from_form(
        q1_label=q1_label,
        q1_type=q1_type,
        q1_required=q1_required,
        q1_options=q1_options,
        q2_label=q2_label,
        q2_type=q2_type,
        q2_required=q2_required,
        q2_options=q2_options,
        q3_label=q3_label,
        q3_type=q3_type,
        q3_required=q3_required,
        q3_options=q3_options,
        q4_label=q4_label,
        q4_type=q4_type,
        q4_required=q4_required,
        q4_options=q4_options,
        q5_label=q5_label,
        q5_type=q5_type,
        q5_required=q5_required,
        q5_options=q5_options,
        q6_label=q6_label,
        q6_type=q6_type,
        q6_required=q6_required,
        q6_options=q6_options,
    )
    parsed_opens_at = _parse_optional_datetime(opens_at)
    parsed_closes_at = _parse_optional_datetime(closes_at)
    errors = validate_survey_definition(
        title=title,
        audience_type=normalized_audience,
        answer_unit=normalized_answer_unit,
        target_type=normalized_target_type,
        target_value=target_value,
        questions=question_specs,
        opens_at=parsed_opens_at,
        closes_at=parsed_closes_at,
    )
    if errors:
        return _form_context(
            request,
            session,
            survey=None,
            action_url="/surveys/",
            submit_label="作成する",
            errors=errors,
            current_user=current_user,
            form_data={
                "title": title,
                "description": description,
                "status": normalized_status.value,
                "audience_type": normalized_audience.value,
                "answer_unit": normalized_answer_unit.value,
                "opens_at": opens_at,
                "closes_at": closes_at,
                "target_type": normalized_target_type.value,
                "target_value": target_value,
                "question_rows": [
                    {
                        "label": spec.get("label", ""),
                        "question_type": spec.get(
                            "question_type", QuestionType.text_short.value
                        ),
                        "is_required": spec.get("is_required", False),
                        "options": "\n".join(spec.get("options", [])),
                    }
                    for spec in question_specs
                ],
            },
        )

    survey = Survey(
        title=title.strip(),
        description=description.strip() or None,
        status=normalized_status,
        audience_type=normalized_audience,
        answer_unit=normalized_answer_unit,
        opens_at=parsed_opens_at,
        closes_at=parsed_closes_at,
        created_by=current_user.name,
        updated_by=current_user.name,
    )
    session.add(survey)
    session.flush()
    replace_survey_target(session, survey, normalized_target_type, target_value)
    replace_survey_questions(session, survey, question_specs)
    _maybe_notify_survey_published(
        session,
        survey,
        normalized_audience,
        normalized_status,
        actor_name=current_user.name,
    )
    commit_with_retry(session)
    return RedirectResponse(url="/surveys/", status_code=303)


@router.get("/{survey_id}", response_class=HTMLResponse)
def survey_detail(
    request: Request,
    survey_id: int,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    survey = _load_survey(session, survey_id)
    require_survey_results(session, survey_id, current_user)
    labels = _target_labels(session, [survey])
    questions = sorted(survey.questions, key=lambda item: (item.order, item.id or 0))
    answers = sorted(survey.answers, key=lambda item: item.submitted_at, reverse=True)
    status_label = survey_effective_status_label(survey)
    return templates.TemplateResponse(
        request,
        "surveys/detail.html",
        {
            "request": request,
            "survey": survey,
            "target_label": labels.get(survey.id, "-"),
            "status_label": status_label,
            "questions": questions,
            "answers": answers,
            "answer_scope_labels": _answer_scope_labels(session, answers),
            "response_by_question": response_by_question,
            "answer_value_for_display": answer_value_for_display,
            "current_user": current_user,
        },
    )


@router.get("/{survey_id}/edit", response_class=HTMLResponse)
def edit_survey_form(
    request: Request,
    survey_id: int,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_can_edit(current_user)
    survey = _load_survey(session, survey_id)
    return _form_context(
        request,
        session,
        survey=survey,
        action_url=f"/surveys/{survey_id}/edit",
        submit_label="更新する",
        current_user=current_user,
    )


@router.post("/{survey_id}/edit")
def update_survey(
    survey_id: int,
    title: str = Form(...),
    description: str = Form(""),
    status: str = Form("draft"),
    opens_at: str = Form(""),
    closes_at: str = Form(""),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_can_edit(current_user)
    survey = _load_survey(session, survey_id)
    try:
        normalized_status = SurveyStatus(status)
    except ValueError:
        normalized_status = survey.status
    survey.title = title.strip()
    survey.description = description.strip() or None
    survey.status = normalized_status
    if not survey.answers:
        survey.opens_at = _parse_optional_datetime(opens_at)
    survey.closes_at = _parse_optional_datetime(closes_at)
    survey.updated_by = current_user.name
    survey.updated_at = utc_now()
    session.add(survey)
    _maybe_notify_survey_published(
        session,
        survey,
        survey.audience_type,
        normalized_status,
        actor_name=current_user.name,
    )
    commit_with_retry(session)
    return RedirectResponse(url="/surveys/", status_code=303)


def _maybe_notify_survey_published(
    session, survey, audience_type, new_status, *, actor_name
):
    """保護者向けアンケートが新たに公開されたときだけ通知する（改善案6）。"""
    from models import SurveyAudienceType, SurveyStatus, SurveyTarget, SurveyTargetType
    from notification_hub import notify_survey_published

    if (
        audience_type != SurveyAudienceType.parent
        or new_status != SurveyStatus.published
    ):
        return
    child_ids: list[int] = []
    classroom_ids: list[int] = []
    for target in session.exec(
        select(SurveyTarget).where(SurveyTarget.survey_id == survey.id)
    ).all():
        if (
            target.target_type == SurveyTargetType.child
            and str(target.target_value or "").isdigit()
        ):
            child_ids.append(int(target.target_value))
        elif (
            target.target_type == SurveyTargetType.classroom
            and str(target.target_value or "").isdigit()
        ):
            classroom_ids.append(int(target.target_value))
    notify_survey_published(
        session,
        survey_id=survey.id,
        title=survey.title,
        closes_at=survey.closes_at,
        audience_child_ids=child_ids,
        audience_classroom_ids=classroom_ids,
        created_by_name=actor_name,
    )


@router.get("/{survey_id}/answers.csv")
def survey_answers_csv(
    survey_id: int,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    survey = _load_survey(session, survey_id)
    require_survey_results(session, survey_id, current_user)
    questions = sorted(survey.questions, key=lambda item: (item.order, item.id or 0))
    families = {item.id: item for item in session.exec(select(Family)).all()}
    children = {item.id: item for item in session.exec(select(Child)).all()}
    users = {item.id: item for item in session.exec(select(User)).all()}

    output = io.StringIO()
    writer = csv.writer(output)
    question_headers = [
        f"Q{question.order}_{question.id}_{sanitize_csv_header_label(question.label)}"
        for question in questions
    ]
    writer.writerow(
        [
            "survey_id",
            "survey_title",
            "audience_type",
            "answer_unit",
            "submitted_at",
            "family_id",
            "family_name",
            "child_id",
            "child_name",
            "staff_user_id",
            "staff_user_name",
            "staff_role",
        ]
        + question_headers
    )
    for answer in sorted(survey.answers, key=lambda item: item.submitted_at):
        family = families.get(answer.family_id)
        child = children.get(answer.child_id)
        staff_user = users.get(answer.staff_user_id)
        responses = response_by_question(answer)
        writer.writerow(
            [
                survey.id,
                sanitize_csv_cell(survey.title),
                survey.audience_type.value,
                survey.answer_unit.value,
                answer.submitted_at.isoformat() if answer.submitted_at else "",
                answer.family_id or "",
                sanitize_csv_cell(family.family_name) if family else "",
                answer.child_id or "",
                sanitize_csv_cell(child.full_name) if child else "",
                str(answer.staff_user_id) if answer.staff_user_id else "",
                sanitize_csv_cell(staff_user.display_name) if staff_user else "",
                sanitize_csv_cell(staff_user.staff_role) if staff_user else "",
            ]
            + [
                sanitize_csv_cell(
                    answer_value_for_display(question, responses.get(question.id))
                )
                for question in questions
            ]
        )

    csv_text = "\ufeff" + output.getvalue()
    return StreamingResponse(
        iter([csv_text]),
        media_type="text/csv; charset=utf-8",
        headers={
            "Content-Disposition": f'attachment; filename="survey-{survey_id}-answers.csv"'
        },
    )


@router.post("/{survey_id}/result-viewers")
def update_result_viewers(
    survey_id: int,
    user_ids: list[str] = Form([]),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    if not current_user.is_admin:
        raise HTTPException(403, "結果閲覧者の設定は管理者だけが変更できます")
    _load_survey(session, survey_id)
    try:
        selected = {UUID(value) for value in user_ids}
    except ValueError as exc:
        raise HTTPException(400, "職員の指定が不正です") from exc
    active_ids = {user.id for user in list_active_staff_users(session)}
    if not selected <= active_ids:
        raise HTTPException(400, "利用可能な職員を選択してください")
    for row in session.exec(
        select(SurveyResultViewer).where(SurveyResultViewer.survey_id == survey_id)
    ).all():
        session.delete(row)
    session.flush()
    for user_id in selected:
        session.add(
            SurveyResultViewer(
                survey_id=survey_id, user_id=user_id, granted_by=current_user.name
            )
        )
    commit_with_retry(session)
    return RedirectResponse(f"/surveys/{survey_id}/edit", status_code=303)


@router.post("/trigger-reminders")
def trigger_survey_reminders(
    hours: int = Query(default=24, ge=1, le=168),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    """締切間近アンケートのリマインダー送信を実行する (P6-2)。"""
    if not getattr(current_user, "can_edit", False):
        raise HTTPException(403, "編集権限が必要です")
    from notification_hub import send_survey_deadline_reminders

    notifications = send_survey_deadline_reminders(session, threshold_hours=hours)
    commit_with_retry(session)
    return {"status": "ok", "sent_count": len(notifications)}
