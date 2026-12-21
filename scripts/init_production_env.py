"""本番用 .env 生成補助スクリプト。

Usage:
    python scripts/init_production_env.py [--check] [--out .env]

動作:
  - `.env.production.example` をベースに `.env` を生成する。
  - `HOIKUICT_SECRET_KEY` と `HOIKUICT_LOGIN_THROTTLE_HMAC_KEY` のプレースホルダー値を
    暗号論的乱数（secrets.token_urlsafe）で自動生成して書き出す。
  - すでに `.env` が存在する場合は上書きせずエラーを返す（誤って既存設定を破壊しない）。
  - `--check` を指定すると、生成するのではなく `.env.production.example` のプレースホルダー値が
    すべて置換済みかをチェックする（ドライラン）。
"""

from __future__ import annotations

import argparse
import os
import re
import secrets
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EXAMPLE_FILE = ROOT / ".env.production.example"
sys.path.insert(0, str(ROOT))

# プレースホルダー値を自動生成する対象の環境変数名
AUTO_GENERATE_VARS = {
    "HOIKUICT_SECRET_KEY": lambda: secrets.token_urlsafe(32),
    "HOIKUICT_LOGIN_THROTTLE_HMAC_KEY": lambda: secrets.token_urlsafe(32),
}

# プレースホルダー値のパターン（例値を含む行を検出）
PLACEHOLDER_PATTERN = re.compile(
    r"^(HOIKUICT_SECRET_KEY|HOIKUICT_LOGIN_THROTTLE_HMAC_KEY)=replace-with-"
)


def load_example_lines() -> list[str]:
    if not EXAMPLE_FILE.is_file():
        print(f"Error: {EXAMPLE_FILE} not found.", file=sys.stderr)
        sys.exit(1)
    return EXAMPLE_FILE.read_text(encoding="utf-8").splitlines()


def has_placeholder(lines: list[str]) -> bool:
    """プレースホルダー値が残っているかチェックする。"""
    for line in lines:
        stripped = line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        if "=" not in stripped:
            continue
        key, _ = stripped.split("=", 1)
        if key.strip() in AUTO_GENERATE_VARS and PLACEHOLDER_PATTERN.match(stripped):
            return True
    return False


def generate_env_lines(lines: list[str]) -> list[str]:
    """プレースホルダー値をランダム値に置換した行リストを返す。"""
    out: list[str] = []
    for line in lines:
        matched = PLACEHOLDER_PATTERN.match(line.strip())
        if matched:
            key = matched.group(1)
            value = AUTO_GENERATE_VARS[key]()
            out.append(f"{key}={value}")
        else:
            out.append(line)
    return out


def write_env(content: str, out_path: Path) -> None:
    if out_path.exists():
        print(
            f"Error: {out_path} already exists. Remove it first or use a different output path.",
            file=sys.stderr,
        )
        sys.exit(1)
    out_path.write_text(content, encoding="utf-8")
    print(f"Generated {out_path} with random secret keys.")


def _apply_env_lines(lines: list[str]) -> None:
    """env ファイルの KEY=VALUE 行を環境変数へ未設定分のみ反映する。"""
    for line in lines:
        stripped = line.strip()
        if not stripped or stripped.startswith("#") or "=" not in stripped:
            continue
        key, value = stripped.split("=", 1)
        key = key.strip()
        value = value.strip()
        if (value.startswith('"') and value.endswith('"')) or (
            value.startswith("'") and value.endswith("'")
        ):
            value = value[1:-1]
        if key:
            os.environ.setdefault(key, value)


def main() -> None:
    parser = argparse.ArgumentParser(
        description="Generate production .env from .env.production.example"
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="ドライラン: プレースホルダー残存とセキュリティ設定をチェック",
    )
    parser.add_argument("--out", default=".env", help="出力先パス（デフォルト: .env）")
    args = parser.parse_args()

    out_path = Path(args.out)
    if not out_path.is_absolute():
        out_path = ROOT / out_path

    if args.check:
        if not out_path.is_file():
            print(f"CHECK FAILED: {out_path} が見つかりません。", file=sys.stderr)
            sys.exit(1)
        env_lines = out_path.read_text(encoding="utf-8").splitlines()
        if has_placeholder(env_lines):
            print(
                "CHECK FAILED: プレースホルダー値が未置換のままです。.env.production.example を参照して実値に置き換えてください。",
                file=sys.stderr,
            )
            sys.exit(1)
        _apply_env_lines(env_lines)
        if str(ROOT) not in sys.path:
            sys.path.insert(0, str(ROOT))
        from security_config import validate_runtime_security

        try:
            validate_runtime_security()
        except Exception as exc:
            print(
                f"CHECK FAILED: セキュリティ設定検証に失敗しました: {exc}",
                file=sys.stderr,
            )
            sys.exit(1)
        print(
            "CHECK OK: すべてのプレースホルダー値は置換済みです。セキュリティ検証もパスしました。"
        )
        sys.exit(0)

    lines = load_example_lines()
    content = "\n".join(generate_env_lines(lines)) + "\n"
    write_env(content, out_path)


if __name__ == "__main__":
    main()
