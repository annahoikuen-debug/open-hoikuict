"""Operational domain models extracted from models/core.py."""

import uuid
from datetime import date, datetime
from enum import Enum
from typing import TYPE_CHECKING, Any, Optional

from sqlalchemy import JSON
from sqlmodel import Column, Field, Relationship, SQLModel

from time_utils import ensure_utc, utc_now

if TYPE_CHECKING:
    from models.core import Classroom  # noqa: F401


class VideoStatus(str, Enum):
    draft = "draft"
    published = "published"
    archived = "archived"

    @property
    def label(self) -> str:
        return {
            self.draft: "下書き",
            self.published: "公開中",
            self.archived: "終了",
        }[self]


class VideoTargetType(str, Enum):
    all = "all"
    classroom = "classroom"

    @property
    def label(self) -> str:
        return {
            self.all: "全体（全学年）",
            self.classroom: "クラス限定",
        }[self]


class Video(SQLModel, table=True):
    __tablename__ = "videos"

    id: Optional[int] = Field(default=None, primary_key=True)
    title: str = Field(index=True)
    description: Optional[str] = None
    youtube_url: str
    youtube_video_id: str = Field(index=True)
    target_type: VideoTargetType = Field(default=VideoTargetType.all)
    target_classroom_id: Optional[int] = Field(
        default=None, foreign_key="classrooms.id", index=True
    )
    status: VideoStatus = Field(default=VideoStatus.published, index=True)
    published_at: datetime = Field(default_factory=utc_now, index=True)
    expires_at: Optional[datetime] = Field(default=None, index=True)
    created_by_staff_id: Optional[str] = None
    created_at: datetime = Field(default_factory=utc_now)
    updated_at: datetime = Field(default_factory=utc_now)

    target_classroom: Optional["Classroom"] = Relationship()

    @property
    def embed_url(self) -> str:
        return f"https://www.youtube-nocookie.com/embed/{self.youtube_video_id}?rel=0"

    @property
    def thumbnail_url(self) -> str:
        return f"https://img.youtube.com/vi/{self.youtube_video_id}/mqdefault.jpg"

    def is_currently_active(self, at_time: Optional[datetime] = None) -> bool:
        now = ensure_utc(at_time or utc_now())
        if self.status != VideoStatus.published:
            return False
        pub = ensure_utc(self.published_at)
        if pub and now and pub > now:
            return False
        exp = ensure_utc(self.expires_at)
        if exp and now and exp < now:
            return False
        return True

    @property
    def is_expired(self) -> bool:
        if not self.expires_at:
            return False
        exp = ensure_utc(self.expires_at)
        now = utc_now()
        return bool(exp and exp < now)


class DocumentExportLog(SQLModel, table=True):
    __tablename__ = "document_export_logs"

    id: Optional[int] = Field(default=None, primary_key=True)
    export_type: str = Field(
        index=True
    )  # 'attendance', 'zengin', 'monthly_plan', 'billing'
    export_format: str = Field(index=True)  # 'csv', 'xlsx', 'pdf', 'txt'
    target_month: Optional[str] = Field(default=None, index=True)
    exported_by_user_id: Optional[uuid.UUID] = Field(default=None, index=True)
    exported_by_name: Optional[str] = Field(default=None)
    record_count: Optional[int] = Field(default=None)
    file_size_bytes: Optional[int] = Field(default=None)
    status: str = Field(default="success")  # 'success', 'error', 'warning'
    error_message: Optional[str] = Field(default=None)
    created_at: datetime = Field(default_factory=utc_now)


class MessageTemplate(SQLModel, table=True):
    __tablename__ = "message_templates"

    id: Optional[int] = Field(default=None, primary_key=True)
    category: str = Field(
        default="daily_contact_reply", index=True
    )  # daily_contact_reply, notice, generic
    title: str
    content: str
    display_order: int = Field(default=0)
    is_active: bool = Field(default=True)
    created_at: datetime = Field(default_factory=utc_now)
    updated_at: datetime = Field(default_factory=utc_now)


class NapCheckRecord(SQLModel, table=True):
    __tablename__ = "nap_check_records"

    id: Optional[int] = Field(default=None, primary_key=True)
    child_id: int = Field(foreign_key="children.id", index=True)
    target_date: date = Field(index=True)
    slots: dict[str, Any] = Field(default_factory=dict, sa_column=Column(JSON))
    daily_memo: Optional[str] = Field(default=None, max_length=500)
    created_at: datetime = Field(default_factory=utc_now)
    updated_at: datetime = Field(default_factory=utc_now)
    created_by: Optional[str] = Field(default=None, max_length=100)
    updated_by: Optional[str] = Field(default=None, max_length=100)


class NapClassroomEnvironment(SQLModel, table=True):
    __tablename__ = "nap_classroom_environments"

    id: Optional[int] = Field(default=None, primary_key=True)
    classroom_id: int = Field(foreign_key="classrooms.id", index=True)
    target_date: date = Field(index=True)
    weather: Optional[str] = Field(default=None, max_length=20)
    room_temperature: Optional[float] = Field(default=None)
    humidity: Optional[float] = Field(default=None)
    notes: Optional[str] = Field(default=None, max_length=500)
    created_at: datetime = Field(default_factory=utc_now)
    updated_at: datetime = Field(default_factory=utc_now)
    created_by: Optional[str] = Field(default=None, max_length=100)
    updated_by: Optional[str] = Field(default=None, max_length=100)
