# security_config.py エラーメッセージ改善案 (T67)

## 概要

`validate_runtime_security()` が本番起動時に吐くエラーメッセージについて、「どの環境変数をどう直せばよいか」が非エンジニアにも分かるよう改善する案。

## 現状の課題

| # | 現在のエラーメッセージ | 課題 |
|---|----------------------|------|
| 1 | `モック認証を無効にしてください` | どの環境変数（`HOIKUICT_ENABLE_MOCK_AUTH`）か不明 |
| 2 | `モックrole上書きを無効にしてください` | どの環境変数（`HOIKUICT_ENABLE_MOCK_ROLE_OVERRIDE`）か不明 |
| 3 | `HOIKUICT_COOKIE_SECURE=1 が必要です` | `.env` のどの箇所に書くか不明 |
| 4 | `HOIKUICT_CSRF_ENFORCE=1 が必要です` | 同上 |
| 5 | `HOIKUICT_KIOSK_ACCESS_MODE が不正です` | 許容値（`disabled` / `token` / `open`）が不明 |

比較的親切なメッセージ（良い例）：
- `HOIKUICT_SECRET_KEY に .env.example の例値をそのまま使用できません。ランダムな値を設定してください`
- `32文字以上の HOIKUICT_SECRET_KEY が必要です`
- `FORWARDED_ALLOW_IPS に信頼するリバースプロキシのIPまたはCIDRが必要です`

## 改善案

各エラーメッセージに「環境変数名」「設定すべき値」「参照すべきファイル（`.env.example`）」を追加する。

### 改善例

```
# 現状:
"モック認証を無効にしてください"

# 改善:
"本番ではモック認証を無効にしてください。.env の HOIKUICT_ENABLE_MOCK_AUTH=0 を設定し、.env.example を参照してください。"
```

```
# 現状:
"HOIKUICT_KIOSK_ACCESS_MODE が不正です"

# 改善:
"HOIKUICT_KIOSK_ACCESS_MODE は disabled / token / open のいずれかを設定してください。.env.example を参照してください。"
```

## 注意

`security_config.py` は認証・セキュリティの保護エリア（AGENTS.md）に該当するため、コード変更は行わず改善案のみをまとめる。実際のコード変更は、ユーザーへの影響と理由を説明し、明示的な許可を得てから実施する。
