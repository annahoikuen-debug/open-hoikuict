import os
from dataclasses import dataclass
from enum import Enum
from typing import Annotated, Any, Literal, Optional, Protocol
from urllib.parse import quote, unquote, urlencode
from uuid import UUID

from fastapi import Depends, HTTPException, Request, Response
from fastapi.exception_handlers import http_exception_handler
from fastapi.responses import RedirectResponse
from starlette.exceptions import HTTPException as StarletteHTTPException
from starlette.requests import HTTPConnection

from csrf import rotate_csrf_token
from models.organization import DEFAULT_FACILITY_ID, DEFAULT_ORGANIZATION_ID
from security_config import parent_auth_mode, secure_cookie_enabled, staff_auth_mode


class Role(str, Enum):
    VIEW_ONLY = "view_only"
    CAN_EDIT = "can_edit"
    ADMIN = "admin"


ROLE_LABELS = {
    Role.VIEW_ONLY: "閲覧のみ",
    Role.CAN_EDIT: "編集可",
    Role.ADMIN: "管理者",
}

MOCK_ROLE_COOKIE = "mock_role"
MOCK_PARENT_ACCOUNT_COOKIE = "mock_parent_account_id"
MOCK_CALENDAR_USER_COOKIE = "mock_calendar_user_id"
MOCK_STAFF_NAME_COOKIE = "mock_staff_name"
MOCK_CHILD_RECORDS_PERMISSION_COOKIE = "mock_can_manage_child_records"
LOCAL_STAFF_SESSION_COOKIE = "hoikuict_staff_session"
PRODUCTION_STAFF_SESSION_COOKIE = "__Host-hoikuict_staff_session"
LOCAL_PARENT_SESSION_COOKIE = "hoikuict_parent_session"
PRODUCTION_PARENT_SESSION_COOKIE = "__Host-hoikuict_parent_session"


def _auth_cookie_kwargs() -> dict[str, Any]:
    return {
        "httponly": True,
        "secure": secure_cookie_enabled(),
        "samesite": "lax",
        "path": "/",
    }


def mock_auth_enabled() -> bool:
    return os.getenv("HOIKUICT_ENABLE_MOCK_AUTH") == "1"


@dataclass(slots=True)
class StaffUser:
    role: Role
    name: str = "モック職員"
    user_id: Optional[UUID] = None
    can_manage_child_records: bool = False
    organization_id: UUID = DEFAULT_ORGANIZATION_ID
    facility_id: UUID = DEFAULT_FACILITY_ID
    is_corporate_admin: bool = False

    def __post_init__(self) -> None:
        if self.role == Role.ADMIN:
            self.can_manage_child_records = True

    @property
    def staff_id(self) -> Optional[str]:
        return str(self.user_id) if self.user_id is not None else None

    @property
    def can_view(self) -> bool:
        return True

    @property
    def can_edit(self) -> bool:
        return self.role in (Role.CAN_EDIT, Role.ADMIN)

    @property
    def is_admin(self) -> bool:
        return self.role == Role.ADMIN

    @property
    def role_label(self) -> str:
        return ROLE_LABELS.get(self.role, self.role.value)

    @property
    def can_manage_attendance_checks(self) -> bool:
        return self.can_edit

    def can_access_facility(self, target_facility_id: UUID) -> bool:
        """指定した施設にアクセス可能かを判定する（法人統括管理者は全園可、一般は自園のみ）。"""
        if self.is_corporate_admin:
            return True
        return self.facility_id == target_facility_id


@dataclass(frozen=True, slots=True)
class StaffSessionSubject:
    user_id: UUID
    display_name: str
    role: Role
    can_manage_child_records: bool = False
    organization_id: UUID = DEFAULT_ORGANIZATION_ID
    facility_id: UUID = DEFAULT_FACILITY_ID
    is_corporate_admin: bool = False


class StaffAuthBackend(Protocol):
    @property
    def mode(self) -> Literal["mock", "local_password", "external", "disabled"]: ...

    def resolve_principal(self, connection: HTTPConnection) -> StaffUser | None: ...

    def establish_session(
        self, response: Response, subject: StaffSessionSubject
    ) -> None: ...

    def clear_session(
        self,
        response: Response,
        connection: HTTPConnection | None = None,
    ) -> None: ...


class ParentPortalAuthBackend(Protocol):
    @property
    def mode(self) -> Literal["mock", "local_password", "external", "disabled"]: ...

    def get_parent_account_id(self, request: Request) -> Optional[int]: ...

    def set_parent_session(
        self, response: Response, parent_account_id: int
    ) -> None: ...

    def clear_parent_session(
        self,
        response: Response,
        connection: HTTPConnection | None = None,
    ) -> None: ...


class MockStaffAuthBackend:
    mode: Literal["mock"] = "mock"

    def resolve_principal(self, connection: HTTPConnection) -> StaffUser | None:
        if not mock_auth_enabled():
            return None
        raw_user_id = connection.cookies.get(MOCK_CALENDAR_USER_COOKIE)
        try:
            user_id = UUID(str(raw_user_id)) if raw_user_id else None
        except (TypeError, ValueError):
            return None
        if user_id is None:
            return None

        valid_roles = {item.value for item in Role}
        raw_role = connection.cookies.get(MOCK_ROLE_COOKIE)
        if raw_role not in valid_roles:
            return None
        role = Role(raw_role)
        if os.getenv("HOIKUICT_ENABLE_MOCK_ROLE_OVERRIDE") == "1":
            as_param = connection.query_params.get("as")
            if as_param in valid_roles:
                role = Role(as_param)

        raw_name = connection.cookies.get(MOCK_STAFF_NAME_COOKIE)
        name = unquote(raw_name) if raw_name else "モック職員"
        can_manage_child_records = (
            connection.cookies.get(MOCK_CHILD_RECORDS_PERMISSION_COOKIE) == "1"
        )
        return StaffUser(
            role=role,
            name=name,
            user_id=user_id,
            can_manage_child_records=can_manage_child_records,
        )

    def establish_session(
        self, response: Response, subject: StaffSessionSubject
    ) -> None:
        kwargs = _auth_cookie_kwargs()
        response.set_cookie(
            MOCK_ROLE_COOKIE, subject.role.value, max_age=60 * 60 * 24, **kwargs
        )
        response.set_cookie(
            MOCK_STAFF_NAME_COOKIE,
            quote(subject.display_name, safe=""),
            max_age=60 * 60 * 24,
            **kwargs,
        )
        response.set_cookie(
            MOCK_CHILD_RECORDS_PERMISSION_COOKIE,
            "1"
            if subject.can_manage_child_records or subject.role == Role.ADMIN
            else "0",
            max_age=60 * 60 * 24,
            **kwargs,
        )
        response.set_cookie(
            MOCK_CALENDAR_USER_COOKIE,
            str(subject.user_id),
            max_age=60 * 60 * 24,
            **kwargs,
        )
        rotate_csrf_token(response)

    def clear_session(
        self,
        response: Response,
        connection: HTTPConnection | None = None,
    ) -> None:
        for cookie_name in (
            MOCK_ROLE_COOKIE,
            MOCK_STAFF_NAME_COOKIE,
            MOCK_CHILD_RECORDS_PERMISSION_COOKIE,
            MOCK_CALENDAR_USER_COOKIE,
        ):
            response.delete_cookie(cookie_name, path="/")
        rotate_csrf_token(response)


class LocalPasswordStaffAuthBackend:
    mode: Literal["local_password"] = "local_password"

    @property
    def cookie_name(self) -> str:
        return (
            PRODUCTION_STAFF_SESSION_COOKIE
            if secure_cookie_enabled()
            else LOCAL_STAFF_SESSION_COOKIE
        )

    def resolve_principal(self, connection: HTTPConnection) -> StaffUser | None:
        raw_token = connection.cookies.get(self.cookie_name)
        if not raw_token:
            return None
        from sqlmodel import Session

        import database
        from local_auth import resolve_staff_session

        with Session(database.engine) as session:
            user = resolve_staff_session(session, raw_token)
            if user is None:
                return None
            try:
                role = Role(user.staff_role)
            except ValueError:
                role = Role.CAN_EDIT
            return StaffUser(
                role=role,
                name=user.display_name,
                user_id=user.id,
                can_manage_child_records=user.can_manage_child_records_effective,
            )

    def establish_session(
        self, response: Response, subject: StaffSessionSubject
    ) -> None:
        raise RuntimeError("local password sessionには認証済みopaque tokenが必要です")

    def set_session_token(
        self, response: Response, raw_token: str, *, max_age: int
    ) -> None:
        response.set_cookie(
            self.cookie_name,
            raw_token,
            max_age=max_age,
            **_auth_cookie_kwargs(),
        )
        rotate_csrf_token(response)

    def clear_session(
        self,
        response: Response,
        connection: HTTPConnection | None = None,
    ) -> None:
        if connection is not None:
            raw_token = connection.cookies.get(self.cookie_name)
            if raw_token:
                from sqlmodel import Session

                import database
                from local_auth import revoke_session_token

                with Session(database.engine) as session:
                    revoke_session_token(session, raw_token)
        response.delete_cookie(
            self.cookie_name,
            path="/",
            secure=secure_cookie_enabled(),
            httponly=True,
            samesite="lax",
        )
        rotate_csrf_token(response)


class DisabledStaffAuthBackend:
    mode: Literal["disabled"] = "disabled"

    def resolve_principal(self, connection: HTTPConnection) -> StaffUser | None:
        return None

    def establish_session(
        self, response: Response, subject: StaffSessionSubject
    ) -> None:
        raise RuntimeError("職員認証は無効です")

    def clear_session(
        self,
        response: Response,
        connection: HTTPConnection | None = None,
    ) -> None:
        return None


class MockParentPortalAuthBackend:
    mode: Literal["mock"] = "mock"

    def get_parent_account_id(self, request: Request) -> Optional[int]:
        if not mock_auth_enabled():
            return None
        raw_id = request.cookies.get(MOCK_PARENT_ACCOUNT_COOKIE)
        if not raw_id:
            return None
        try:
            return int(raw_id)
        except (TypeError, ValueError):
            return None

    def set_parent_session(self, response: Response, parent_account_id: int) -> None:
        response.set_cookie(
            MOCK_PARENT_ACCOUNT_COOKIE,
            str(parent_account_id),
            max_age=60 * 60 * 24,
            **_auth_cookie_kwargs(),
        )
        rotate_csrf_token(response)

    def clear_parent_session(
        self,
        response: Response,
        connection: HTTPConnection | None = None,
    ) -> None:
        del connection
        response.delete_cookie(MOCK_PARENT_ACCOUNT_COOKIE, path="/")
        rotate_csrf_token(response)


class LocalPasswordParentPortalAuthBackend:
    mode: Literal["local_password"] = "local_password"

    @property
    def cookie_name(self) -> str:
        return (
            PRODUCTION_PARENT_SESSION_COOKIE
            if secure_cookie_enabled()
            else LOCAL_PARENT_SESSION_COOKIE
        )

    def get_parent_account_id(self, request: Request) -> Optional[int]:
        raw_token = request.cookies.get(self.cookie_name)
        if not raw_token:
            return None
        from sqlmodel import Session

        import database
        from parent_auth import resolve_parent_session

        with Session(database.engine) as session:
            account = resolve_parent_session(session, raw_token)
            return account.id if account else None

    def set_parent_session(self, response: Response, parent_account_id: int) -> None:
        raise RuntimeError("local password sessionには認証済みopaque tokenが必要です")

    def set_session_token(self, response: Response, raw_token: str) -> None:
        response.set_cookie(
            self.cookie_name,
            raw_token,
            max_age=7 * 24 * 60 * 60,
            **_auth_cookie_kwargs(),
        )
        rotate_csrf_token(response)

    def clear_parent_session(
        self,
        response: Response,
        connection: HTTPConnection | None = None,
    ) -> None:
        if connection is not None:
            raw_token = connection.cookies.get(self.cookie_name)
            if raw_token:
                from sqlmodel import Session

                import database
                from parent_auth import revoke_parent_session_token

                with Session(database.engine) as session:
                    revoke_parent_session_token(session, raw_token)
        response.delete_cookie(
            self.cookie_name,
            path="/",
            secure=secure_cookie_enabled(),
            httponly=True,
            samesite="lax",
        )
        rotate_csrf_token(response)


class DisabledParentPortalAuthBackend:
    mode: Literal["disabled"] = "disabled"

    def get_parent_account_id(self, request: Request) -> Optional[int]:
        return None

    def set_parent_session(self, response: Response, parent_account_id: int) -> None:
        raise RuntimeError("保護者認証は無効です")

    def clear_parent_session(
        self, response: Response, connection: HTTPConnection | None = None
    ) -> None:
        return None


_staff_auth_backend: StaffAuthBackend = MockStaffAuthBackend()
_parent_portal_auth_backend: ParentPortalAuthBackend = MockParentPortalAuthBackend()


def configure_staff_auth_backend(backend: StaffAuthBackend) -> None:
    global _staff_auth_backend
    _staff_auth_backend = backend


def configure_parent_portal_auth_backend(backend: ParentPortalAuthBackend) -> None:
    global _parent_portal_auth_backend
    _parent_portal_auth_backend = backend


def reset_auth_backends() -> None:
    configure_staff_auth_backend(MockStaffAuthBackend())
    configure_parent_portal_auth_backend(MockParentPortalAuthBackend())


def configure_auth_backends_from_environment() -> None:
    mode = staff_auth_mode()
    if mode == "mock":
        configure_staff_auth_backend(MockStaffAuthBackend())
    elif mode == "local_password":
        configure_staff_auth_backend(LocalPasswordStaffAuthBackend())
    else:
        configure_staff_auth_backend(DisabledStaffAuthBackend())
    parent_mode = parent_auth_mode()
    if parent_mode == "mock":
        configure_parent_portal_auth_backend(MockParentPortalAuthBackend())
    elif parent_mode == "local_password":
        configure_parent_portal_auth_backend(LocalPasswordParentPortalAuthBackend())
    else:
        configure_parent_portal_auth_backend(DisabledParentPortalAuthBackend())


def staff_auth_is_mock() -> bool:
    return getattr(_staff_auth_backend, "mode", None) == "mock"


def staff_auth_is_local_password() -> bool:
    return getattr(_staff_auth_backend, "mode", None) == "local_password"


def parent_auth_is_mock() -> bool:
    return getattr(_parent_portal_auth_backend, "mode", None) == "mock"


def parent_auth_is_local_password() -> bool:
    return getattr(_parent_portal_auth_backend, "mode", None) == "local_password"


def require_mock_staff_auth() -> None:
    if not mock_auth_enabled() or not staff_auth_is_mock():
        raise HTTPException(status_code=404, detail="Not Found")


def require_local_staff_auth() -> None:
    if not staff_auth_is_local_password():
        raise HTTPException(status_code=404, detail="Not Found")


def require_mock_parent_auth() -> None:
    if not mock_auth_enabled() or not parent_auth_is_mock():
        raise HTTPException(status_code=404, detail="Not Found")


def require_local_parent_auth() -> None:
    if not parent_auth_is_local_password():
        raise HTTPException(status_code=404, detail="Not Found")


async def staff_auth_http_exception_handler(
    request: Request,
    exc: StarletteHTTPException,
):
    accepts_html = "text/html" in request.headers.get("accept", "").lower()
    if (
        exc.status_code == 401
        and request.method.upper() == "GET"
        and accepts_html
        and request.url.path.startswith("/parent-portal/")
        and request.url.path != "/parent-portal/login"
        and parent_auth_is_local_password()
    ):
        original_path = request.url.path
        if request.url.query:
            original_path = f"{original_path}?{request.url.query}"
        query = urlencode({"redirect": original_path})
        return RedirectResponse(url=f"/parent-portal/login?{query}", status_code=303)
    login_available = staff_auth_is_local_password() or (
        staff_auth_is_mock() and mock_auth_enabled()
    )
    if (
        exc.status_code == 401
        and request.method.upper() == "GET"
        and accepts_html
        and request.url.path != "/staff/login"
        and login_available
    ):
        original_path = request.url.path
        if request.url.query:
            original_path = f"{original_path}?{request.url.query}"
        query = urlencode({"redirect": original_path})
        return RedirectResponse(url=f"/staff/login?{query}", status_code=303)
    if (
        accepts_html
        and exc.status_code in {400, 403, 404, 409, 410}
        and not request.url.path.startswith("/api/")
    ):
        from template_utils import create_templates

        response = create_templates().TemplateResponse(
            request,
            "errors/request.html",
            {
                "message": str(exc.detail),
                "parent_portal_mode": request.url.path.startswith("/parent-portal/"),
                "return_url": "/parent-portal/"
                if request.url.path.startswith("/parent-portal/")
                else "/",
            },
            status_code=exc.status_code,
        )
        response.headers["Cache-Control"] = "no-store"
        return response
    return await http_exception_handler(request, exc)


def resolve_staff_principal(connection: HTTPConnection) -> StaffUser | None:
    principal = _staff_auth_backend.resolve_principal(connection)
    if principal is not None:
        from security.tenant import set_tenant_context

        set_tenant_context(principal.organization_id, principal.facility_id)
    return principal


def get_optional_current_staff_user(request: Request) -> StaffUser | None:
    return resolve_staff_principal(request)


def get_current_staff_user(request: Request) -> StaffUser:
    principal = resolve_staff_principal(request)
    if principal is None:
        raise HTTPException(status_code=401, detail="職員ログインが必要です")
    return principal


def get_current_parent_account_id(request: Request) -> Optional[int]:
    return _parent_portal_auth_backend.get_parent_account_id(request)


def set_parent_account_cookie(response: Response, parent_account_id: int) -> None:
    _parent_portal_auth_backend.set_parent_session(response, parent_account_id)


def set_local_parent_session_cookie(response: Response, raw_token: str) -> None:
    if not isinstance(
        _parent_portal_auth_backend, LocalPasswordParentPortalAuthBackend
    ):
        raise RuntimeError("local password保護者認証が有効ではありません")
    _parent_portal_auth_backend.set_session_token(response, raw_token)


def clear_parent_account_cookie(
    response: Response,
    connection: HTTPConnection | None = None,
) -> None:
    try:
        _parent_portal_auth_backend.clear_parent_session(response, connection)
    except TypeError:
        _parent_portal_auth_backend.clear_parent_session(response)


def get_current_staff_user_id(request: Request) -> Optional[UUID]:
    principal = resolve_staff_principal(request)
    return principal.user_id if principal else None


def get_current_staff_user_record(request: Request, session):
    from models import User

    staff_user_id = get_current_staff_user_id(request)
    if staff_user_id is None:
        return None
    user = session.get(User, staff_user_id)
    if user is None or not user.is_active:
        return None
    return user


def set_calendar_user_cookie(response: Response, user_id: str) -> None:
    response.set_cookie(
        MOCK_CALENDAR_USER_COOKIE,
        user_id,
        max_age=60 * 60 * 24,
        **_auth_cookie_kwargs(),
    )


def clear_calendar_user_cookie(response: Response) -> None:
    response.delete_cookie(MOCK_CALENDAR_USER_COOKIE, path="/")


def set_staff_cookies(
    response: Response,
    *,
    role: Role,
    name: str,
    user_id: str,
    can_manage_child_records: bool = False,
) -> None:
    _staff_auth_backend.establish_session(
        response,
        StaffSessionSubject(
            user_id=UUID(str(user_id)),
            display_name=name,
            role=role,
            can_manage_child_records=can_manage_child_records,
        ),
    )


def set_local_staff_session_cookie(
    response: Response, raw_token: str, *, max_age: int
) -> None:
    if not isinstance(_staff_auth_backend, LocalPasswordStaffAuthBackend):
        raise RuntimeError("local password職員認証が有効ではありません")
    _staff_auth_backend.set_session_token(response, raw_token, max_age=max_age)


def clear_staff_cookies(
    response: Response,
    connection: HTTPConnection | None = None,
) -> None:
    if connection is None:
        _staff_auth_backend.clear_session(response)
        return
    try:
        _staff_auth_backend.clear_session(response, connection)
    except TypeError:
        # Preserve compatibility with existing external adapters that implement
        # the original one-argument clear_session contract.
        _staff_auth_backend.clear_session(response)


MockUser = StaffUser
get_mock_current_user = get_current_staff_user
get_mock_parent_account_id = get_current_parent_account_id
set_mock_parent_cookie = set_parent_account_cookie
clear_mock_parent_cookie = clear_parent_account_cookie

CurrentUser = Annotated[StaffUser, Depends(get_current_staff_user)]


def require_can_edit(user: CurrentUser) -> None:
    if not user.can_edit:
        raise HTTPException(status_code=403, detail="編集権限がありません")


def require_admin(user: CurrentUser) -> None:
    if not user.is_admin:
        raise HTTPException(status_code=403, detail="管理者権限が必要です")


def require_child_record_manager(user: CurrentUser) -> None:
    if not user.can_manage_child_records:
        raise HTTPException(status_code=403, detail="園児台帳管理権限が必要です")


def require_attendance_check_editor(user: CurrentUser) -> None:
    if not user.can_manage_attendance_checks:
        raise HTTPException(
            status_code=403, detail="出欠確認を更新できる権限がありません"
        )


def check_facility_access(user: StaffUser, target_facility_id: UUID) -> None:
    """指定された施設へのアクセス権限を検証する。権限がない場合は 403 Forbidden を送出する。"""
    if not user.can_access_facility(target_facility_id):
        raise HTTPException(
            status_code=403,
            detail=f"指定された施設（ID: {target_facility_id}）へのアクセス権限がありません",
        )
