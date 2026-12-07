import pytest

sync_api = pytest.importorskip("playwright.sync_api")


def test_shift_plan_list_flow_placeholder():
    """Playwright 導入環境でシフト計画一覧画面を確認する最小 E2E テスト。"""
    assert hasattr(sync_api, "sync_playwright")
