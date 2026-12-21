"""Rust コア（hoikuict_core / nushift_core）を1コマンドでビルド＆再インストールするヘルパー。

システム Python（非 venv）でも動くよう、maturin を ``python -m maturin`` で呼び出す。

使い方::

    python scripts/build_rust_cores.py                  # 全クレート（all）
    python scripts/build_rust_cores.py --crate hoikuict_core
    python scripts/build_rust_cores.py --crate nushift_core
    python scripts/build_rust_cores.py --crate all

各クレートについて ``python -m maturin build --release -o dist`` を実行し、
dist に出来た最新の .whl を ``pip install --force-reinstall --no-deps`` でインストールする。
"""

from __future__ import annotations

import argparse
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RUST_DIR = ROOT / "rust"
CRATES = ("hoikuict_core", "nushift_core")


def _run(cmd: list[str], cwd: Path) -> None:
    print(f"[build_rust_cores] {' '.join(cmd)}  (cwd={cwd})")
    subprocess.run(cmd, cwd=str(cwd), check=True)


def _find_latest_wheel(dist_dir: Path) -> Path:
    wheels = sorted(dist_dir.glob("*.whl"), key=lambda p: p.stat().st_mtime)
    if not wheels:
        raise FileNotFoundError(f"wheel が見つかりません: {dist_dir}")
    return wheels[-1]


def build_one(crate: str, install: bool) -> None:
    crate_dir = RUST_DIR / crate
    if not crate_dir.is_dir():
        raise FileNotFoundError(f"クレートが見つかりません: {crate_dir}")
    dist_dir = crate_dir / "dist"
    dist_dir.mkdir(exist_ok=True)

    _run(
        [sys.executable, "-m", "maturin", "build", "--release", "-o", "dist"],
        cwd=crate_dir,
    )
    if not install:
        wheel = _find_latest_wheel(dist_dir)
        print(f"[build_rust_cores] skip install (wheel: {wheel})")
        return

    wheel = _find_latest_wheel(dist_dir)
    _run(
        [
            sys.executable,
            "-m",
            "pip",
            "install",
            "--force-reinstall",
            "--no-deps",
            str(wheel),
        ],
        cwd=crate_dir,
    )
    print(f"[build_rust_cores] installed: {wheel.name}")


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Build & install Rust cores via maturin"
    )
    parser.add_argument(
        "--crate",
        choices=(*CRATES, "all"),
        default="all",
        help="ビルド対象クレート（既定: all）",
    )
    parser.add_argument(
        "--no-install",
        action="store_true",
        help="wheel ビルドのみ行い pip install しない",
    )
    args = parser.parse_args()

    targets = CRATES if args.crate == "all" else (args.crate,)
    for crate in targets:
        build_one(crate, install=not args.no_install)
    return 0


if __name__ == "__main__":
    sys.exit(main())
