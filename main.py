import asyncio
import logging
import os
from contextlib import asynccontextmanager, suppress
from pathlib import Path
from urllib.parse import urlencode

from dotenv import load_dotenv

# Load local development settings before importing modules that inspect the
# environment. Existing process environment variables always take precedence.
# A development .env may exist beside the application. Never merge it into an
# explicitly production process, because development-only values (mock auth,
# open kiosk mode, disabled CSRF) must not leak into the production runtime.
if (os.getenv("HOIKUICT_ENV") or "").strip().lower() != "production":
    load_dotenv()

from fastapi import Depends, FastAPI
from fastapi.responses import FileResponse, RedirectResponse
from fastapi.staticfiles import StaticFiles
from starlette.exceptions import HTTPException as StarletteHTTPException

from auth import (
    configure_auth_backends_from_environment,
    get_current_staff_user,
    mock_auth_enabled,
    require_admin,
    require_can_edit,
    require_mock_staff_auth,
    staff_auth_http_exception_handler,
)
from calendar_import import router as calendar_import_router
from child_records.router import progress_router as child_progress_router
from child_records.router import router as child_records_router
from child_records.router import settings_router as child_record_settings_router
from class_kiosk.push import enabled as class_kiosk_worker_enabled
from class_kiosk.push import (
    validate_configuration as validate_class_kiosk_push_configuration,
)
from class_kiosk.push import worker_loop as class_kiosk_worker_loop
from class_kiosk.router import KioskResponseHeaders
from class_kiosk.router import admin_router as class_kiosk_admin_router
from class_kiosk.router import router as class_kiosk_router
from csrf import CsrfTokenMiddleware, verify_csrf
from database import (
    create_db_and_tables,
    sqlite_wal_checkpoint,
)
from parent_auth import parent_mail_worker_loop
from parent_push_operations import apply_parent_push_retention
from parent_push_runtime import parent_push_worker_enabled, parent_push_worker_loop
from plan_docs.routers.annual_library import router as annual_library_router
from plan_docs.routers.bunrei import router as plan_docs_bunrei_router
from plan_docs.routers.documents import router as plan_docs_documents_router
from plan_docs.routers.home import router as plan_docs_home_router
from plan_docs.routers.monthly_library import router as monthly_library_router
from plan_docs.routers.plans import router as plan_docs_plans_router
from plan_docs.routers.reflections import router as reflections_router
from plan_docs.routers.weekly_library import router as weekly_library_router
from plan_docs.runtime import ensure_runtime_files
from routers.attendance import router as attendance_router
from routers.attendance_checks import router as attendance_checks_router
from routers.backups import router as backups_router
from routers.billing import router as billing_router
from routers.calendar import mock_login_router as calendar_mock_login_router
from routers.calendar import router as calendar_router
from routers.care_certifications import router as care_certifications_router
from routers.child_change_requests import router as child_change_requests_router
from routers.child_health import router as child_health_router
from routers.children import router as children_router
from routers.classrooms import router as classrooms_router
from routers.daily_contacts import router as daily_contacts_router
from routers.data_transfers import _cleanup_stale_previews
from routers.data_transfers import router as data_transfers_router
from routers.dev_parent_push import router as dev_parent_push_router
from routers.document_exports import router as document_exports_router
from routers.document_reviews import router as document_reviews_router
from routers.extended_care_fees import router as extended_care_fees_router
from routers.facility_settings import router as facility_settings_router
from routers.families import router as families_router
from routers.guardian import router as guardian_router
from routers.initial_ledger import router as initial_ledger_router
from routers.institutional_records import event_series_router, highlights_router
from routers.institutional_records import router as institutional_records_router
from routers.meeting_notes import router as meeting_notes_router
from routers.message_templates import router as message_templates_router
from routers.monitoring import router as monitoring_router
from routers.nap_checks import router as nap_checks_router
from routers.notices import router as notices_router
from routers.paid_leave import router as paid_leave_router
from routers.parent_accounts import router as parent_accounts_router
from routers.parent_auth import router as parent_local_auth_router
from routers.parent_medical import router as parent_medical_router
from routers.parent_portal import mock_login_router as parent_portal_mock_login_router
from routers.parent_portal import router as parent_portal_router
from routers.parent_push import router as parent_push_router
from routers.parent_push import settings_router as parent_push_settings_router
from routers.pims_attendance import router as pims_attendance_router
from routers.restores import router as restores_router
from routers.search import router as search_router
from routers.settings import router as settings_router
from routers.staff_auth import local_login_router as staff_local_login_router
from routers.staff_auth import mock_login_router as staff_mock_login_router
from routers.staff_auth import router as staff_auth_router
from routers.staff_portal import router as staff_portal_router
from routers.staff_rooms import router as staff_rooms_router
from routers.staff_surveys import router as staff_surveys_router
from routers.surveys import router as surveys_router
from routers.terminal_monitor import router as terminal_monitor_router
from routers.videos import router as videos_router
from routers.zengin import router as zengin_router
from security_config import (
    deployment_environment,
    is_production,
    parent_auth_mode,
    staff_auth_mode,
    validate_runtime_security,
)
from security_headers import SecurityHeadersMiddleware
from shift_schedule.routers.contracts import router as shift_contracts_router
from shift_schedule.routers.exports import router as shift_exports_router
from shift_schedule.routers.facility import router as shift_facility_router
from shift_schedule.routers.home import router as shift_home_router
from shift_schedule.routers.nushift_export import router as shift_nushift_export_router
from shift_schedule.routers.plans import router as shift_plans_router
from shift_schedule.routers.plans_edit import router as shift_plans_edit_router
from shift_schedule.routers.staff_master import router as shift_staff_master_router
from shift_schedule.routers.staff_portal_requests import (
    router as shift_portal_requests_router,
)
from shift_schedule.routers.staff_requests_admin import (
    router as shift_requests_admin_router,
)
from shift_schedule.services.solve_jobs import solve_worker_loop
from shift_schedule.services.solve_jobs import (
    solver_available as solver_available_check,
)
from staff_recovery import staff_mail_worker_loop
from url_utils import safe_internal_redirect

logger = logging.getLogger(__name__)


def initialize_application() -> None:
    from logging_config import setup_logging

    setup_logging()
    validate_runtime_security()
    from rust_core_bridge import verify_rust_core_requirement

    verify_rust_core_requirement()
    validate_class_kiosk_push_configuration()
    from profile_config import format_profile_banner, should_enable_multi_tenant

    logger.info("\n" + format_profile_banner())
    configure_auth_backends_from_environment()
    _cleanup_stale_previews()
    ensure_runtime_files()
    create_db_and_tables()
    if should_enable_multi_tenant():
        from database_tenants.migration import (
            ensure_tenant_template_initialized,
            migrate_all_tenants_parallel,
        )

        ensure_tenant_template_initialized()
        migrate_all_tenants_parallel()
    apply_parent_push_retention()
    from shift_schedule.services.solve_jobs import recover_stale_jobs

    recover_stale_jobs()


@asynccontextmanager
async def lifespan(app: FastAPI):
    initialize_application()
    restore_probe = os.getenv("HOIKUICT_RESTORE_PROBE") == "1"
    background_tasks = (
        []
        if restore_probe
        else [asyncio.create_task(_after_restore_release(_preview_cleanup_loop))]
    )
    if not restore_probe and parent_push_worker_enabled():
        background_tasks.append(
            asyncio.create_task(_after_restore_release(parent_push_worker_loop))
        )
    if not restore_probe and class_kiosk_worker_enabled():
        background_tasks.append(
            asyncio.create_task(_after_restore_release(class_kiosk_worker_loop))
        )
    if (
        not restore_probe
        and parent_auth_mode() == "local_password"
        and os.getenv("HOIKUICT_PARENT_MAIL_TRANSPORT", "capture") != "disabled"
    ):
        background_tasks.append(
            asyncio.create_task(_after_restore_release(parent_mail_worker_loop))
        )
    if not restore_probe and staff_auth_mode() == "local_password":
        background_tasks.append(
            asyncio.create_task(_after_restore_release(staff_mail_worker_loop))
        )
    if solver_available_check():
        background_tasks.append(
            asyncio.create_task(_after_restore_release(solve_worker_loop))
        )
    try:
        yield
    finally:
        for task in background_tasks:
            task.cancel()
        for task in background_tasks:
            with suppress(asyncio.CancelledError):
                await task
        sqlite_wal_checkpoint("PASSIVE")


async def _after_restore_release(factory) -> None:
    if os.getenv("HOIKUICT_RESTORE_ENABLED") == "1":
        from restore_control import maintenance

        while maintenance() is not None:
            await asyncio.sleep(0.5)
    await factory()


async def _preview_cleanup_loop() -> None:
    while True:
        try:
            await asyncio.sleep(60 * 60)
            await asyncio.to_thread(_cleanup_stale_previews)
            await asyncio.to_thread(sqlite_wal_checkpoint, "PASSIVE")
        except Exception:
            logger.exception(
                "プレビュークリーンアップループでエラーが発生しました。続行します。"
            )
            await asyncio.sleep(60)


from version import __version__


async def global_exception_handler(request, exc: Exception):
    """未処理例外のグローバルハンドラ。

    例外の全体像 (スタックトレース) はログにのみ記録し、クライアントには
    UUID の error_id だけを返す。スタックトレース等の内部情報を漏らさない。
    """
    from uuid import uuid4

    error_id = str(uuid4())
    logger.exception(
        "Unhandled exception (error_id=%s) on %s %s",
        error_id,
        request.method,
        request.url.path,
    )
    request_id = getattr(request.state, "request_id", None) or str(uuid4())
    security_headers = {
        "X-Request-ID": request_id,
        "X-Frame-Options": "DENY",
        "X-Content-Type-Options": "nosniff",
        "X-XSS-Protection": "1; mode=block",
        "Referrer-Policy": "strict-origin-when-cross-origin",
    }
    accept = request.headers.get("accept", "")
    if "text/html" in accept:
        from template_utils import create_templates

        return create_templates().TemplateResponse(
            request,
            "500.html",
            {"error_id": error_id},
            status_code=500,
            headers=security_headers,
        )
    from fastapi.responses import JSONResponse

    return JSONResponse(
        status_code=500,
        content={"detail": "Internal Server Error", "error_id": error_id},
        headers=security_headers,
    )


# 本番環境では API 設計図 (/docs, /redoc) と OpenAPI スキーマ (/openapi.json) を非公開にする (SEC01)。
_production_docs_hidden = is_production()
app = FastAPI(
    title="open-hoikuict",
    version=__version__,
    lifespan=lifespan,
    dependencies=[Depends(verify_csrf)],
    docs_url=None if _production_docs_hidden else "/docs",
    redoc_url=None if _production_docs_hidden else "/redoc",
    openapi_url=None if _production_docs_hidden else "/openapi.json",
)
app.add_exception_handler(StarletteHTTPException, staff_auth_http_exception_handler)
app.add_exception_handler(Exception, global_exception_handler)


@app.middleware("http")
async def request_id_middleware(request, call_next):
    """リクエストごとに X-Request-ID を発行し、ログコンテキストに設定する。"""
    from uuid import uuid4

    from logging_config import request_id_var

    raw_id = request.headers.get("X-Request-ID") or str(uuid4())
    # ヘッダーインジェクション対策：制御文字・改行を除去し、長さを制限する。
    request_id = "".join(
        ch for ch in raw_id if ch.isprintable() and ch not in "\r\n\t"
    )[:128] or str(uuid4())
    request.state.request_id = request_id
    token = request_id_var.set(request_id)
    try:
        response = await call_next(request)
    finally:
        request_id_var.reset(token)
    response.headers["X-Request-ID"] = request_id
    return response


app.add_middleware(CsrfTokenMiddleware)
app.add_middleware(SecurityHeadersMiddleware)
app.add_middleware(KioskResponseHeaders)
app.mount(
    "/static", StaticFiles(directory=Path(__file__).parent / "static"), name="static"
)


@app.get("/favicon.ico", include_in_schema=False)
def favicon():
    return FileResponse(Path(__file__).parent / "static" / "favicon.ico")


# 操作マニュアルのプレビューは開発環境・ステージング限定で公開する (SEC01)。
if not is_production():
    app.mount(
        "/manual-guide-preview",
        StaticFiles(
            directory=Path(__file__).parent / "docs" / "manual-guide-preview", html=True
        ),
        name="manual_guide",
    )
app.include_router(staff_portal_router)
app.include_router(class_kiosk_router)
app.include_router(class_kiosk_admin_router)
app.include_router(search_router)
app.include_router(message_templates_router)
app.include_router(classrooms_router)
app.include_router(data_transfers_router)
app.include_router(initial_ledger_router)
app.include_router(families_router)
app.include_router(children_router)
app.include_router(care_certifications_router)
app.include_router(child_records_router)
app.include_router(child_health_router)
app.include_router(child_change_requests_router)
app.include_router(attendance_router)
app.include_router(attendance_checks_router)
app.include_router(nap_checks_router)
app.include_router(pims_attendance_router)
app.include_router(extended_care_fees_router)
app.include_router(billing_router)
app.include_router(backups_router)
app.include_router(restores_router)
app.include_router(guardian_router)
app.include_router(parent_accounts_router)
app.include_router(parent_portal_router)
app.include_router(parent_medical_router)
app.include_router(parent_push_router)
app.include_router(parent_push_settings_router)
app.include_router(calendar_router)
app.include_router(calendar_import_router)
app.include_router(staff_auth_router)
app.include_router(institutional_records_router)
if deployment_environment() == "development":
    app.include_router(dev_parent_push_router)
app.include_router(highlights_router)
app.include_router(event_series_router)
app.include_router(meeting_notes_router)
app.include_router(notices_router)
app.include_router(daily_contacts_router)
app.include_router(staff_rooms_router)
app.include_router(document_reviews_router)
app.include_router(terminal_monitor_router)
app.include_router(settings_router)
app.include_router(facility_settings_router)
app.include_router(paid_leave_router)
app.include_router(surveys_router)
app.include_router(staff_surveys_router)
app.include_router(zengin_router)
app.include_router(videos_router)
app.include_router(document_exports_router)
app.include_router(child_record_settings_router)
app.include_router(child_progress_router)
if mock_auth_enabled() and staff_auth_mode() == "mock":
    app.include_router(staff_mock_login_router)
    app.include_router(calendar_mock_login_router)
if mock_auth_enabled() and parent_auth_mode() == "mock":
    app.include_router(parent_portal_mock_login_router)
if staff_auth_mode() == "local_password":
    app.include_router(staff_local_login_router)
if parent_auth_mode() == "local_password":
    app.include_router(parent_local_auth_router)
app.include_router(plan_docs_home_router, prefix="/plans")
app.include_router(plan_docs_plans_router, prefix="/plans")
app.include_router(plan_docs_documents_router, prefix="/plans")
app.include_router(plan_docs_bunrei_router, prefix="/plans")
app.include_router(monthly_library_router, prefix="/plans")
app.include_router(annual_library_router, prefix="/plans")
app.include_router(weekly_library_router, prefix="/plans")
app.include_router(reflections_router, prefix="/plans")
app.include_router(shift_home_router, dependencies=[Depends(get_current_staff_user)])
app.include_router(
    shift_facility_router,
    dependencies=[Depends(get_current_staff_user), Depends(require_admin)],
)
app.include_router(
    shift_contracts_router,
    dependencies=[Depends(get_current_staff_user), Depends(require_admin)],
)
app.include_router(shift_plans_router, dependencies=[Depends(get_current_staff_user)])
app.include_router(
    shift_plans_edit_router,
    dependencies=[Depends(get_current_staff_user), Depends(require_can_edit)],
)
app.include_router(
    shift_staff_master_router,
    dependencies=[Depends(get_current_staff_user), Depends(require_can_edit)],
)
app.include_router(
    shift_portal_requests_router,
    dependencies=[Depends(get_current_staff_user), Depends(require_can_edit)],
)
app.include_router(
    shift_requests_admin_router,
    dependencies=[Depends(get_current_staff_user), Depends(require_admin)],
)
app.include_router(
    shift_nushift_export_router,
    dependencies=[Depends(get_current_staff_user), Depends(require_admin)],
)
app.include_router(shift_exports_router, dependencies=[Depends(get_current_staff_user)])
app.include_router(monitoring_router)


@app.get("/switch-role", dependencies=[Depends(require_mock_staff_auth)])
def switch_role(redirect: str = "/"):
    target = safe_internal_redirect(redirect, "/")
    return RedirectResponse(
        url=f"/staff/login?{urlencode({'redirect': target})}", status_code=303
    )


@app.get("/healthz")
def healthz():
    # 本番環境ではアプリのバージョン情報を外部に露出しない (SEC01)。
    if is_production():
        return {"status": "ok"}
    return {"status": "ok", "version": __version__}
