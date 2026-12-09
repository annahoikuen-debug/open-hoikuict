"""rust_equivalence テスト共通フィクスチャ。

``hoikuict_core``（Rust 拡張モジュール）が利用可能かをチェックし、
利用可能ならそのモジュールを、不可なら skip マーカーを返す ``rust_core``
フィクスチャを提供する。

使い方::

    def test_something(rust_core):
        if not isinstance(rust_core, types.ModuleType):
            pytest.skip(str(rust_core))
        ...
"""

from __future__ import annotations

import importlib.util
import types

import pytest


def _load_rust_core() -> types.ModuleType | None:
    if importlib.util.find_spec("hoikuict_core") is None:
        return None
    try:
        import hoikuict_core  # noqa: PLC0415

        return hoikuict_core
    except Exception:  # pragma: no cover - import 失敗時も skip 扱い
        return None


@pytest.fixture(scope="session")
def rust_core():
    """hoikuict_core モジュール、または不可理由メッセージ文字列を返す。"""
    module = _load_rust_core()
    if module is None:
        yield "hoikuict_core (Rust 拡張) がインストールされていないためスキップ"
    else:
        yield module


def skip_if_unavailable(rust_core_fixture) -> None:
    """rust_core フィクスチャ値が文字列（不可理由）なら pytest.skip する。"""
    if isinstance(rust_core_fixture, str):
        pytest.skip(rust_core_fixture)
