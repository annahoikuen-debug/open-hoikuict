"""Global test configuration and fixtures."""

from __future__ import annotations

import os
import tempfile
from pathlib import Path

import pytest

# pytest-xdist のワーカーごとに独立した SQLite DB ファイルを割り当て
_worker_id = os.getenv("PYTEST_XDIST_WORKER", "master")
_test_db_dir = Path(tempfile.gettempdir()) / "hoikuict_pytest"
_test_db_dir.mkdir(parents=True, exist_ok=True)
_test_db_path = _test_db_dir / f"hoikuict_test_{_worker_id}.db"

# 既存の環境変数がなければテスト用既定値を設定
os.environ.setdefault("HOIKUICT_ENV", "development")
os.environ.setdefault("HOIKUICT_ENABLE_MOCK_AUTH", "1")
os.environ.setdefault("HOIKUICT_KIOSK_ACCESS_MODE", "open")
os.environ.setdefault("HOIKUICT_TENANT_DB_MODE", "single")

# 既存の環境変数がなければ設定（xdist ワーカーが master の一時DB URL を継承した場合は上書き）
_master_db_url = f"sqlite:///{(_test_db_dir / 'hoikuict_test_master.db').as_posix()}"
if "HOIKUICT_DATABASE_URL" not in os.environ or (
    "PYTEST_XDIST_WORKER" in os.environ
    and os.environ.get("HOIKUICT_DATABASE_URL") == _master_db_url
):
    os.environ["HOIKUICT_DATABASE_URL"] = f"sqlite:///{_test_db_path.as_posix()}"

from cache_service import invalidate_all_caches

# ワーカー開始時の HOIKUICT_* 環境変数スナップショット（テスト間の環境変数汚染を防止）
_INITIAL_HOIKUICT_ENV = {
    k: v for k, v in os.environ.items() if k.startswith("HOIKUICT_")
}


def _restore_test_environment() -> None:
    """テスト間で変更された HOIKUICT_* 環境変数と認証バックエンドを初期状態へ戻す。"""
    for key in list(os.environ):
        if key.startswith("HOIKUICT_") and key not in _INITIAL_HOIKUICT_ENV:
            os.environ.pop(key, None)
    for key, value in _INITIAL_HOIKUICT_ENV.items():
        os.environ[key] = value
    try:
        from auth import configure_auth_backends_from_environment, reset_auth_backends

        if os.environ.get("HOIKUICT_ENABLE_MOCK_AUTH") == "1":
            reset_auth_backends()
        else:
            configure_auth_backends_from_environment()
    except Exception:
        pass


def pytest_sessionstart(session):
    """各テストワーカーの起動時に DB スキーマを自動初期化"""
    del session
    from database import create_db_and_tables

    create_db_and_tables()


@pytest.fixture(autouse=True)
def clear_caches_between_tests():
    _restore_test_environment()
    invalidate_all_caches()
    yield
    invalidate_all_caches()
    _restore_test_environment()


def pytest_sessionfinish(session, exitstatus):
    """テストセッション終了時に一時 DB ファイルをクリーンアップ"""
    del session, exitstatus
    try:
        from database import engine

        engine.dispose()
    except Exception:
        pass

    for ext in ("", "-wal", "-shm"):
        p = Path(str(_test_db_path) + ext)
        if p.exists():
            try:
                p.unlink()
            except Exception:
                pass
