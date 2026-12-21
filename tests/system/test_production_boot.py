"""本番起動スモークテスト (C71)。

``HOIKUICT_ENV=production`` の必須環境変数を揃えたうえで
``initialize_application()`` が例外なく完了し、``/health/live`` と
``/health/ready`` が応答することを検証する。

SEC01: 本番環境では API 設計図 (/docs, /redoc, /openapi.json)、
``/healthz`` の ``version`` 情報、``/manual-guide-preview`` が
非公開になることを検証する。
"""
from __future__ import annotations

import os
from pathlib import Path
from unittest.mock import patch


def _production_env(blocklist_path: str) -> dict[str, str]:
    return {
        "HOIKUICT_ENV": "production",
        "HOIKUICT_ENABLE_MOCK_AUTH": "0",
        "HOIKUICT_KIOSK_ACCESS_MODE": "disabled",
        "HOIKUICT_SECRET_KEY": "production-boot-test-secret-key-0123456789abcdef",
        "HOIKUICT_ENCRYPTION_KEY": "production-boot-test-encryption-key-0123456789ab",
        "HOIKUICT_LOGIN_THROTTLE_HMAC_KEY": "production-boot-test-throttle-hmac-key-0123456789",
        "HOIKUICT_STAFF_AUTH_MODE": "local_password",
        "HOIKUICT_PARENT_AUTH_MODE": "local_password",
        "HOIKUICT_PARENT_MAIL_TRANSPORT": "smtp",
        "HOIKUICT_PARENT_REGISTRATION_BASE_URL": "https://example.test",
        "HOIKUICT_SMTP_HOST": "smtp.example.test",
        "HOIKUICT_SMTP_PORT": "587",
        "HOIKUICT_PARENT_MAIL_FROM": "noreply@example.test",
        "HOIKUICT_SMTP_STARTTLS": "1",
        "HOIKUICT_PASSWORD_BLOCKLIST_PATH": blocklist_path,
        # マルチテナントマイグレーションを避け、単一 DB で起動する。
        "HOIKUICT_TENANT_DB_MODE": "single",
        "HOIKUICT_ALLOW_MULTIWORKER_RATE_LIMIT": "1",
        "FORWARDED_ALLOW_IPS": "127.0.0.1/32",
    }


def test_production_boot_and_health_endpoints(tmp_path: Path) -> None:
    blocklist = tmp_path / "password_blocklist.txt"
    blocklist.write_text("password\nqwerty\n", encoding="utf-8")

    from starlette.testclient import TestClient

    with patch.dict(os.environ, _production_env(str(blocklist)), clear=False):
        import main

        main.initialize_application()

        with TestClient(main.app) as client:
            live = client.get("/health/live")
            assert live.status_code == 200
            ready = client.get("/health/ready")
            assert ready.status_code == 200
            body = ready.json()
            assert "checks" in body
            assert "rust_core" in body["checks"]
            assert set(body["checks"]["rust_core"].keys()) == {"status", "hoikuict_core", "nushift_core"}


def test_production_hides_docs_openapi_version_and_manual_preview(tmp_path: Path) -> None:
    """本番環境 (SEC01) で公開情報が隠されること。

    - ``/docs`` ``/redoc`` ``/openapi.json`` → 404
    - ``/healthz`` レスポンスに ``version`` を含まない
    - ``/manual-guide-preview`` → 404 (非本番限定マウント)
    """
    blocklist = tmp_path / "password_blocklist.txt"
    blocklist.write_text("password\nqwerty\n", encoding="utf-8")

    import importlib

    import main

    from starlette.testclient import TestClient

    with patch.dict(os.environ, _production_env(str(blocklist)), clear=False):
        # main.py はモジュール読み込み時に is_production() を評価するため再読み込みする
        main = importlib.reload(main)
        main.initialize_application()

        with TestClient(main.app) as client:
            assert client.get("/docs").status_code == 404
            assert client.get("/redoc").status_code == 404
            assert client.get("/openapi.json").status_code == 404
            assert client.get("/manual-guide-preview/").status_code == 404

            healthz = client.get("/healthz")
            assert healthz.status_code == 200
            body = healthz.json()
            assert body["status"] == "ok"
            assert "version" not in body