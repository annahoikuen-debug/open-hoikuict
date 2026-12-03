# `session.commit()` 所在調査（上位ファイル一覧）

> 調査日: 2026-12-01 / コード変更なし（読み取り専用の集計）
> 対象: `open-hoikuict/` 配下の `.py`（`tests/`, `vendor/`, `venv`, `node_modules`, `storage` を除く）

## 集計結果（サマリ）

- `session.commit()` の総出現数: **382 件**
- 出現したファイル数: **99 ファイル**

## `session.commit()` の多い上位10ファイル

| 順位 | ファイル | 件数 |
| ---: | --- | ---: |
| 1 | `parent_auth.py` | 31 |
| 2 | `routers/billing.py` | 17 |
| 3 | `local_auth.py` | 16 |
| 4 | `routers/calendar.py` | 15 |
| 5 | `database.py` | 14 |
| 6 | `routers/institutional_records.py` | 13 |
| 7 | `routers/extended_care_fees.py` | 12 |
| 8 | `routers/child_health.py` | 11 |
| 9 | `routers/parent_portal/__init__.py` | 11 |
| 10 | `class_kiosk/router.py` | 10 |
| 10 | `staff_recovery.py` | 10（同数） |

> 参考（上位11位以降の抜粋）: `routers/settings.py` 9、`shift_schedule/store.py` 9、`routers/staff_auth.py` 8、`zengin_service.py` 8。

## `commit_with_retry` の利用箇所

`commit_with_retry` は `database.py:139` で**定義**され、実際の**呼び出しは 4 箇所**（TODO の「attendance.py 4件＋database.py 1件」は実測と相違）。

| 種別 | ファイル:行 | 内容 |
| --- | --- | --- |
| 定義 | `database.py:139` | `def commit_with_retry(session, *, max_attempts=5)` |
| 呼び出し | `routers/attendance.py:1029` | `commit_with_retry(session)` |
| 呼び出し | `routers/attendance.py:1092` | `commit_with_retry(session)` |
| 呼び出し | `routers/parent_portal/__init__.py:1694` | `commit_with_retry(session)` |
| 呼び出し | `routers/parent_portal/__init__.py:2624` | `commit_with_retry(session)` |

（`attendance.py:20` と `parent_portal/__init__.py:46` は import 文であり、呼び出しではない）

## 補足・方針メモ

- 総数 382 件・99 ファイルのため、`session.commit()` は多数の箇所に分散している。
- 競合リトライ（`commit_with_retry`）が使われているのは SQLite 書き込み競合が起きやすい経路のうち 4 箇所のみ。必要に応じて、上位ファイル（特に同時更新が想定される `routers/calendar.py`, `routers/institutional_records.py` 等）への `commit_with_retry` 適用を検討する余地がある。
- 本調査は件数の可視化のみを目的とし、コードは変更していない。
