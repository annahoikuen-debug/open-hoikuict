# DB スキーマ変更経路 一覧

> 調査日: 2026-12-01 / コード変更なし（読み取り専用の整理）
> 結論の要旨: **SQLite の通常経路（`HOIKUICT_PROFILE=embedded` / 本番の単一園構成）では Alembic は実行されない。** スキーマ変更は「モデル定義 + `db_migrations/sqlite_legacy.py` の追記マイグレーション」で行う。Alembic は非 SQLite（PostgreSQL 等）で `HOIKUICT_AUTO_MIGRATE=1` を指定したときだけ動く。

## 1. 入口: `create_db_and_tables()`

`database.py:267` → `_create_db_and_tables_unlocked()`（`database.py:272`）が実際の分岐点。

```
create_db_and_tables()                     # database.py:267（_SCHEMA_INIT_LOCK で直列化）
└─ _create_db_and_tables_unlocked()        # database.py:272
   ├─ engine.dialect.name != "sqlite"  → 非SQLite経路（下記 3）
   └─ それ以外（SQLite）               → SQLite通常経路（下記 2）
```

## 2. SQLite 通常経路（既定・本番の単一園構成）

| 順序 | 処理 | 実装 | 役割 |
| ---: | --- | --- | --- |
| 1 | `_enable_sqlite_wal()` | `database.py:332` | WAL モード等の SQLite 設定 |
| 2 | `SQLModel.metadata.create_all(engine)` | `database.py:292` | **モデルから全テーブルを新規作成**（初回起動時） |
| 3 | `_ensure_schema_migrations_table()` | `database.py:227` | `schema_migrations(migration_id, applied_at)` を作成 |
| 4 | `_applied_migrations()` | `database.py:236` | 適用済み migration_id を取得 |
| 5 | `_sqlite_migrations()` を順に適用 | `db_migrations/sqlite_legacy.py:17` | 未適用の `(id, fn)` を `fn()` 実行 → `_record_migration()`（`database.py:242`）で記録 |
| 6 | `_ensure_default_organization_and_facility()` | `database.py:306` | 既定の法人・施設レコードを投入 |
| 7 | `_validate_sqlite_foreign_keys()` | — | 外部キー整合性チェック |

- ステップ5の一覧は `db_migrations/sqlite_legacy.py` の `_sqlite_migrations()`（`001_family_archive` 〜 `055_health_check_records_composite_index`、全 **55 件**）。
- 各マイグレーションは **追記的・冪等**（`PRAGMA table_info` → 無ければ `ALTER TABLE ADD COLUMN`、`CREATE INDEX IF NOT EXISTS` 等）。
- `database.py:170-173` のコメントどおり、**新しいマイグレーションはリスト末尾に追記**する（既存エントリの順序変更禁止）。
- **この経路では Alembic を一切呼ばない。**

## 3. 非 SQLite 経路（PostgreSQL 等）

`database.py:278-289` の分岐。

| 条件 | 動作 | 実装 |
| --- | --- | --- |
| `HOIKUICT_AUTO_MIGRATE=1` | **Alembic `upgrade head` を実行** | `run_alembic_migrations()`（`database.py:249`）→ `alembic/versions/*` |
| 上記でなく `HOIKUICT_ALLOW_UNMANAGED_SCHEMA=1` | 外部管理スキーマとして検証のみ | `_validate_unmanaged_schema()`（`database.py:350`） |
| どちらでもない | **RuntimeError**（組み込みはSQLite専用） | `database.py:282-287` |

- つまり Alembic への到達条件は「**非SQLite かつ `HOIKUICT_AUTO_MIGRATE=1`**」のときだけ。

## 4. Alembic リビジョン（`alembic/versions/`、12 ファイル）

| ファイル | 内容（推定する役割） |
| --- | --- |
| `3dadc5ad96b9_initial_schema_baseline.py` | 初期スキーマのベースライン |
| `a1b2c3d4e5f6_add_facility_board_qr_settings.py` | 施設ボードQR設定の追加 |
| `a8c01f2d9e40_add_nap_checks_and_smart_hud_simple_mode.py` | 昼寝チェック / スマートHUD簡易モード |
| `b7d21c4e90a1_add_planned_check_in_time.py` | 予定登園時刻の追加 |
| `c8d32e5f10b2_add_staff_contract_36_and_variable.py` | 職員契約 36協定・変形労働 |
| `d9e43f6a20c3_add_unavailability_status.py` | 勤務不可ステータス |
| `e1f54a7b30d4_add_parent_billing_enabled_and_pims_tables.py` | 保護者請求有効化・PIMS系テーブル |
| `f7b91c2a4d05_add_reopen_confirm_columns.py` | 締め解除確認カラム |
| `g8c02d3b5e16_add_shift_suggestion_actions.py` | シフト提案アクション |
| `h9d13e4c6f27_adopt_upstream_features.py` | 上流機能の取り込み |
| `i0e24f5a7c38_add_health_check_records_composite_index.py` | 健康チェックの複合インデックス |
| `16e0e0b183d7_merge_multiple_alembic_heads.py` | 複数 head のマージ |

- これらは**非SQLite＋AUTO_MIGRATE=1 のときだけ**適用される。

## 5. テナントDB（マルチテナント / database-per-tenant）

`database_tenants/migration.py`。テナントDBも **SQLite** なので Alembic は使わず、`_sqlite_migrations()` を共有する。

| 関数 | 役割 | 実装 |
| --- | --- | --- |
| `ensure_tenant_template_initialized()` | 空の雛形 `tenant_template.db` を作成（`create_all` ＋ 全 migration_id を「適用済み」として記録） | `migration.py:33` |
| `provision_tenant_from_template(facility_id)` | 雛形を `storage/tenants/{facility_id}.db` へ**ファイルコピー**して瞬時に新規作成 | `migration.py:83` |
| `migrate_single_tenant_db(db_path)` | 単一テナントDBへ未適用 `_sqlite_migrations()` を適用 | `migration.py:102` |
| `migrate_all_tenants_parallel(...)` | 全テナントを並列マイグレーション | `migration.py:152` |

- 新しい `_sqlite_migrations()` を追加すると、通常DBだけでなく**テナント雛形・既存テナントDBにも同じ順序で適用**される（`migrate_single_tenant_db` 経由）。

## 6. 結論（確認した事実）

- **「SQLite の通常経路では Alembic は動かない」= 事実。** `_create_db_and_tables_unlocked()` の SQLite 分岐（`database.py:291-303`）は Alembic を呼ばない。`run_alembic_migrations()` は非SQLite分岐（`database.py:279-280`）からのみ到達する。
- 本番の単一園構成（`deploy/truenas/compose.yaml`、SQLite）は **SQLite 通常経路**＝組み込みマイグレーションが効く。Alembic は使用されない。

## 7. 変更を入れるときの指針（この表から導かれる運用）

| やりたいこと | 触るファイル |
| --- | --- |
| 新テーブル / カラムを追加（SQLite 本番） | 1) `models/` 等のモデル定義を更新（`create_all` が新規テーブルを作る） 2) 既存DB向けに `db_migrations/sqlite_legacy.py` の `_sqlite_migrations()` 末尾へ追記マイグレーションを追加 |
| マルチテナントDBにも反映 | 上記に加えて `database_tenants/migration.py` の `migrate_single_tenant_db` 系で配布（既存の仕組みが `_sqlite_migrations()` を共有） |
| PostgreSQL 等で管理 | `alembic/versions/` にリビジョンを追加し、`HOIKUICT_AUTO_MIGRATE=1` で起動 |

> 注意: 本ドキュメントは現状のコードを読んだ**読み取り専用の整理**であり、`alembic/`・`db_migrations/`・`database*.py` は変更していない。

## 7. 検証コマンド

スキーマ整合性テストを実行する:

```bash
python -m pytest tests/test_schema_comparison.py -q
```

スナップショット互換テストも併せて実行する:

```bash
python -m pytest tests/test_models_compat.py -q
```

全マイグレーション整合性テスト:

```bash
python -m pytest tests/test_migrations_integrity.py -q
```
