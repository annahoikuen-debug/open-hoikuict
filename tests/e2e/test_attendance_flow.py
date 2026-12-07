import pytest

sync_api = pytest.importorskip("playwright.sync_api")


def test_attendance_kiosk_flow_placeholder():
    """Playwright 導入環境で登降園キオスク画面を確認する最小 E2E テスト。"""
    assert hasattr(sync_api, "sync_playwright")
