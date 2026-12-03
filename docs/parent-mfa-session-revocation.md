# 保護者 MFA 切り替え時の既存セッション一括失効手順

保護者 MFA（`HOIKUICT_PARENT_LOGIN_MFA`）を無効から有効に変更した場合、切替前に発行された保護者セッションは有効なまま残存します。これを防ぐため、`parent_auth.py` の `revoke_parent_sessions()` を使用して既存セッションを一括失効させる運用手順です。

## 背景

MFA を有効にする前にログインしていた保護者は、MFA 未満のセッション Cookie を保持したままアクセスできてしまう可能性があります。MFA を有効にした時点で、それ以前に発行されたすべての保護者セッションを無効にする必要があります。

## `revoke_parent_sessions()` の仕様

**場所**: `open-hoikuict/parent_auth.py` の `revoke_parent_sessions()` 関数（1237行目付近）

```python
def revoke_parent_sessions(
    session: Session, parent_account_id: int, reason: str, now: datetime | None = None
) -> None:
```

- `session`: DB セッション
- `parent_account_id`: 対象の保護者アカウント ID
- `reason`: 失効理由（例：`"mfa_enabled"`）
- `now`: 失効日時（省略時は現在時刻）

この関数は、指定した `parent_account_id` に属する**未失効のすべての保護者セッション**に `revoked_at` と `revoke_reason` を設定します。これにより、既存のセッション Cookie は無効になり、保護者は再ログイン（MFA含む）が必要になります。

**注意**: この関数は `session.commit()` を行いません。呼び出し元で明示的にコミットする必要があります。

## 運用手順

### ステップ 1: MFA を有効にする

`.env` で `HOIKUICT_PARENT_LOGIN_MFA=1` を設定し、アプリケーションを再起動します。

```bash
# .env の編集
HOIKUICT_PARENT_LOGIN_MFA=1

# コンテナを再起動（Docker の場合）
docker compose -f deploy/dockge/compose.yaml up -d
```

### ステップ 2: 対象保護者のセッションを一括失効する

MFA を有効にした後、すべての保護者アカウントに対して既存セッションを失効させます。

```bash
# コンテナ内でスクリプトを実行
docker compose -f deploy/dockge/compose.yaml exec app \
  python -c "
from database import engine
from sqlmodel import Session, select
from models import ParentAccount
from parent_auth import revoke_parent_sessions

with Session(engine) as session:
    # すべての保護者アカウントを取得
    accounts = session.exec(select(ParentAccount)).all()
    count = 0
    for account in accounts:
        revoke_parent_sessions(
            session,
            parent_account_id=account.id,
            reason='mfa_enabled',
        )
        count += 1
    session.commit()
    print(f'{count} 件の保護者アカウントのセッションを失効させました')
  "
```

### ステップ 3: 保護者への通知

MFA を有効にした旨と、既存セッションが無効になったため再ログインが必要であることを保護者に通知します。

## 確認ポイント

- [ ] `.env` で `HOIKUICT_PARENT_LOGIN_MFA=1` が設定されていること
- [ ] アプリケーションが正常に起動していること
- [ ] 既存の保護者セッション Cookie でアクセスしようとすると、ログイン画面にリダイレクトされること
- [ ] 新規ログイン時に MFA コードの入力が求められること

## 関連ドキュメント

- `docs/security.md` — 本番セキュリティ設定
- `docs/production-deploy-guide.md` — 本番デプロイ手順
- `PUBLISH_READINESS_CHECKLIST.md` — 公開前チェックリスト（推奨項目：保護者 MFA 切り替え時のセッション失効運用）