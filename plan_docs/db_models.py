from __future__ import annotations

from datetime import datetime
from typing import Optional
from uuid import UUID, uuid4

from sqlalchemy import Column, LargeBinary, UniqueConstraint
from sqlalchemy.types import JSON
from sqlmodel import Field, SQLModel

import child_records.models  # noqa: F401
from time_utils import utc_now


class PlanDocumentRow(SQLModel, table=True):
    __tablename__ = "plan_documents"
    __table_args__ = (
        UniqueConstraint(
            "document_type",
            "child_id",
            "target_month",
            name="uq_plan_document_child_month",
        ),
        UniqueConstraint(
            "document_type",
            "child_id",
            "record_cycle_key",
            name="uq_plan_document_child_cycle_constraint",
        ),
    )

    id: Optional[int] = Field(default=None, primary_key=True)
    document_type: str = Field(index=True)
    status: str = Field(index=True)
    title: str
    nursery_ref: str
    classroom_ref: str = Field(index=True)
    actor_ref: Optional[str] = None
    owner_name: str
    school_year: Optional[int] = Field(default=None, index=True)
    target_month: Optional[str] = None
    target_week: Optional[str] = None
    week_start_date: Optional[str] = None
    target_date: Optional[str] = None
    period_start: Optional[str] = Field(default=None, index=True)
    period_end: Optional[str] = Field(default=None, index=True)
    record_cycle_key: Optional[str] = Field(default=None, index=True)
    setting_version_id: Optional[int] = Field(
        default=None,
        foreign_key="child_record_setting_versions.id",
        index=True,
    )
    age_class: Optional[str] = None
    child_id: Optional[int] = Field(default=None, foreign_key="children.id", index=True)
    child_ref: Optional[str] = None
    child_name: Optional[str] = None
    parent_document_id: Optional[int] = None
    related_document_ids: list[int] = Field(
        default_factory=list, sa_column=Column(JSON)
    )
    sections: list[dict] = Field(default_factory=list, sa_column=Column(JSON))
    schedule: Optional[dict] = Field(default=None, sa_column=Column(JSON))
    weekly_sheet: Optional[dict] = Field(default=None, sa_column=Column(JSON))
    weekly_sheet_key: Optional[str] = Field(default=None, unique=True, index=True)
    monthly_sheet: Optional[dict] = Field(default=None, sa_column=Column(JSON))
    monthly_sheet_key: Optional[str] = Field(default=None, unique=True, index=True)
    annual_sheet: Optional[dict] = Field(default=None, sa_column=Column(JSON))
    annual_sheet_key: Optional[str] = Field(default=None, unique=True, index=True)
    confirmation_items: list[str] = Field(default_factory=list, sa_column=Column(JSON))
    created_at: datetime = Field(default_factory=utc_now)
    updated_at: datetime = Field(default_factory=utc_now)


class PlanDocumentAction(SQLModel, table=True):
    __tablename__ = "plan_document_actions"

    id: Optional[int] = Field(default=None, primary_key=True)
    document_id: int = Field(foreign_key="plan_documents.id", index=True)
    document_type: str
    action: str
    comment: Optional[str] = None
    actor_ref: str
    actor_name: Optional[str] = None
    revision_id: Optional[int] = Field(default=None, foreign_key="plan_revisions.id")
    created_at: datetime = Field(default_factory=utc_now)


class PlanReviewNotificationRow(SQLModel, table=True):
    __tablename__ = "plan_review_notifications"
    __table_args__ = (
        UniqueConstraint(
            "review_revision_id",
            "recipient_user_id",
            name="uq_plan_review_notification_recipient_revision",
        ),
    )

    id: Optional[int] = Field(default=None, primary_key=True)
    document_id: int = Field(foreign_key="plan_documents.id", index=True)
    review_revision_id: int = Field(foreign_key="plan_revisions.id", index=True)
    recipient_user_id: UUID = Field(foreign_key="users.id", index=True)
    nursery_ref: str = Field(index=True)
    document_title: str
    notification_kind: str = Field(default="review_request", index=True)
    decision_status: Optional[str] = Field(default=None, index=True)
    decided_by_name: Optional[str] = None
    decision_comment: Optional[str] = None
    requested_by_ref: str
    requested_by_name: str
    created_at: datetime = Field(default_factory=utc_now, index=True)
    read_at: Optional[datetime] = Field(default=None, index=True)
    resolved_at: Optional[datetime] = Field(default=None, index=True)


class PlanDailyReflectionRow(SQLModel, table=True):
    __tablename__ = "plan_daily_reflections"
    __table_args__ = (
        UniqueConstraint("document_id", name="uq_plan_daily_reflection_document"),
    )

    id: Optional[int] = Field(default=None, primary_key=True)
    document_id: int = Field(foreign_key="plan_documents.id", index=True)
    body: str = Field(default="")
    status: str = Field(default="draft", index=True)
    updated_by: str
    updated_at: datetime = Field(default_factory=utc_now)
    submitted_by: Optional[str] = None
    submitted_at: Optional[datetime] = Field(default=None, index=True)


class PlanReflectionDraftRow(SQLModel, table=True):
    __tablename__ = "plan_reflection_drafts"
    __table_args__ = (
        UniqueConstraint("document_id", "period", name="uq_reflection_document_period"),
    )

    id: Optional[int] = Field(default=None, primary_key=True)
    document_id: int = Field(foreign_key="plan_documents.id", index=True)
    period: int  # -1: daily reflection; 0..3: annual periods
    values: list[str] = Field(default_factory=list, sa_column=Column(JSON))
    version: int = Field(default=1)
    status: str = Field(default="draft")
    updated_by: str
    updated_at: datetime = Field(default_factory=utc_now)


class PlanReflectionReviewRow(SQLModel, table=True):
    __tablename__ = "plan_reflection_reviews"
    __table_args__ = (
        UniqueConstraint(
            "draft_id", "draft_version", name="uq_reflection_review_version"
        ),
    )

    id: Optional[int] = Field(default=None, primary_key=True)
    draft_id: int = Field(foreign_key="plan_reflection_drafts.id", index=True)
    document_id: int = Field(foreign_key="plan_documents.id", index=True)
    nursery_ref: str = Field(index=True)
    draft_version: int
    snapshot: dict = Field(default_factory=dict, sa_column=Column(JSON))
    status: str = Field(default="pending", index=True)
    requested_by: str
    requested_by_name: str
    created_at: datetime = Field(default_factory=utc_now)
    decided_by: Optional[str] = None
    decided_by_name: Optional[str] = None
    decision_comment: Optional[str] = None
    decided_at: Optional[datetime] = None


class PlanReflectionNotificationRow(SQLModel, table=True):
    __tablename__ = "plan_reflection_notifications"
    __table_args__ = (
        UniqueConstraint(
            "review_id", "recipient_user_id", "kind", name="uq_reflection_notification"
        ),
    )

    id: Optional[int] = Field(default=None, primary_key=True)
    review_id: int = Field(foreign_key="plan_reflection_reviews.id", index=True)
    recipient_user_id: UUID = Field(foreign_key="users.id", index=True)
    kind: str = Field(default="review_request")
    created_at: datetime = Field(default_factory=utc_now)
    read_at: Optional[datetime] = None
    resolved_at: Optional[datetime] = None


class PlanDocumentHeadRow(SQLModel, table=True):
    __tablename__ = "plan_document_heads"
    __table_args__ = (
        UniqueConstraint("document_id", name="uq_plan_document_head_document"),
        UniqueConstraint("public_id", name="uq_plan_document_head_public_id"),
        UniqueConstraint(
            "nursery_ref",
            "classroom_ref",
            "target_date",
            "plan_scope_key",
            name="uq_daily_plan_scope",
        ),
    )

    id: Optional[int] = Field(default=None, primary_key=True)
    document_id: int = Field(foreign_key="plan_documents.id", index=True)
    public_id: str = Field(default_factory=lambda: str(uuid4()), index=True)
    nursery_ref: str = Field(index=True)
    classroom_ref: str = Field(index=True)
    target_date: Optional[str] = Field(default=None, index=True)
    plan_scope_key: str = Field(default="main")
    current_revision_id: Optional[int] = Field(default=None, index=True)
    review_revision_id: Optional[int] = Field(default=None, index=True)
    approved_revision_id: Optional[int] = Field(default=None, index=True)
    template_version_id: Optional[int] = Field(default=None, index=True)
    lock_version: int = Field(default=1)
    deleted_at: Optional[datetime] = Field(default=None, index=True)
    created_at: datetime = Field(default_factory=utc_now)
    updated_at: datetime = Field(default_factory=utc_now)


class PlanRevisionRow(SQLModel, table=True):
    __tablename__ = "plan_revisions"
    __table_args__ = (
        UniqueConstraint("document_id", "revision_no", name="uq_plan_revision_number"),
    )

    id: Optional[int] = Field(default=None, primary_key=True)
    document_id: int = Field(foreign_key="plan_documents.id", index=True)
    revision_no: int
    payload_schema_version: str = Field(default="1")
    snapshot: dict = Field(default_factory=dict, sa_column=Column(JSON))
    reason: Optional[str] = None
    content_hash: str = Field(index=True)
    created_by: str
    created_at: datetime = Field(default_factory=utc_now)


class PlanExecutionChangeRow(SQLModel, table=True):
    __tablename__ = "plan_execution_changes"

    id: Optional[int] = Field(default=None, primary_key=True)
    document_id: int = Field(foreign_key="plan_documents.id", index=True)
    base_revision_id: int = Field(foreign_key="plan_revisions.id", index=True)
    approval_state_at_change: str = Field(index=True)
    affected_block_key: Optional[str] = Field(default=None, index=True)
    reason_code: str = Field(index=True)
    reason_note: Optional[str] = None
    impact_level: str = Field(index=True)
    before_snapshot: dict = Field(default_factory=dict, sa_column=Column(JSON))
    after_snapshot: dict = Field(default_factory=dict, sa_column=Column(JSON))
    changed_at: datetime
    recorded_by: str
    recorded_at: datetime = Field(default_factory=utc_now)
    confirmation_status: str = Field(default="not_required", index=True)
    confirmed_by: Optional[str] = None
    confirmed_at: Optional[datetime] = None
    confirmation_comment: Optional[str] = None
    corrects_change_id: Optional[int] = Field(
        default=None,
        foreign_key="plan_execution_changes.id",
        index=True,
    )


class PlanDocumentAttachmentRow(SQLModel, table=True):
    __tablename__ = "plan_document_attachments"

    id: str = Field(default_factory=lambda: uuid4().hex, primary_key=True)
    plan_document_id: Optional[int] = Field(
        default=None, foreign_key="plan_documents.id", index=True
    )
    file_name: str
    content_type: str = Field(default="image/png")
    caption: Optional[str] = None
    layout_position: str = Field(default="appendix")
    file_size: int = Field(default=0)
    content: bytes = Field(sa_column=Column(LargeBinary, nullable=False))
    created_at: datetime = Field(default_factory=utc_now)
