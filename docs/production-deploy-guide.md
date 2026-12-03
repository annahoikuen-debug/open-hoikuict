# 本番デプロイ手順書（単一園オールインワン構成）

open-hoikuict の単一園オールインワン構成（`HOIKUICT_PROFILE=embedded` / SQLite）を本番サーバーにデプロイする手順です。

## 前提条件

- Docker および Docker Compose がインストール済みであること
- 公開ドメインと HTTPS 証明書（Let's Encrypt など）が準備済みであること
- SMTP サーバー（送信専用）が利用可能であること
- リバースプロキシ（Nginx / Caddy / Cloudflare Tunnel など）が 8000 ポートを転送できること

## ステップ 1: リポジトリの取得

```bash
git clone <リポジトリURL>
cd open-hoikuict/open-hoikuict
```

## ステップ 2: `.env` ファイルの作成

`.env.production.example` をコピーして `.env` を作成し、すべてのプレースホルダー値を実値に置き換えます。

```bash
cp .env.production.example .env
```

### 必須設定項目

| 変数名 | 説明 | 生成例 |
|--------|------|--------|
| `HOIKUICT_SECRET_KEY` | セッション・CSRF署名用秘密鍵（32文字以上） | `python -c "import secrets; print(secrets.token_urlsafe(32))"` |
| `HOIKUICT_LOGIN_THROTTLE_HMAC_KEY` | レート制限・監査HMAC鍵（32バイト以上） | `python -c "import secrets; print(secrets.token_urlsafe(32))"` |
| `HOIKUICT_ENCRYPTION_KEY` | 暗号化キー（32バイト以上） | `python -c "import secrets; print(secrets.token_urlsafe(32))"` |
| `FORWARDED_ALLOW_IPS` | 信頼するリバースプロキシのIP/CIDR（`*` 禁止） | `127.0.0.1` またはプロキシのIP |
| `HOIKUICT_SMTP_HOST` | SMTPホスト名 | 実際のSMTPサーバー |
| `HOIKUICT_SMTP_PORT` | SMTPポート | `587` |
| `HOIKUICT_SMTP_STARTTLS` | STARTTLS使用 | `1` |
| `HOIKUICT_SMTP_USERNAME` | SMTPユーザー名 | 実際のユーザー名 |
| `HOIKUICT_SMTP_PASSWORD` | SMTPパスワード | 実際のパスワード |
| `HOIKUICT_PARENT_MAIL_FROM` | 送信元メールアドレス | `noreply@あなたのドメイン` |
| `HOIKUICT_PARENT_REGISTRATION_BASE_URL` | 保護者登録ベースURL（HTTPS必須） | `https://parents.あなたのドメイン` |
| `HOIKUICT_PUBLIC_ORIGIN` | 公開オリジン（HTTPS必須） | `https://hoiku.あなたのドメイン` |
| `HOIKUICT_ALLOWED_ORIGINS` | 許可オリジン | `https://hoiku.あなたのドメイン` |

### 推奨設定項目

| 変数名 | 推奨値 | 説明 |
|--------|--------|------|
| `HOIKUICT_ENV` | `production` | 環境区分 |
| `HOIKUICT_PROFILE` | `embedded` | 単一園オールインワン |
| `HOIKUICT_ENABLE_MOCK_AUTH` | `0`（未設定） | モック認証は無効 |
| `HOIKUICT_STAFF_AUTH_MODE` | `local_password` | スタッフ認証モード |
| `HOIKUICT_PARENT_AUTH_MODE` | `local_password` | 保護者認証モード |
| `HOIKUICT_COOKIE_SECURE` | `1` | セキュアCookie |
| `HOIKUICT_CSRF_ENFORCE` | `1` | CSRF強制 |
| `HOIKUICT_KIOSK_ACCESS_MODE` | `disabled` または `token` | キオスクモード（`open` 禁止） |
| `HOIKUICT_PUSH_TRANSPORT` | `disabled` または `webpush` | プッシュ通知（`capture` 禁止） |
| `HOIKUICT_PASSWORD_BLOCKLIST_PATH` | `assets/password-blocklist.txt` | パスワードブロックリスト |
| `WEB_CONCURRENCY` | `1` | ワーカー数（単一ワーカー必須） |
| `HOIKUICT_PARENT_LOGIN_MFA` | `1` | 保護者ログインMFA |
| `HOIKUICT_AUTO_MIGRATE` | `1` | 自動マイグレーション有効化 |

`.env` ファイルは Git で管理しないよう `.gitignore` に含まれていることを確認してください。

## ステップ 3: Docker Compose で起動

`deploy/dockge/compose.yaml` を使用してコンテナを起動します。

```bash
cd open-hoikuict
docker compose -f deploy/dockge/compose.yaml up -d --build
```

初回起動時にデータベースのマイグレーションとデフォルトデータの投入が自動実行されます。

### 起動確認

```bash
docker compose -f deploy/dockge/compose.yaml ps
```

ヘルスチェックエンドポイントでアプリケーションが正常に起動していることを確認します。

```bash
curl -f http://localhost:8000/healthz
```

## ステップ 4: リバースプロキシの設定（Nginx 例）

8000 ポートを HTTPS で公開するための Nginx 設定例です。

```nginx
server {
    listen 443 ssl;
    server_name hoiku.あなたのドメイン;

    ssl_certificate /etc/letsencrypt/live/hoiku.あなたのドメイン/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/hoiku.あなたのドメイン/privkey.pem;

    location / {
        proxy_pass http://127.0.0.1:8000;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
    }
}
```

`FORWARDED_ALLOW_IPS` にはリバースプロキシの IP（`127.0.0.1` など）を設定してください。

## ステップ 5: 初期管理者の作成

コンテナ内で初期管理者を作成します。

```bash
docker compose -f deploy/dockge/compose.yaml exec app \
  python -c "from dotenv import load_dotenv; load_dotenv('.env', override=True); from scripts.auth_user import main; raise SystemExit(main(['bootstrap-admin']))"
```

表示された有効化コードを `/staff/activate` で入力してパスワードを設定します。

## ステップ 6: セキュリティ検証

本番起動時に `security_config.validate_runtime_security()` が実行され、必須環境変数が不足している場合は起動を拒否します。ログを確認してエラーがないことを確認してください。

```bash
docker compose -f deploy/dockge/compose.yaml logs app
```

## ステップ 7: バックアップ設定

`backup` サービス（`operations` プロファイル）を使用してデータベースのバックアップを設定できます。

```bash
docker compose -f deploy/dockge/compose.yaml --profile operations run backup
```

バックアップスケジュールは cron などで定期実行してください。

## 参考

- `docs/environment-profiles.md` — 環境変数の一覧と開発/本番の違い
- `docs/security.md` — セキュリティ設定の詳細
- `PUBLISH_READINESS_CHECKLIST.md` — 公開前チェックリスト