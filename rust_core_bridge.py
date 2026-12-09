"""Transparent PyO3 bridge to `hoikuict_core` with safe Python fallback."""
from __future__ import annotations

import json
from typing import Any

try:
    import hoikuict_core as _rust_core  # type: ignore[import-not-found]

    HOIKUICT_CORE_AVAILABLE = True
except ImportError:
    _rust_core = None
    HOIKUICT_CORE_AVAILABLE = False


def get_core():
    return _rust_core


def _to_json_str(payload: Any) -> str:
    """PyO3 へ渡す前の JSON 文字列化（str はそのまま通す）。"""
    if isinstance(payload, str):
        return payload
    return json.dumps(payload, ensure_ascii=False, allow_nan=False)


def call_json_fn(fn_name: str, payload: Any) -> Any:
    """Rust の JSON 入出力関数を呼び出し、結果を Python オブジェクトへ変換する共通ヘルパー。

    - ``payload`` は dict / list / JSON 文字列どちらでも可（dict/list はシリアライズ）。
    - Rust 側 ``Err("VALIDATION: ...")`` は ``ValueError("VALIDATION: ...")`` へ変換する。
    - 戻り値が JSON 文字列のときはデシリアライズして返す（失敗時は生の値）。
    """
    if _rust_core is None:
        raise RuntimeError("hoikuict_core is not available; use Python fallback instead")
    fn = getattr(_rust_core, fn_name, None)
    if fn is None:
        raise AttributeError(f"hoikuict_core has no function named {fn_name!r}")
    raw = fn(_to_json_str(payload))
    if isinstance(raw, str):
        if raw.startswith("VALIDATION:"):
            raise ValueError(raw)
        try:
            return json.loads(raw)
        except (TypeError, ValueError):
            return raw
    return raw
