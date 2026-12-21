from __future__ import annotations

import base64
import binascii
import hashlib
import json
import os
import time
from pathlib import Path
from uuid import UUID, uuid4

from fastapi import (
    APIRouter,
    Depends,
    File,
    Form,
    HTTPException,
    Query,
    Request,
    UploadFile,
)
from fastapi.responses import HTMLResponse, RedirectResponse, Response
from sqlmodel import Session, select

from auth import get_current_staff_user, require_admin, require_child_record_manager
from csrf import verify_csrf
from data_transfer_service import (
    build_csv_content,
    build_xlsx_content,
    commit_import,
    dataset_options,
    export_rows,
    get_dataset,
    preview_import,
    template_rows,
)
from database import get_session
from models import ChildStatus, Classroom, DataTransferLog, ParentAccountStatus
from ninka_transfer_service import build_ninka_xlsx_content, default_fiscal_year
from time_utils import utc_now

router = APIRouter(prefix="/data-transfers", tags=["data_transfers"])
from template_utils import create_templates

templates = create_templates()

PREVIEW_DIR = Path("storage/data_transfer_previews")
PREVIEW_TTL_SECONDS = 60 * 60 * 24


def _preview_dir() -> Path:
    configured = os.getenv("HOIKUICT_PREVIEW_DIR")
    return Path(configured) if configured else PREVIEW_DIR


def _cleanup_stale_previews(*, now: float | None = None) -> int:
    directory = _preview_dir()
    if not directory.exists():
        return 0
    threshold = (time.time() if now is None else now) - PREVIEW_TTL_SECONDS
    removed = 0
    for path in directory.glob("*.json"):
        try:
            if path.stat().st_mtime < threshold:
                path.unlink()
                removed += 1
        except FileNotFoundError:
            # Multiple workers may clean the same expired file.
            continue
    return removed


def _split_file_name(file_name: str) -> tuple[str, str]:
    if "." not in file_name:
        raise HTTPException(status_code=404, detail="ファイル形式が指定されていません")
    dataset, extension = file_name.rsplit(".", 1)
    extension = extension.lower()
    if extension not in {"csv", "xlsx"}:
        raise HTTPException(status_code=404, detail="未対応のファイル形式です")
    try:
        get_dataset(dataset)
    except ValueError as exc:
        raise HTTPException(status_code=404, detail=str(exc)) from exc
    return dataset, extension


def _download_response(
    *, rows: list[list[str]], dataset: str, extension: str, filename: str
) -> Response:
    definition = get_dataset(dataset)
    if extension == "csv":
        return Response(
            content=build_csv_content(rows),
            media_type="text/csv; charset=utf-8",
            headers={"Content-Disposition": f'attachment; filename="{filename}"'},
        )
    return Response(
        content=build_xlsx_content(rows, definition.sheet_name),
        media_type="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        headers={"Content-Disposition": f'attachment; filename="{filename}"'},
    )


def _export_filename(dataset: str, extension: str) -> str:
    timestamp = utc_now().strftime("%Y%m%d-%H%M")
    return f"hoikuict-{dataset.replace('_', '-')}-{timestamp}.{extension}"


def _template_filename(dataset: str, extension: str) -> str:
    return f"hoikuict-{dataset.replace('_', '-')}-template.{extension}"


def _recent_logs(session: Session) -> list[DataTransferLog]:
    return session.exec(
        select(DataTransferLog)
        .order_by(DataTransferLog.created_at.desc(), DataTransferLog.id.desc())
        .limit(10)
    ).all()


def _classrooms(session: Session) -> list[Classroom]:
    return session.exec(
        select(Classroom).order_by(Classroom.display_order, Classroom.id)
    ).all()


def _render_index(
    request: Request,
    session: Session,
    current_user,
    *,
    preview_result=None,
    ninka_error: str = "",
    notice: str = "",
    status_code: int = 200,
) -> HTMLResponse:
    return templates.TemplateResponse(
        request,
        "data_transfers/index.html",
        {
            "request": request,
            "current_user": current_user,
            "datasets": [
                item
                for item in dataset_options()
                if item.id != "staff_users" or current_user.is_admin
            ],
            "classrooms": _classrooms(session),
            "child_status_options": list(ChildStatus),
            "parent_status_options": list(ParentAccountStatus),
            "logs": _recent_logs(session),
            "preview_result": preview_result,
            "selected_dataset": preview_result.dataset
            if preview_result
            else request.query_params.get("dataset", "classrooms"),
            "ninka_default_fiscal_year": default_fiscal_year(),
            "ninka_error": ninka_error,
            "notice": notice,
        },
        status_code=status_code,
    )


def _save_preview_file(
    dataset: str,
    filename: str,
    content: bytes,
    *,
    owner: str = "",
    revision: str = "",
    excluded_rows: list[int] | None = None,
) -> str:
    _cleanup_stale_previews()
    directory = _preview_dir()
    directory.mkdir(parents=True, exist_ok=True)
    token = uuid4().hex
    payload = {
        "dataset": dataset,
        "filename": filename,
        "content": base64.b64encode(content).decode("ascii"),
        "owner": owner,
        "revision": revision,
        "excluded_rows": excluded_rows or [],
        "sha256": hashlib.sha256(content).hexdigest(),
    }
    final_path = directory / f"{token}.json"
    temporary_path = directory / f".{token}.{uuid4().hex}.tmp"
    descriptor = os.open(temporary_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    try:
        with os.fdopen(descriptor, "w", encoding="utf-8") as file_object:
            json.dump(payload, file_object, ensure_ascii=False)
            file_object.flush()
            os.fsync(file_object.fileno())
        os.replace(temporary_path, final_path)
        final_path.chmod(0o600)
    except Exception:
        try:
            temporary_path.unlink()
        except FileNotFoundError:
            pass
        raise
    return token


def _load_preview_file(
    token: str,
    expected_dataset: str,
    *,
    owner: str | None = None,
    claim: bool = False,
    with_options: bool = False,
):
    _cleanup_stale_previews()
    try:
        if UUID(str(token)).hex != token:
            raise ValueError
    except (TypeError, ValueError):
        raise HTTPException(
            status_code=400, detail="インポート確認データが見つかりません"
        )
    path = _preview_dir() / f"{token}.json"
    if not path.exists():
        raise HTTPException(
            status_code=400, detail="インポート確認データが見つかりません"
        )
    try:
        payload = json.loads(path.read_text(encoding="utf-8"))
        content = base64.b64decode(payload["content"], validate=True)
    except (
        OSError,
        KeyError,
        TypeError,
        ValueError,
        json.JSONDecodeError,
        binascii.Error,
    ) as exc:
        try:
            path.unlink()
        except FileNotFoundError:
            pass
        raise HTTPException(
            status_code=400, detail="インポート確認データが壊れています"
        ) from exc
    if payload.get("dataset") != expected_dataset:
        raise HTTPException(
            status_code=400, detail="インポート確認データの種類が一致しません"
        )
    if owner is not None and (
        payload.get("owner") != owner or not payload.get("revision")
    ):
        raise HTTPException(
            status_code=403,
            detail="この確認データは利用できません。ご自身で事前検証してください。",
        )
    if payload.get("sha256") != hashlib.sha256(content).hexdigest():
        raise HTTPException(
            status_code=400,
            detail="確認データが変更されています。もう一度事前検証してください。",
        )
    exclusions = payload.get("excluded_rows", [])
    if not isinstance(exclusions, list) or any(
        type(n) is not int or n < 2 for n in exclusions
    ):
        raise HTTPException(400, "確認データの除外行が不正です。")
    if claim:
        # Atomic rename gives a token to exactly one worker. A failed import needs a new preview.
        claimed = path.with_suffix(f".{uuid4().hex}.claimed")
        try:
            path.rename(claimed)
        except FileNotFoundError as exc:
            raise HTTPException(
                status_code=400, detail="この確認データはすでに使用されています。"
            ) from exc
        claimed.unlink()
        values = (str(payload["filename"]), content, payload["revision"])
        return (*values, exclusions) if with_options else values
    values = (str(payload.get("filename") or f"{expected_dataset}.csv"), content)
    return (*values, exclusions) if with_options else values


def _preview_owner(user) -> str:
    return str(user.user_id) if user.user_id else f"mock:{user.role.value}:{user.name}"


def _require_dataset_access(user, dataset):
    require_child_record_manager(user)
    if dataset == "staff_users":
        require_admin(user)


def _delete_preview_file(token: str) -> None:
    path = _preview_dir() / f"{token}.json"
    try:
        path.unlink()
    except FileNotFoundError:
        pass


@router.get("/", response_class=HTMLResponse)
def data_transfer_page(
    request: Request,
    notice: str = Query(default=""),
    preview: str = Query(default=""),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    if preview:
        _require_dataset_access(current_user, "families")
        filename, content, exclusions = _load_preview_file(
            preview, "families", owner=_preview_owner(current_user), with_options=True
        )
        result = preview_import(
            session, "families", filename, content, excluded_rows=exclusions
        )
        result.preview_token = preview
        result.recheck_required = True
        return _render_index(request, session, current_user, preview_result=result)
    return _render_index(request, session, current_user, notice=notice)


@router.get("/templates/{file_name}")
def download_template(
    file_name: str,
    current_user=Depends(get_current_staff_user),
):
    require_child_record_manager(current_user)
    dataset, extension = _split_file_name(file_name)
    _require_dataset_access(current_user, dataset)
    return _download_response(
        rows=template_rows(dataset),
        dataset=dataset,
        extension=extension,
        filename=_template_filename(dataset, extension),
    )


@router.get("/export/{file_name}")
def download_export(
    file_name: str,
    classroom_id: str = Query(default=""),
    status: str = Query(default=""),
    archive_scope: str = Query(default="active", pattern="^(active|archived|all)$"),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_child_record_manager(current_user)
    dataset, extension = _split_file_name(file_name)
    _require_dataset_access(current_user, dataset)
    rows = export_rows(
        session,
        dataset,
        classroom_id=classroom_id,
        status=status,
        archive_scope=archive_scope,
    )
    return _download_response(
        rows=rows,
        dataset=dataset,
        extension=extension,
        filename=_export_filename(dataset, extension),
    )


@router.post("/import/{dataset}/preview", response_class=HTMLResponse)
async def preview_import_file(
    request: Request,
    dataset: str,
    file: UploadFile = File(...),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    _require_dataset_access(current_user, dataset)
    try:
        get_dataset(dataset)
    except ValueError as exc:
        raise HTTPException(status_code=404, detail=str(exc)) from exc

    content = await file.read()
    filename = file.filename or f"{dataset}.csv"
    result = preview_import(session, dataset, filename, content)
    if result.source_rows or (not result.errors and result.total_rows > 0):
        result.preview_token = _save_preview_file(
            dataset,
            filename,
            content,
            owner=_preview_owner(current_user),
            revision=result.revision,
        )
    return _render_index(request, session, current_user, preview_result=result)


@router.post(
    "/import/families/repreview",
    response_class=HTMLResponse,
    dependencies=[Depends(verify_csrf)],
)
def repreview_families(
    request: Request,
    preview_token: str = Form(""),
    excluded_rows: list[int] = Form(default=[]),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    _require_dataset_access(current_user, "families")
    filename, content = _load_preview_file(
        preview_token, "families", owner=_preview_owner(current_user)
    )
    result = preview_import(
        session, "families", filename, content, excluded_rows=excluded_rows
    )
    if result.source_rows:
        result.preview_token = _save_preview_file(
            "families",
            filename,
            content,
            owner=_preview_owner(current_user),
            revision=result.revision,
            excluded_rows=result.excluded_rows,
        )
        _delete_preview_file(preview_token)
    return _render_index(request, session, current_user, preview_result=result)


@router.post("/import/{dataset}/commit", response_class=HTMLResponse)
async def commit_import_file(
    request: Request,
    dataset: str,
    preview_token: str = Form(""),
    file: UploadFile | None = File(None),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    _require_dataset_access(current_user, dataset)
    try:
        get_dataset(dataset)
    except ValueError as exc:
        raise HTTPException(status_code=404, detail=str(exc)) from exc

    if not preview_token:
        raise HTTPException(
            status_code=400, detail="先に事前検証を行い、変更内容を確認してください。"
        )
    filename, content, revision, exclusions = _load_preview_file(
        preview_token,
        dataset,
        owner=_preview_owner(current_user),
        claim=True,
        with_options=True,
    )
    result = commit_import(
        session,
        dataset,
        filename,
        content,
        actor_name=current_user.name,
        expected_revision=revision,
        actor_id=str(current_user.user_id) if current_user.user_id else None,
        excluded_rows=exclusions,
    )
    if result.errors:
        return _render_index(
            request, session, current_user, preview_result=result, status_code=400
        )
    return RedirectResponse(
        url=f"/data-transfers/?notice=imported-{dataset}-{result.create_count}-{result.update_count}",
        status_code=303,
    )


@router.post("/ninka/export")
async def export_ninka_input(
    request: Request,
    template_file: UploadFile = File(...),
    fiscal_year: int | None = Form(None),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_child_record_manager(current_user)
    filename = template_file.filename or "ninka_input.xlsx"
    if not filename.lower().endswith(".xlsx"):
        return _render_index(
            request,
            session,
            current_user,
            ninka_error="認可施設帳票の Excel ファイル（.xlsx）を選択してください。",
            status_code=400,
        )

    content = await template_file.read()
    if not content:
        return _render_index(
            request,
            session,
            current_user,
            ninka_error="認可施設帳票ファイルが空です。",
            status_code=400,
        )

    try:
        output, summary = build_ninka_xlsx_content(
            session, content, fiscal_year=fiscal_year
        )
    except ValueError as exc:
        return _render_index(
            request, session, current_user, ninka_error=str(exc), status_code=400
        )

    export_filename = f"hoikuict-ninka-input-{summary.fiscal_year}-{utc_now().strftime('%Y%m%d-%H%M')}.xlsx"
    return Response(
        content=output,
        media_type="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        headers={"Content-Disposition": f'attachment; filename="{export_filename}"'},
    )
