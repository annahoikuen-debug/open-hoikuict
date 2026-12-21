import os
import unittest
from pathlib import Path
from unittest.mock import patch
from uuid import UUID

from fastapi import Depends, FastAPI, File, Request, Response, UploadFile, WebSocket
from fastapi.testclient import TestClient
from starlette.exceptions import HTTPException as StarletteHTTPException
from uvicorn.middleware.proxy_headers import ProxyHeadersMiddleware

import routers.staff_auth as staff_auth_module
from auth import (
    Role,
    StaffSessionSubject,
    StaffUser,
    configure_staff_auth_backend,
    get_current_staff_user,
    get_optional_current_staff_user,
    reset_auth_backends,
    staff_auth_http_exception_handler,
)
from csrf import CSRF_COOKIE_NAME, CsrfTokenMiddleware, verify_csrf
from kiosk_security import KIOSK_DEVICE_COOKIE, kiosk_device_cookie_is_valid
from routers.guardian import router as guardian_router
from security_config import (
    csrf_enforced,
    parent_push_transport,
    secure_cookie_enabled,
    validate_runtime_security,
    websocket_runtime_available,
)
from testing_helpers import authenticate_mock_staff, configure_test_environment


class SecurityControlTests(unittest.TestCase):
    def setUp(self):
        configure_test_environment()

    @staticmethod
    def _valid_production_settings() -> dict[str, str]:
        return {
            "HOIKUICT_ENV": "production",
            "HOIKUICT_SECRET_KEY": "s" * 40,
            "HOIKUICT_ENCRYPTION_KEY": "e" * 40,
            "HOIKUICT_STAFF_AUTH_MODE": "local_password",
            "HOIKUICT_PARENT_AUTH_MODE": "local_password",
            "HOIKUICT_LOGIN_THROTTLE_HMAC_KEY": "t" * 40,
            "HOIKUICT_PASSWORD_BLOCKLIST_PATH": "password-blocklist.txt",
            "HOIKUICT_PARENT_MAIL_TRANSPORT": "smtp",
            "HOIKUICT_PARENT_REGISTRATION_BASE_URL": "https://parents.example.jp",
            "HOIKUICT_SMTP_HOST": "mail.example.local",
            "HOIKUICT_SMTP_PORT": "587",
            "HOIKUICT_SMTP_STARTTLS": "1",
            "HOIKUICT_PARENT_MAIL_FROM": "noreply@example.jp",
            "FORWARDED_ALLOW_IPS": "172.18.0.0/16",
        }

    def test_staff_cookie_is_required_for_protected_dependency(self):
        app = FastAPI()

        @app.get("/optional")
        def optional(current_user=Depends(get_optional_current_staff_user)):
            return {"authenticated": current_user is not None}

        @app.get("/protected")
        def protected(current_user=Depends(get_current_staff_user)):
            return {"role": current_user.role.value}

        with TestClient(app) as client:
            self.assertEqual(client.get("/optional").json(), {"authenticated": False})
            self.assertEqual(client.get("/protected").status_code, 401)
            authenticate_mock_staff(client)
            self.assertEqual(client.get("/protected").status_code, 200)
            with patch.dict(os.environ, {"HOIKUICT_ENABLE_MOCK_AUTH": "0"}):
                self.assertEqual(client.get("/protected").status_code, 401)

    def test_unauthenticated_browser_get_redirects_to_mock_login(self):
        app = FastAPI()
        app.add_exception_handler(
            StarletteHTTPException, staff_auth_http_exception_handler
        )

        @app.get("/protected")
        def protected(current_user=Depends(get_current_staff_user)):
            return {"role": current_user.role.value}

        with TestClient(app) as client:
            browser_response = client.get(
                "/protected?page=2",
                headers={"Accept": "text/html"},
                follow_redirects=False,
            )
            self.assertEqual(browser_response.status_code, 303)
            self.assertEqual(
                browser_response.headers["location"],
                "/staff/login?redirect=%2Fprotected%3Fpage%3D2",
            )
            api_response = client.get(
                "/protected", headers={"Accept": "application/json"}
            )
            self.assertEqual(api_response.status_code, 401)
            with patch.dict(os.environ, {"HOIKUICT_ENABLE_MOCK_AUTH": "0"}):
                disabled_response = client.get(
                    "/protected",
                    headers={"Accept": "text/html"},
                    follow_redirects=False,
                )
                self.assertEqual(disabled_response.status_code, 401)

    def test_csrf_first_get_token_can_be_used_immediately(self):
        app = FastAPI(dependencies=[Depends(verify_csrf)])
        app.add_middleware(CsrfTokenMiddleware)

        @app.get("/form")
        def form(request: Request):
            return {"token": request.state.csrf_token}

        @app.post("/save")
        def save():
            return {"saved": True}

        @app.post("/upload")
        async def upload(file: UploadFile = File(...)):
            return {"size": len(await file.read())}

        with patch.dict(
            os.environ,
            {"HOIKUICT_CSRF_ENFORCE": "1", "HOIKUICT_SECRET_KEY": "s" * 40},
        ):
            with TestClient(app) as client:
                first = client.get("/form")
                token = first.json()["token"]
                self.assertEqual(client.cookies.get(CSRF_COOKIE_NAME), token)
                accepted = client.post("/save", headers={"X-CSRF-Token": token})
                self.assertEqual(accepted.status_code, 200)
                uploaded = client.post(
                    "/upload",
                    data={"csrf_token": token},
                    files={"file": ("sample.txt", b"sample", "text/plain")},
                )
                self.assertEqual(uploaded.status_code, 200)
                self.assertEqual(uploaded.json(), {"size": 6})
            with TestClient(app) as client:
                self.assertEqual(client.post("/save").status_code, 403)

    def test_app_level_csrf_dependency_skips_websockets(self):
        app = FastAPI(dependencies=[Depends(verify_csrf)])

        @app.websocket("/ws")
        async def websocket_endpoint(websocket: WebSocket):
            await websocket.accept()
            await websocket.send_text("connected")
            await websocket.close()

        with TestClient(app) as client:
            with client.websocket_connect("/ws") as websocket:
                self.assertEqual(websocket.receive_text(), "connected")

    def test_production_configuration_fails_closed(self):
        with patch.dict(os.environ, {"HOIKUICT_ENV": "production"}, clear=True):
            with self.assertRaisesRegex(RuntimeError, "productionセキュリティ設定"):
                validate_runtime_security()

    def test_production_uses_safe_defaults_for_cookie_and_csrf(self):
        settings = self._valid_production_settings()
        with (
            patch.dict(os.environ, settings, clear=True),
            patch(
                "security_config.os.path.isfile",
                return_value=True,
            ),
        ):
            self.assertTrue(secure_cookie_enabled())
            self.assertTrue(csrf_enforced())
            validate_runtime_security()

    def test_production_requires_explicit_trusted_proxy_networks(self):
        settings = self._valid_production_settings()
        settings.pop("FORWARDED_ALLOW_IPS")
        with (
            patch.dict(os.environ, settings, clear=True),
            patch(
                "security_config.os.path.isfile",
                return_value=True,
            ),
        ):
            with self.assertRaisesRegex(RuntimeError, "FORWARDED_ALLOW_IPS"):
                validate_runtime_security()

    def test_production_rejects_unbounded_or_invalid_trusted_proxies(self):
        for value in ("*", "reverse-proxy"):
            with self.subTest(value=value):
                settings = {
                    **self._valid_production_settings(),
                    "FORWARDED_ALLOW_IPS": value,
                }
                with (
                    patch.dict(os.environ, settings, clear=True),
                    patch(
                        "security_config.os.path.isfile",
                        return_value=True,
                    ),
                ):
                    with self.assertRaisesRegex(RuntimeError, "FORWARDED_ALLOW_IPS"):
                        validate_runtime_security()

    def test_proxy_headers_only_replace_client_ip_for_trusted_proxy(self):
        app = FastAPI()

        @app.get("/client-ip")
        def client_ip(request: Request):
            return {"host": request.client.host}

        wrapped_app = ProxyHeadersMiddleware(app, trusted_hosts=["10.0.0.0/8"])
        forwarded_headers = {"X-Forwarded-For": "198.51.100.24"}
        with TestClient(wrapped_app, client=("10.1.2.3", 50000)) as trusted_client:
            self.assertEqual(
                trusted_client.get("/client-ip", headers=forwarded_headers).json(),
                {"host": "198.51.100.24"},
            )
        with TestClient(wrapped_app, client=("203.0.113.8", 50000)) as untrusted_client:
            self.assertEqual(
                untrusted_client.get("/client-ip", headers=forwarded_headers).json(),
                {"host": "203.0.113.8"},
            )

    def test_container_startup_enables_trusted_proxy_headers(self):
        repository = Path(__file__).resolve().parent.parent.parent
        dockerfile = (repository / "Dockerfile").read_text(encoding="utf-8")
        compose = (repository / "deploy" / "dockge" / "compose.yaml").read_text(
            encoding="utf-8"
        )

        self.assertIn('"--proxy-headers"', dockerfile)
        self.assertIn("FORWARDED_ALLOW_IPS:", compose)

    def test_production_rejects_explicitly_disabled_cookie_or_csrf(self):
        settings = {
            "HOIKUICT_ENV": "production",
            "HOIKUICT_SECRET_KEY": "s" * 40,
            "HOIKUICT_ENCRYPTION_KEY": "e" * 40,
            "HOIKUICT_COOKIE_SECURE": "0",
            "HOIKUICT_CSRF_ENFORCE": "0",
        }
        with patch.dict(os.environ, settings, clear=True):
            with self.assertRaisesRegex(RuntimeError, "HOIKUICT_COOKIE_SECURE=1"):
                validate_runtime_security()

    def test_production_rejects_placeholder_secrets_from_example_files(self):
        """.env*.example の仮の値のままでは、32文字以上でも本番起動できない（REL03）。"""
        cases = (
            ("HOIKUICT_SECRET_KEY", "replace-with-random-secret-key-at-least-32-bytes"),
            ("HOIKUICT_SECRET_KEY", "replace-with-32-plus-char-random-secret"),
            (
                "HOIKUICT_LOGIN_THROTTLE_HMAC_KEY",
                "replace-with-32-plus-byte-random-hmac-key",
            ),
            (
                "HOIKUICT_LOGIN_THROTTLE_HMAC_KEY",
                "replace-with-random-hmac-key-at-least-32-bytes",
            ),
            ("HOIKUICT_LOGIN_THROTTLE_HMAC_KEY", "32バイト以上の固定値へ変更"),
            (
                "HOIKUICT_LOGIN_THROTTLE_HMAC_KEY",
                "<random-fixed-value-2-with-padding-xx>",
            ),
            (
                "HOIKUICT_ENCRYPTION_KEY",
                "replace-with-random-encryption-key-at-least-32-bytes",
            ),
            ("HOIKUICT_METRICS_TOKEN", "replace-with-metrics-token"),
        )
        for name, value in cases:
            with self.subTest(name=name, value=value):
                settings = {**self._valid_production_settings(), name: value}
                with (
                    patch.dict(os.environ, settings, clear=True),
                    patch("security_config.os.path.isfile", return_value=True),
                ):
                    with self.assertRaisesRegex(
                        RuntimeError, f"{name} が設定サンプルの仮の値"
                    ):
                        validate_runtime_security()

    def test_production_rejects_placeholder_kiosk_token_only_in_token_mode(self):
        base = {
            **self._valid_production_settings(),
            "HOIKUICT_KIOSK_TOKEN": "replace-with-kiosk-token",
        }
        token_mode = {**base, "HOIKUICT_KIOSK_ACCESS_MODE": "token"}
        with (
            patch.dict(os.environ, token_mode, clear=True),
            patch("security_config.os.path.isfile", return_value=True),
        ):
            with self.assertRaisesRegex(
                RuntimeError, "HOIKUICT_KIOSK_TOKEN が設定サンプルの仮の値"
            ):
                validate_runtime_security()
        # token モードでなければ（トークンを使わないので）この値では止めない
        disabled_mode = {**base, "HOIKUICT_KIOSK_ACCESS_MODE": "disabled"}
        with (
            patch.dict(os.environ, disabled_mode, clear=True),
            patch("security_config.os.path.isfile", return_value=True),
        ):
            validate_runtime_security()

    def test_production_accepts_random_looking_secrets(self):
        settings = {
            **self._valid_production_settings(),
            "HOIKUICT_SECRET_KEY": "Zq8r-Xw2mT7vLp0aN4cB9dEfGhJkYuIo5sQe3",
            "HOIKUICT_LOGIN_THROTTLE_HMAC_KEY": "Hn6-Vb1xC8zM4kPq2wRt7yUiOa9sDfGj0eL",
            "HOIKUICT_ENCRYPTION_KEY": "Mk3-Ju7yHn5tGb1vFr9cDx2sEw4aQz8pLo6",
            "HOIKUICT_METRICS_TOKEN": "Pl0-Ok9iJm8uNh7yBg6tVf5rCd4eXs3wZa2",
        }
        with (
            patch.dict(os.environ, settings, clear=True),
            patch("security_config.os.path.isfile", return_value=True),
        ):
            validate_runtime_security()

    def test_placeholder_secrets_are_not_checked_outside_production(self):
        settings = {
            "HOIKUICT_ENV": "development",
            "HOIKUICT_SECRET_KEY": "replace-with-random-secret-key-at-least-32-bytes",
        }
        with patch.dict(os.environ, settings, clear=True):
            validate_runtime_security()

    def test_parent_push_transport_defaults_to_capture_outside_production(self):
        with patch.dict(os.environ, {"HOIKUICT_ENV": "development"}, clear=True):
            self.assertEqual(parent_push_transport(), "capture")

    def test_production_rejects_capture_and_unconfigured_webpush(self):
        for transport in ("capture", "webpush"):
            with self.subTest(transport=transport):
                settings = {
                    "HOIKUICT_ENV": "production",
                    "HOIKUICT_SECRET_KEY": "s" * 40,
                    "HOIKUICT_ENCRYPTION_KEY": "e" * 40,
                    "HOIKUICT_PUSH_TRANSPORT": transport,
                }
                with patch.dict(os.environ, settings, clear=True):
                    with self.assertRaisesRegex(
                        RuntimeError,
                        "capture"
                        if transport == "capture"
                        else "HOIKUICT_PUSH_VAPID_PUBLIC_KEY",
                    ):
                        validate_runtime_security()

    def test_unknown_parent_push_transport_is_rejected(self):
        settings = {
            "HOIKUICT_ENV": "development",
            "HOIKUICT_PUSH_TRANSPORT": "unknown",
        }
        with patch.dict(os.environ, settings, clear=True):
            with self.assertRaisesRegex(RuntimeError, "disabled / capture / webpush"):
                validate_runtime_security()

    def test_development_webpush_requires_vapid_and_public_origin(self):
        with patch.dict(
            os.environ,
            {
                "HOIKUICT_ENV": "development",
                "HOIKUICT_PUSH_TRANSPORT": "webpush",
            },
            clear=True,
        ):
            with self.assertRaisesRegex(RuntimeError, "HOIKUICT_PUSH_VAPID_PUBLIC_KEY"):
                validate_runtime_security()

    def test_development_webpush_accepts_https_or_localhost_origin(self):
        base_settings = {
            "HOIKUICT_ENV": "development",
            "HOIKUICT_PUSH_TRANSPORT": "webpush",
            "HOIKUICT_PUSH_VAPID_PUBLIC_KEY": "public-key",
            "HOIKUICT_PUSH_VAPID_PRIVATE_KEY": "private-key",
            "HOIKUICT_PUSH_VAPID_SUBJECT": "mailto:developer@example.com",
        }
        for origin in ("https://push-dev.example.com", "http://localhost:8000"):
            with self.subTest(origin=origin):
                with patch.dict(
                    os.environ,
                    {**base_settings, "HOIKUICT_PUBLIC_ORIGIN": origin},
                    clear=True,
                ):
                    validate_runtime_security()

    def test_development_webpush_rejects_unsafe_origin_and_subject(self):
        settings = {
            "HOIKUICT_ENV": "development",
            "HOIKUICT_PUSH_TRANSPORT": "webpush",
            "HOIKUICT_PUSH_VAPID_PUBLIC_KEY": "public-key",
            "HOIKUICT_PUSH_VAPID_PRIVATE_KEY": "private-key",
            "HOIKUICT_PUSH_VAPID_SUBJECT": "developer@example.com",
            "HOIKUICT_PUBLIC_ORIGIN": "http://push-dev.example.com",
        }
        with patch.dict(os.environ, settings, clear=True):
            with self.assertRaisesRegex(RuntimeError, "VAPID_SUBJECT"):
                validate_runtime_security()

        settings["HOIKUICT_PUSH_VAPID_SUBJECT"] = "mailto:developer@example.com"
        with patch.dict(os.environ, settings, clear=True):
            with self.assertRaisesRegex(RuntimeError, "HTTPS origin"):
                validate_runtime_security()

    def test_missing_websocket_driver_fails_at_startup(self):
        with patch("security_config.find_spec", return_value=None):
            self.assertFalse(websocket_runtime_available())
            with self.assertRaisesRegex(RuntimeError, "WebSocketドライバー"):
                validate_runtime_security()

    def test_kiosk_activation_uses_post_body_and_signed_device_cookie(self):
        app = FastAPI(dependencies=[Depends(verify_csrf)])
        app.add_middleware(CsrfTokenMiddleware)
        app.include_router(guardian_router)
        settings = {
            "HOIKUICT_ENV": "development",
            "HOIKUICT_KIOSK_ACCESS_MODE": "token",
            "HOIKUICT_KIOSK_TOKEN": "device-secret",
            "HOIKUICT_SECRET_KEY": "k" * 40,
            "HOIKUICT_CSRF_ENFORCE": "1",
        }
        with patch.dict(os.environ, settings):
            with TestClient(app) as client:
                initial = client.get("/guardian/activate")
                self.assertEqual(initial.status_code, 200)
                csrf_token = client.cookies.get(CSRF_COOKIE_NAME)
                activated = client.post(
                    "/guardian/activate",
                    data={"kiosk_token": "device-secret", "csrf_token": csrf_token},
                    follow_redirects=False,
                )
                self.assertEqual(activated.status_code, 303)
                device_cookie = client.cookies.get(KIOSK_DEVICE_COOKIE)
                self.assertTrue(kiosk_device_cookie_is_valid(device_cookie))
                with patch.dict(os.environ, {"HOIKUICT_KIOSK_TOKEN": "rotated"}):
                    self.assertFalse(kiosk_device_cookie_is_valid(device_cookie))

    def test_disabled_kiosk_hides_activation_route(self):
        app = FastAPI()
        app.include_router(guardian_router)
        with patch.dict(
            os.environ,
            {"HOIKUICT_ENV": "development", "HOIKUICT_KIOSK_ACCESS_MODE": "disabled"},
        ):
            with TestClient(app) as client:
                self.assertEqual(client.get("/guardian/activate").status_code, 404)
                self.assertEqual(client.get("/guardian/").status_code, 404)

    def test_external_backend_controls_session_and_hides_mock_login(self):
        class ExternalBackend:
            mode = "external"
            cookie_name = "external_staff_session"

            def resolve_principal(self, connection):
                if connection.cookies.get(self.cookie_name) != "active":
                    return None
                return StaffUser(
                    role=Role.ADMIN,
                    name="外部認証職員",
                    user_id=UUID("00000000-0000-0000-0000-000000000099"),
                )

            def establish_session(self, response, subject):
                del subject
                response.set_cookie(self.cookie_name, "active", httponly=True)

            def clear_session(self, response):
                response.delete_cookie(self.cookie_name)

        backend = ExternalBackend()
        configure_staff_auth_backend(backend)
        try:
            app = FastAPI()
            app.include_router(staff_auth_module.mock_login_router)

            @app.post("/session")
            def establish(response: Response):
                backend.establish_session(
                    response,
                    StaffSessionSubject(
                        user_id=UUID("00000000-0000-0000-0000-000000000099"),
                        display_name="外部認証職員",
                        role=Role.ADMIN,
                    ),
                )
                return {"ok": True}

            @app.delete("/session")
            def clear(response: Response):
                backend.clear_session(response)
                return {"ok": True}

            @app.get("/protected")
            def protected(current_user=Depends(get_current_staff_user)):
                return {"name": current_user.name}

            with TestClient(app) as client:
                self.assertEqual(client.get("/staff/login").status_code, 404)
                self.assertEqual(client.get("/protected").status_code, 401)
                self.assertEqual(client.post("/session").status_code, 200)
                self.assertEqual(
                    client.get("/protected").json()["name"], "外部認証職員"
                )
                self.assertEqual(client.delete("/session").status_code, 200)
                self.assertEqual(client.get("/protected").status_code, 401)
        finally:
            reset_auth_backends()


if __name__ == "__main__":
    unittest.main()
