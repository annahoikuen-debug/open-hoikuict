"""Transparent PyO3 bridge to `hoikuict_core` with safe Python fallback."""

from __future__ import annotations

import json
import os
from typing import Any

try:
    import hoikuict_core as _rust_core

    HOIKUICT_CORE_AVAILABLE = True
except ImportError:
    _rust_core = None
    HOIKUICT_CORE_AVAILABLE = False


# 環境変数 HOIKUICT_REQUIRE_RUST_CORE=1 で厳格モードを有効化
HOIKUICT_REQUIRE_RUST_CORE = os.environ.get("HOIKUICT_REQUIRE_RUST_CORE", "0") == "1"


def get_core() -> Any:
    """PyO3 コアモジュールを返す（利用不可時は None）。"""
    return _rust_core


# 他のモジュールからインポートされるエイリアス
_get_rust_core = get_core


def verify_rust_core_requirement() -> None:
    """Rust コアが必須であることを検証する。

    環境変数 ``HOIKUICT_REQUIRE_RUST_CORE=1`` が設定されている場合、
    ``hoikuict_core`` がロードできていないときは ``RuntimeError`` を送出する。
    これは起動時の厳格モードチェック用。
    """
    if HOIKUICT_REQUIRE_RUST_CORE and _rust_core is None:
        raise RuntimeError(
            "HOIKUICT_REQUIRE_RUST_CORE=1 が設定されていますが、hoikuict_core がロードできません。"
        )


def _to_json_str(payload: Any) -> str:
    """PyO3 へ渡す前の JSON 文字列化（str はそのまま通す）。"""
    if isinstance(payload, str):
        return payload
    return json.dumps(payload, ensure_ascii=False, allow_nan=False)


def call_str_fn(fn_name: str, payload: Any) -> str:
    """Rust の「生の文字列を返す」関数（全銀レコード等）を呼び出し、戻り値を JSON 解釈せずそのまま返す。

    `call_json_fn` は戻り値を ``json.loads`` するため、「9」+ 空白や「8」+ 数字だけの
    固定長レコードが整数に化けてしまう。文字列そのものを返す関数はここを使う。
    Rust 側 ``VALIDATION: ...`` は ``ValueError`` に変換する。
    """
    if _rust_core is None:
        raise RuntimeError(
            "hoikuict_core is not available; use Python fallback instead"
        )
    fn = getattr(_rust_core, fn_name, None)
    if fn is None:
        raise AttributeError(f"hoikuict_core has no function named {fn_name!r}")
    raw = fn(_to_json_str(payload))
    if not isinstance(raw, str):
        raise TypeError(
            f"{fn_name} は文字列を返すはずです（実際: {type(raw).__name__}）"
        )
    if raw.startswith("VALIDATION:"):
        raise ValueError(raw)
    return raw


def call_json_fn(fn_name: str, payload: Any) -> Any:
    """Rust の JSON 入出力関数を呼び出し、結果を Python オブジェクトへ変換する共通ヘルパー。

    - ``payload`` は dict / list / JSON 文字列どちらでも可（dict/list はシリアライズ）。
    - Rust 側 ``Err("VALIDATION: ...")`` は ``ValueError("VALIDATION: ...")`` へ変換する。
    - 戻り値が JSON 文字列のときはデシリアライズして返す（失敗時は生の値）。
    """
    if _rust_core is None:
        raise RuntimeError(
            "hoikuict_core is not available; use Python fallback instead"
        )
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
