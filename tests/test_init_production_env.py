"""scripts/init_production_env.py の単体テスト。

一時ディレクトリで実行し、SECRET_KEY が 32 文字以上・例値と異なることを検証する。
"""

from __future__ import annotations

import os
import subprocess
import sys
import tempfile
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent.parent / "scripts" / "init_production_env.py"


def _run(
    args: list[str], cwd: Path, env: dict[str, str] | None = None
) -> subprocess.CompletedProcess:
    merged_env = dict(os.environ)
    if env:
        merged_env.update(env)
    return subprocess.run(
        [sys.executable, str(SCRIPT)] + args,
        cwd=str(cwd),
        env=merged_env,
        capture_output=True,
        text=True,
    )


def test_generate_creates_env_with_random_keys() -> None:
    """一時ディレクトリで .env が生成され、キーが 32 文字以上・例値と異なることを確認する。"""
    with tempfile.TemporaryDirectory() as td:
        td_path = Path(td)

        # .env.production.example をコピー
        example = Path(__file__).resolve().parent.parent / ".env.production.example"
        td_example = td_path / ".env.production.example"
        td_example.write_text(example.read_text(encoding="utf-8"), encoding="utf-8")

        # スクリプト実行（--out で一時ディレクトリ内に出力）
        result = _run(["--out", str(td_path / ".env")], cwd=td_path)
        assert result.returncode == 0, f"stderr: {result.stderr}"

        env_file = td_path / ".env"
        assert env_file.is_file(), ".env が生成されていません"

        content = env_file.read_text(encoding="utf-8")

        # HOIKUICT_SECRET_KEY と HOIKUICT_LOGIN_THROTTLE_HMAC_KEY が置換されていること
        for key in ("HOIKUICT_SECRET_KEY", "HOIKUICT_LOGIN_THROTTLE_HMAC_KEY"):
            assert f"{key}=replace-with" not in content, (
                f"{key} がプレースホルダーのままです"
            )
            # 値を抽出
            for line in content.splitlines():
                if line.startswith(f"{key}="):
                    value = line.split("=", 1)[1]
                    assert len(value) >= 32, (
                        f"{key} の値が 32 文字未満です: {len(value)} 文字"
                    )
                    assert value != "replace-with-32-plus-char-random-secret", (
                        f"{key} が例値のままです"
                    )
                    break

        # プレースホルダーが残っていないこと（2つのキーについては）
        assert "replace-with-32-plus-char-random-secret" not in content
        assert "replace-with-32-plus-byte-random-hmac-key" not in content


def test_generate_does_not_overwrite_existing_env() -> None:
    """既存の .env がある場合、上書きせずエラーになることを確認する。"""
    with tempfile.TemporaryDirectory() as td:
        td_path = Path(td)

        example = Path(__file__).resolve().parent.parent / ".env.production.example"
        td_example = td_path / ".env.production.example"
        td_example.write_text(example.read_text(encoding="utf-8"), encoding="utf-8")

        td_env = td_path / ".env"
        td_env.write_text("HOIKUICT_EXISTING=1\n", encoding="utf-8")

        result = _run(["--out", str(td_path / ".env")], cwd=td_path)
        assert result.returncode == 1, "既存 .env がある場合はエラーになるべきです"
        td_env = td_path / ".env"
        td_env.write_text("HOIKUICT_EXISTING=1\n", encoding="utf-8")

        result = _run(["--out", str(td_path / ".env")], cwd=td_path)
        assert result.returncode == 1, "既存 .env がある場合はエラーになるべきです"
        assert "already exists" in result.stderr

        # 中身が変更されていないこと
        assert td_env.read_text(encoding="utf-8") == "HOIKUICT_EXISTING=1\n"


def test_check_mode_fails_with_placeholder() -> None:
    """--check モードでプレースホルダーがある場合、fail することを確認する。"""
    with tempfile.TemporaryDirectory() as td:
        td_path = Path(td)

        example = Path(__file__).resolve().parent.parent / ".env.production.example"
        td_example = td_path / ".env.production.example"
        td_example.write_text(example.read_text(encoding="utf-8"), encoding="utf-8")

        # プレースホルダー付きの .env を作成して --check を実行
        td_env = td_path / ".env"
        td_env.write_text(example.read_text(encoding="utf-8"), encoding="utf-8")

        result = _run(["--check", "--out", str(td_env)], cwd=td_path)
        assert result.returncode == 1, (
            "--check はプレースホルダーがある場合 fail するべきです"
        )
        assert (
            "プレースホルダー" in result.stdout or "プレースホルダー" in result.stderr
        )


def test_check_mode_passes_with_valid_env() -> None:
    """生成済み（プレースホルダー置換済み）の .env を --check で検証し、pass することを確認する。"""
    with tempfile.TemporaryDirectory() as td:
        td_path = Path(td)

        example = Path(__file__).resolve().parent.parent / ".env.production.example"
        td_example = td_path / ".env.production.example"
        td_example.write_text(example.read_text(encoding="utf-8"), encoding="utf-8")

        # .env を生成
        gen_result = _run(["--out", str(td_path / ".env")], cwd=td_path)
        assert gen_result.returncode == 0, f"stderr: {gen_result.stderr}"

        # --check で検証（開発環境なので production 固有チェックはスキップされる）
        check_result = _run(
            ["--check", "--out", str(td_path / ".env")],
            cwd=td_path,
            env={"HOIKUICT_ENV": "development"},
        )
        assert check_result.returncode == 0, f"stderr: {check_result.stderr}"
        assert "CHECK OK" in check_result.stdout
