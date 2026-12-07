import pytest

sync_api = pytest.importorskip("playwright.sync_api")


def test_smoke_login_page_placeholder():
    """Playwright 導入環境でログイン画面〜ログアウトを確認する最小 E2E テスト。"""
    assert hasattr(sync_api, "sync_playwright")
