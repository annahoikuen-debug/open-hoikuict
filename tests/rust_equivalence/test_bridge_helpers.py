"""rust_core_bridge.call_json_fn / _to_json_str の単体テスト（Rust 不要）。"""

from __future__ import annotations

import json
import sys
import types
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

import rust_core_bridge as bridge  # noqa: E402


@pytest.fixture()
def fake_core(monkeypatch):
    """call_json_fn を検証するためのダミー Rust コアモジュール。"""
    core = types.ModuleType("fake_hoikuict_core")

    def echo_json(payload_json: str) -> str:
        return payload_json

    def double_minutes(payload_json: str) -> str:
        data = json.loads(payload_json)
        return json.dumps({"minutes": data["minutes"] * 2}, ensure_ascii=False)

    def fail_validation(payload_json: str) -> str:
        _ = payload_json  # unused
        return "VALIDATION: 月が不正です"

    def fail_other(payload_json: str) -> str:
        _ = payload_json  # unused
        return "ERR: 破損"

    def returns_plain_number(_payload_json: str) -> int:
        return 7

    core.echo_json = echo_json
    core.double_minutes = double_minutes
    core.fail_validation = fail_validation
    core.fail_other = fail_other
    core.returns_plain_number = returns_plain_number

    monkeypatch.setattr(bridge, "_rust_core", core)
    return core


def test_payload_dict_is_serialized(fake_core):
    out = bridge.call_json_fn("echo_json", {"a": 1, "b": "日本語"})
    assert out == {"a": 1, "b": "日本語"}


def test_payload_raw_json_string_passthrough(fake_core):
    out = bridge.call_json_fn("double_minutes", '{"minutes": 21}')
    assert out == {"minutes": 42}


def test_validation_error_becomes_value_error(fake_core):
    with pytest.raises(ValueError, match="VALIDATION:"):
        bridge.call_json_fn("fail_validation", {})


def test_non_validation_error_string_passthrough(fake_core):
    assert bridge.call_json_fn("fail_other", {}) == "ERR: 破損"


def test_plain_return_value_passthrough(fake_core):
    assert bridge.call_json_fn("returns_plain_number", "{}") == 7


def test_unknown_function_raises_attribute_error(fake_core):
    with pytest.raises(AttributeError):
        bridge.call_json_fn("missing_fn", {})


def test_missing_core_raises_runtime_error(monkeypatch):
    monkeypatch.setattr(bridge, "_rust_core", None)
    with pytest.raises(RuntimeError):
        bridge.call_json_fn("echo_json", {})


def test_to_json_str_keeps_str_and_nan_guard():
    assert bridge._to_json_str('{"x":1}') == '{"x":1}'
    assert bridge._to_json_str({"x": 1}) == '{"x": 1}'
    with pytest.raises(ValueError):
        bridge._to_json_str(float("nan"))
