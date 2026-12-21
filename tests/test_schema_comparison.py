"""SQLModel.metadata.create_all のみで作成した新規スキーマと、
create_db_and_tables（create_all + db_migrations/sqlite_legacy.py 全適用）後の
スキーマのテーブル名・カラム名集合を比較・検証するテスト。

【既知のレガシー差分】
- users.can_manage_shifts: db_migrations/sqlite_legacy.py（1153行目付近）で
  ALTER TABLE ADD COLUMN されるが、現行の User モデル定義（SQLModel.metadata）には存在しない。
  そのため migrated DB 側の extra カラムとして既知扱いとする（missing 側は常に差分 0 を要求）。
"""

from __future__ import annotations

import os
from pathlib import Path

os.environ.setdefault("HOIKUICT_ENV", "development")

import pytest
from sqlalchemy import inspect
from sqlmodel import SQLModel, create_engine

import database
import models  # noqa: F401 - 全モデルを SQLModel.metadata に登録
from db_migrations.sqlite_legacy import _sqlite_migrations

# sqlite_legacy.py 側にのみ残存している既知のレガシーカラム（extra のみ許容）
KNOWN_LEGACY_EXTRA_COLUMNS: dict[str, set[str]] = {
    "users": {"can_manage_shifts"},
}


def test_sqlite_legacy_migrations_match_sqlmodel_metadata(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """create_all のみのスキーマと、sqlite_legacy 全マイグレーション適用後のスキーマが整合すること。"""
    # 1. 純粋に SQLModel.metadata.create_all のみで作った期待スキーマ
    fresh_engine = create_engine(f"sqlite:///{(tmp_path / 'fresh.db').as_posix()}")
    try:
        SQLModel.metadata.create_all(fresh_engine)
        fresh_inspector = inspect(fresh_engine)
        expected_tables = {
            name: {c["name"] for c in fresh_inspector.get_columns(name)}
            for name in fresh_inspector.get_table_names()
        }
    finally:
        fresh_engine.dispose()

    # 2. 隔離された一時 DB に対して create_db_and_tables + sqlite_legacy 再適用（冪等性含む）を実行
    migrated_engine = create_engine(
        f"sqlite:///{(tmp_path / 'migrated.db').as_posix()}"
    )
    monkeypatch.setattr(database, "engine", migrated_engine)
    try:
        database.create_db_and_tables()
        for _migration_id, migration_func in _sqlite_migrations():
            migration_func()

        inspector = inspect(migrated_engine)
        actual_table_names = set(inspector.get_table_names()) - {"schema_migrations"}

        missing_tables = set(expected_tables) - actual_table_names
        extra_tables = actual_table_names - set(expected_tables)
        assert not missing_tables, (
            f"DB に不足しているテーブル: {sorted(missing_tables)}"
        )
        assert not extra_tables, f"DB に余分なテーブル: {sorted(extra_tables)}"

        all_diffs: list[str] = []
        for table_name in sorted(expected_tables):
            actual_cols = {c["name"] for c in inspector.get_columns(table_name)}
            expected_cols = expected_tables[table_name]
            known_extra = KNOWN_LEGACY_EXTRA_COLUMNS.get(table_name, set())

            missing_cols = expected_cols - actual_cols
            extra_cols = (actual_cols - expected_cols) - known_extra
            if missing_cols:
                all_diffs.append(f"{table_name} missing: {sorted(missing_cols)}")
            if extra_cols:
                all_diffs.append(f"{table_name} extra: {sorted(extra_cols)}")

        assert not all_diffs, f"カラム差分: {all_diffs}"
    finally:
        migrated_engine.dispose()
