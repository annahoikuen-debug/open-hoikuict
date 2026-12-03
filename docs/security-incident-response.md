# セキュリティインシデント初動手順書

open-hoikuict のセキュリティインシデント発生時の初動対応手順です。非エンジニアでも実行できるよう、手順を具体化しています。

## インシデントの例

- 不正アクセスの疑い（ログイン試行異常、セッショントークン漏洩）
- 管理者アカウントの乗っ取り
- データベースファイルの改ざん・消失
- 保護者個人情報の漏洩疑い
- 秘密鍵（SECRET_KEY, HMACキーなど）の漏洩

## Phase 1: 即時対応（発見後 30 分以内）

### 1.1 影響範囲の特定

- どのアカウントが影響を受けたか（職員・保護者・管理者）
- いつからいつまで発生していたか
- どのデータにアクセスされた可能性があるか

### 1.2 セッションの失効

不正アクセスが疑われる場合、全アクティブセッションを失効させます。

```bash
# コンテナ内で実行（Docker の場合）
docker compose -f deploy/dockge/compose.yaml exec app \
  python -c "
from database import engine
from sqlmodel import Session, select
from models import AuthSession
from datetime import datetime, timezone

with Session(engine) as session:
    # 全アクティブセッションを失効
    sessions = session.exec(select(AuthSession).where(AuthSession.revoked_at.is_(None))).all()
    for s in sessions:
        s.revoked_at = datetime.now(timezone.utc)
        s.revoke_reason = 'security_incident'
    session.commit()
    print(f'失効させたセッション数: {len(sessions)}')
  "
```

### 1.3 影響アカウントのパスワード強制変更

影響を受けたアカウントのパスワードを強制リセットします。

```bash
docker compose -f deploy/dockge/compose.yaml exec app \
  python -c "
from scripts.auth_user import main
# パスワードリセットコードを発行し、該当ユーザーに通知
raise SystemExit(main(['reset-password', '--user-id', '対象ユーザーID']))
  "
```

## Phase 2: 調査・証拠保全（発見後 2 時間以内）

### 2.1 監査ログの確認

以下のログを確認し、不正操作の痕跡を特定します。

```bash
# 認証ログの確認
docker compose -f deploy/dockge/compose.yaml exec app \
  python -c "
from database import engine
from sqlmodel import Session, select
from models import AuditLog
from datetime import datetime, timezone, timedelta

# 過去 24 時間のログを確認
since = datetime.now(timezone.utc) - timedelta(hours=24)
with Session(engine) as session:
    logs = session.exec(
        select(AuditLog).where(AuditLog.created_at >= since).order_by(AuditLog.created_at.desc())
    ).all()
    for log in logs[:100]:
        print(f'{log.created_at} | {log.actor_id} | {log.action} | {log.target}')
  "
```

### 2.2 データベースバックアップの取得

インシデント発生前の状態を保全するため、即座にバックアップを取得します。

```bash
docker compose -f deploy/dockge/compose.yaml --profile operations run backup
```

バックアップファイルは改竄されないよう、別ストレージにコピーして保管してください。

## Phase 3: シークレットローテーション（発見後 4 時間以内）

秘密鍵が漏洩した可能性がある場合、すべての秘密値をローテーションします。

### 3.1 秘密鍵の再生成

```bash
# 新しい SECRET_KEY を生成
python -c "import secrets; print(secrets.token_urlsafe(32))"

# 新しい HMAC キーを生成
python -c "import secrets; print(secrets.token_urlsafe(32))"

# 新しい暗号化キーを生成
python -c "import secrets; print(secrets.token_urlsafe(32))"
```

### 3.2 `.env` ファイルの更新

生成した値を `.env` に反映し、コンテナを再起動します。

```bash
docker compose -f deploy/dockge/compose.yaml up -d --build
```

### 3.3 全ユーザーのセッション再発行

ローテーション後、すべてのユーザーは再ログインが必要です。

## Phase 4: 関係者への連絡（発見後 8 時間以内）

### 4.1 内部連絡

- 施設管理者・園長へインシデントの概要を報告
- 影響を受ける保護者への通知要否を判断

### 4.2 外部連絡（必要に応じて）

- 個人情報保護委員会への届出（個人データ漏洩の場合）
- 警察への相談（不正アクセス禁止法違反の可能性）
- システム開発業者への連絡（脆弱性修正の依頼）

## Phase 5: 再発防止（発見後 1 週間以内）

### 5.1 原因分析

- どの脆弱性が突かれたか
- なぜ検知が遅れたか
- ログ・監視体制の不足はなかったか

### 5.2 対策実施

- 脆弱性の修正とデプロイ
- 監視・アラートの強化
- アクセス権限の見直し

### 5.3 文書化

インシデント対応の記録を `docs/security-incidents/` に保存し、再発防止に活用します。

## 連絡先一覧

| 役割 | 連絡先 | 責務 |
|------|--------|------|
| 施設管理者・園長 | - | インシデントの最終承認・保護者への通知判断 |
| システム管理者 | - | 技術的対応・ログ調査・シークレットローテーション |
| 開発業者 | - | 脆弱性修正・パッチ適用 |
| 個人情報保護委員会 | - | 個人データ漏洩時の届出 |
| 警察サイバー犯罪相談窓口 | - | 不正アクセスの相談・届出 |

## チェックリスト

- [ ] 影響アカウントの特定
- [ ] 全アクティブセッションの失効
- [ ] 影響アカウントのパスワード強制変更
- [ ] 監査ログの確認・保全
- [ ] データベースバックアップの取得
- [ ] 秘密鍵のローテーション
- [ ] コンテナの再起動
- [ ] 関係者への連絡
- [ ] 原因分析と再発防止策の実施
- [ ] インシデント記録の文書化