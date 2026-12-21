"""rust_core_bridge の厳格モード・ヘルパー関数テスト。"""

from __future__ import annotations

import os
from unittest.mock import patch

import pytest

import rust_core_bridge


def test_verify_rust_core_requirement_passes_when_core_available():
    """hoikuict_core がロードできている場合は例外を送出しない。"""
    # 通常の環境（HOIKUICT_REQUIRE_RUST_CORE 未設定または 0）ではパスする
    rust_core_bridge.verify_rust_core_requirement()


def test_verify_rust_core_requirement_strict_mode_no_core():
    """HOIKUICT_REQUIRE_RUST_CORE=1 かつ core None 時は RuntimeError。"""
    with patch.dict(os.environ, {"HOIKUICT_REQUIRE_RUST_CORE": "1"}):
        with patch.object(rust_core_bridge, "_rust_core", None):
            # モジュールレベルのキャッシュを再評価させるため importlib.reload は使わず、
            # 関数内で直接 HOIKUICT_REQUIRE_RUST_CORE を参照するようパッチ
            with patch.object(rust_core_bridge, "HOIKUICT_REQUIRE_RUST_CORE", True):
                with patch.object(rust_core_bridge, "_rust_core", None):
                    with pytest.raises(
                        RuntimeError, match="hoikuict_core がロードできません"
                    ):
                        rust_core_bridge.verify_rust_core_requirement()


def test_verify_rust_core_requirement_strict_mode_with_core():
    """HOIKUICT_REQUIRE_RUST_CORE=1 かつ core ありなら例外を送出しない。"""
    with patch.object(rust_core_bridge, "HOIKUICT_REQUIRE_RUST_CORE", True):
        with patch.object(rust_core_bridge, "_rust_core", object()):
            rust_core_bridge.verify_rust_core_requirement()


def test_get_core_returns_none_when_unavailable():
    """core が None の場合、get_core() は None を返す。"""
    with patch.object(rust_core_bridge, "_rust_core", None):
        assert rust_core_bridge.get_core() is None


def test_call_json_fn_raises_when_core_none():
    """core が None 時、call_json_fn は RuntimeError を送出する。"""
    with patch.object(rust_core_bridge, "_rust_core", None):
        with pytest.raises(RuntimeError, match="hoikuict_core is not available"):
            rust_core_bridge.call_json_fn("any_fn", {})
