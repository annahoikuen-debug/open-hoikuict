"""Rust 計算・検証コア（nushift_core）の透過ブリッジ。

コンパイル済み `nushift_core`（PyO3）が存在する場合は Rust 実装を呼び出し、
未ビルド環境では `statutory_rules.py` による純粋 Python 実装へ安全にフォールバックする。
"""

from __future__ import annotations

import json
import os
from typing import Any

from shiftai import statutory_rules

try:
    import nushift_core as _rust_core  # type: ignore[import-not-found]

    RUST_CORE_AVAILABLE = True
except ImportError:
    _rust_core = None
    RUST_CORE_AVAILABLE = False


def _is_rust_enabled() -> bool:
    """環境変数 NUSHIFT_DISABLE_RUST=1 が指定されておらず Rust コアが利用可能か。"""
    if _rust_core is None:
        return False
    return os.environ.get("NUSHIFT_DISABLE_RUST", "").strip().lower() not in (
        "1",
        "true",
        "yes",
    )


def _call_json(fn_name: str, payload: Any) -> Any | None:
    """Rust の `*_json` 関数を安全に呼び出し、パース済み結果を返す（失敗時 None）。"""
    if not _is_rust_enabled() or not hasattr(_rust_core, fn_name):
        return None
    try:
        raw = getattr(_rust_core, fn_name)(json.dumps(payload, ensure_ascii=False))
        return json.loads(raw)
    except Exception:  # noqa: BLE001 - フォールバックで Python 実装を使う
        return None


def required_break_minutes(work_minutes: int) -> int:
    if _is_rust_enabled():
        return int(_rust_core.required_break_minutes(int(work_minutes)))
    return statutory_rules.required_break_minutes(work_minutes)


def validate_staff_day(payload: dict[str, Any]) -> dict[str, Any]:
    if _is_rust_enabled():
        return json.loads(_rust_core.validate_staff_day_json(json.dumps(payload)))

    work_minutes = int(payload.get("work_minutes", 0))
    break_minutes = int(payload.get("break_minutes", 0))
    daily_hours = float(payload.get("daily_hours", 8.0))
    overtime_allowed = bool(payload.get("overtime_allowed", False))
    has_36_agreement = bool(payload.get("has_36_agreement", False))
    consecutive = int(payload.get("consecutive_work_days", 0))
    max_consecutive = int(payload.get("max_consecutive_days", 0))
    staff_id = str(payload.get("staff_id", ""))

    issues: list[dict[str, str]] = []
    req_break = statutory_rules.required_break_minutes(work_minutes)
    if work_minutes > 0 and break_minutes < req_break:
        issues.append(
            {
                "level": "error",
                "code": "STATUTORY_BREAK_SHORTAGE",
                "message": (
                    f"実働{work_minutes}分に対して休憩{break_minutes}分が不足しています"
                    f"（法定必要休憩: {req_break}分）。"
                ),
                "staff_id": staff_id,
            }
        )

    base = int(round(daily_hours * 60))
    if not overtime_allowed or not has_36_agreement:
        cap = min(base, statutory_rules.STATUTORY_DAILY_WORK_HOURS * 60)
    else:
        legal_cap = int(statutory_rules.STATUTORY_MAX_DAILY_WORK_HOURS * 60)
        cap = min(int(round(base * statutory_rules.STATUTORY_OVERTIME_MULTIPLIER)), legal_cap)

    if work_minutes > cap:
        issues.append(
            {
                "level": "error",
                "code": "DAILY_CAP_EXCEEDED",
                "message": f"1日の勤務上限（{cap}分）を{work_minutes - cap}分超過しています。",
                "staff_id": staff_id,
            }
        )

    if max_consecutive > 0 and consecutive > max_consecutive:
        issues.append(
            {
                "level": "warning",
                "code": "MAX_CONSECUTIVE_DAYS",
                "message": f"連続勤務{consecutive}日が上限（{max_consecutive}日）を超えています。",
                "staff_id": staff_id,
            }
        )

    return {
        "ok": not any(i["level"] == "error" for i in issues),
        "issues": issues,
    }


def is_standard_time_slot(payload: dict[str, Any]) -> bool | None:
    """`is_standard_time_slot_json` ラッパー（失敗時 None）。"""
    res = _call_json("is_standard_time_slot_json", payload)
    if isinstance(res, dict) and "is_standard_time" in res:
        return bool(res["is_standard_time"])
    return None


def count_children_by_slot(payload: dict[str, Any]) -> dict[str, Any] | None:
    """`count_children_by_slot_json` ラッパー（失敗時 None）。"""
    res = _call_json("count_children_by_slot_json", payload)
    return res if isinstance(res, dict) else None


def build_requirements(payload: dict[str, Any]) -> dict[str, Any] | None:
    """`build_requirements_json` ラッパー（失敗時 None）。"""
    res = _call_json("build_requirements_json", payload)
    return res if isinstance(res, dict) else None


def audit_facility(payload: dict[str, Any]) -> dict[str, Any] | None:
    """`audit_facility_json` ラッパー（失敗時 None）。"""
    res = _call_json("audit_facility_json", payload)
    return res if isinstance(res, dict) else None


def analyze_gap(payload: dict[str, Any]) -> dict[str, Any] | None:
    """`analyze_gap_json` ラッパー（失敗時 None）。"""
    res = _call_json("analyze_gap_json", payload)
    return res if isinstance(res, dict) else None


def check_violations(payload: dict[str, Any]) -> dict[str, Any] | None:
    """`check_violations_json` ラッパー（失敗時 None）。"""
    res = _call_json("check_violations_json", payload)
    return res if isinstance(res, dict) else None


def compute_fairness(payload: dict[str, Any]) -> list[dict[str, Any]] | None:
    """`compute_fairness_json` ラッパー（失敗時 None）。"""
    res = _call_json("compute_fairness_json", payload)
    return res if isinstance(res, list) else None


def compute_shift_score(payload: dict[str, Any]) -> dict[str, Any] | None:
    """`compute_shift_score_json` ラッパー（失敗時 None）。"""
    res = _call_json("compute_shift_score_json", payload)
    return res if isinstance(res, dict) else None


def validate_inputs(payload: dict[str, Any]) -> dict[str, Any] | None:
    """`validate_inputs_json` ラッパー（失敗時 None）。"""
    res = _call_json("validate_inputs_json", payload)
    return res if isinstance(res, dict) else None
