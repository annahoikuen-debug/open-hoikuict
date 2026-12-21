from __future__ import annotations

from fastapi import APIRouter, Depends
from sqlmodel import Session

from auth import get_current_staff_user
from database import get_session
from zengin_service import (
    ZenginError,
    create_zengin_export,
    mark_zengin_export_submitted,
)

router = APIRouter()


@router.post("/zengin/{cycle_id}/create-ui")
def create_zengin_export_from_ui(
    cycle_id: int,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    from routers.billing import _dashboard_redirect, require_zengin_exporter

    require_zengin_exporter(session, current_user)
    try:
        export = create_zengin_export(session, cycle_id, created_by=current_user.name)
    except ZenginError as exc:
        return _dashboard_redirect(error=str(exc))
    return _dashboard_redirect(
        message=f"Zengin出力を作成しました: export_id={export.id}"
    )


@router.post("/zengin/exports/{export_id}/mark-submitted-ui")
def mark_zengin_export_submitted_from_ui(
    export_id: int,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    from routers.billing import _dashboard_redirect, require_zengin_exporter

    require_zengin_exporter(session, current_user)
    try:
        mark_zengin_export_submitted(session, export_id)
    except ZenginError as exc:
        return _dashboard_redirect(error=str(exc))
    return _dashboard_redirect(message=f"銀行提出済みにしました: export_id={export_id}")
