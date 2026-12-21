"""C10: 未処理例外時のグローバルエラーハンドラ検証。

- HTTP 500 が返ること
- レスポンスに UUID 形式の error_id が含まれること
- スタックトレース文字列がレスポンスに漏洩しないこと
"""

from __future__ import annotations

import re
import uuid

from fastapi import FastAPI
from fastapi.testclient import TestClient


def _build_app():
    # 循環 import を避けるため、ハンドラ定義を main.py から遅延取得する
    import main

    app = FastAPI()
    app.add_exception_handler(Exception, main.global_exception_handler)

    @app.get("/boom")
    def boom():
        raise RuntimeError(
            "secret stack trace detail: /E:/openict/open-hoikuict/main.py"
        )

    return app


def test_unhandled_exception_returns_500_with_error_id():
    client = TestClient(_build_app(), raise_server_exceptions=False)
    resp = client.get("/boom", headers={"accept": "application/json"})
    assert resp.status_code == 500
    data = resp.json()
    assert data["detail"] == "Internal Server Error"
    # error_id は有効な UUID であること
    uuid.UUID(data["error_id"])


def test_unhandled_exception_does_not_leak_stack_trace():
    client = TestClient(_build_app(), raise_server_exceptions=False)
    resp = client.get("/boom", headers={"accept": "application/json"})
    body = resp.text
    assert "secret stack trace detail" not in body
    assert "Traceback" not in body
    assert "RuntimeError" not in body


def test_html_accept_returns_500_page_with_error_id():
    client = TestClient(_build_app(), raise_server_exceptions=False)
    resp = client.get("/boom", headers={"accept": "text/html"})
    assert resp.status_code == 500
    # HTML レスポンスにも UUID 形式の error_id が含まれること
    match = re.search(r"error_id[:\s<>/]*([0-9a-f\-]{36})", resp.text)
    assert match is not None
    uuid.UUID(match.group(1))
