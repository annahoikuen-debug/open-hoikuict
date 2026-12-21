"""shift_ops（Rust hoikuict_core）と Python 実装の等価テスト（Phase R4: R4-26）。

Rust 側 ``shift_ops_*_json`` 関数群が open-hoikuict の Python 実装
（``shift_schedule.bridge`` / ``shift_schedule.services.*``）と完全一致することを検証する。
- age_class_on          ⇔ shift_schedule/bridge.py（AgeClass.from_birth_date）
- detect_day_gaps       ⇔ shift_schedule/services/gap_detector.py
- compute_plan_diff     ⇔ shift_schedule/services/diff_review.py
- calculate_monthly_holiday_target ⇔ shift_schedule/services/duty_patterns.py
- compute_suggestion_id ⇔ shift_schedule/services/diagnostics_service.py
Rust core が利用できない環境ではスキップする。
"""

from __future__ import annotations

import calendar
import hashlib
import json
import sys
from datetime import date
from pathlib import Path
from typing import Any

import pytest

# open-hoikuict ルートを sys.path に追加（bridge / services の import 用）
OPENICT_ROOT = Path(__file__).resolve().parents[2]
if str(OPENICT_ROOT) not in sys.path:
    sys.path.insert(0, str(OPENICT_ROOT))

from shift_schedule.bridge import age_class_on as py_age_class_on  # noqa: E402
from shift_schedule.services.diagnostics_service import (  # noqa: E402
    compute_suggestion_id as py_compute_suggestion_id,
)
from shift_schedule.services.gap_detector import (  # noqa: E402
    _cell_covers_slot,
    _parse_time_range,
)

try:  # pragma: no cover - 環境依存
    import hoikuict_core  # type: ignore

    HAS_RUST = hasattr(hoikuict_core, "shift_ops_age_class_on_json")
except ImportError:  # pragma: no cover
    hoikuict_core = None  # type: ignore
    HAS_RUST = False

requires_rust = pytest.mark.skipif(
    not HAS_RUST, reason="hoikuict_core (Rust) に shift_ops 関数がありません"
)

# ============================================================================
# Python 側ヘルパー（DB に依存しない純粋関数の再現）
# ============================================================================

# diff_review.compute_plan_diff（Python 実装の純粋部分）
PY_OFF_STATES = ("OFF", "unspecified")
PY_ACTIVE_STATES = ("WORK", "BREAK", "specified")


def py_compute_plan_diff(
    existing_cells: list[dict[str, str]],
    proposal_cells: list[dict[str, str]],
) -> dict[str, Any]:
    existing_map = {
        (c["staff_user_id"], c["target_date"], c["slot_label"]): c["cell_state"]
        for c in existing_cells
    }
    proposal_map = {
        (c["staff_user_id"], c["target_date"], c["slot_label"]): c["cell_state"]
        for c in proposal_cells
    }
    all_keys = set(existing_map.keys()) | set(proposal_map.keys())
    added: list[dict[str, str]] = []
    removed: list[dict[str, str]] = []
    modified: list[dict[str, str]] = []
    unchanged_count = 0
    affected_staff: set[str] = set()
    for sid, dt_str, slot in sorted(all_keys):
        old_state = existing_map.get((sid, dt_str, slot), "OFF")
        new_state = proposal_map.get((sid, dt_str, slot), "OFF")
        if old_state == new_state:
            unchanged_count += 1
            continue
        affected_staff.add(sid)
        item = {
            "staff_user_id": sid,
            "target_date": dt_str,
            "slot_label": slot,
            "old_state": old_state,
            "new_state": new_state,
        }
        if old_state in PY_OFF_STATES and new_state in PY_ACTIVE_STATES:
            added.append(item)
        elif old_state in PY_ACTIVE_STATES and new_state in PY_OFF_STATES:
            removed.append(item)
        else:
            modified.append(item)
    return {
        "added_count": len(added),
        "removed_count": len(removed),
        "modified_count": len(modified),
        "unchanged_count": unchanged_count,
        "total_proposals": len(proposal_cells),
        "affected_staff_count": len(affected_staff),
        "affected_staff_ids": sorted(affected_staff),
        "added": added,
        "removed": removed,
        "modified": modified,
    }


def py_calculate_monthly_holiday_target(
    target_month: str, closed_days: set[date]
) -> int:
    """duty_patterns.calculate_monthly_holiday_target の DB 非依存部分。"""
    year, month = map(int, target_month.split("-"))
    num_days = calendar.monthrange(year, month)[1]
    holidays = 0
    for day in range(1, num_days + 1):
        d = date(year, month, day)
        if d.weekday() == 6 or d in closed_days:
            holidays += 1
    return max(holidays, 8)


# gap_detector.detect_day_gap の純粋部分（placeable フィルタ・ユニーク職員数）
def py_detect_day_gaps(
    target_date: str,
    requirements: list[dict[str, Any]],
    cells: list[dict[str, Any]],
) -> list[dict[str, Any]]:
    warnings: list[dict[str, Any]] = []
    for req in requirements:
        covering: set[str] = set()
        for c in cells:
            if not c.get("placeable", True):
                continue
            label = c["slot_label"].strip()
            slot_label = req["slot_label"]
            covers = False
            if label == slot_label:
                covers = True
            elif _parse_time_range(label) is not None:
                rng = _parse_time_range(label)
                assert rng is not None
                c_start_d, c_end_d = rng
                c_start = c_start_d.hour * 60 + c_start_d.minute
                c_end = c_end_d.hour * 60 + c_end_d.minute
                slot_s_h, slot_s_m = req["slot_start"]
                slot_e_h, slot_e_m = req["slot_end"]
                slot_s = slot_s_h * 60 + slot_s_m
                slot_e = slot_e_h * 60 + slot_e_m
                covers = c_start < slot_e and c_end > slot_s
            else:
                covers = True  # レガシーラベル → 在勤扱い
            if covers:
                covering.add(c["staff_user_id"])
        actual = len(covering)
        if actual < req["needed_staff"]:
            shortfall = req["needed_staff"] - actual
            warnings.append(
                {
                    "target_date": target_date,
                    "slot_label": slot_label,
                    "required_count": req["needed_staff"],
                    "actual_count": actual,
                    "shortfall": shortfall,
                    "message": (
                        f"{target_date} {slot_label}: "
                        f"保育士が {shortfall}名 不足しています "
                        f"(必要 {req['needed_staff']}名 / 配置 {actual}名)"
                    ),
                }
            )
    return warnings


def _call_rust(rust: Any, fn_name: str, payload: dict[str, Any]) -> Any:
    return json.loads(getattr(rust, fn_name)(json.dumps(payload, ensure_ascii=False)))


# ============================================================================
# 等価テスト
# ============================================================================


@requires_rust
class TestAgeClassEquivalence:
    """age_class_on の等価性（bridge.py ⇔ shift_ops_age_class_on_json）。"""

    @pytest.mark.parametrize(
        ("target", "birth"),
        [
            ("2026-05-01", "2026-04-02"),
            ("2026-05-01", "2025-04-01"),
            ("2026-05-01", "2024-04-02"),
            ("2026-05-01", "2024-04-01"),
            ("2026-04-01", "2023-04-02"),
            ("2026-01-10", "2023-04-02"),
            ("2026-03-31", "2023-04-02"),
            ("2026-05-01", "2020-04-02"),
            ("2026-05-01", "2027-01-01"),
        ],
    )
    def test_年齢区分が一致(self, rust_core, target: str, birth: str) -> None:
        if isinstance(rust_core, str):
            pytest.skip(rust_core)
        out = _call_rust(
            rust_core,
            "shift_ops_age_class_on_json",
            {"target_date": target, "birth_date": birth},
        )
        expected = py_age_class_on(
            date.fromisoformat(target), date.fromisoformat(birth)
        )
        assert out["age_class"] == expected.value

    def test_生年月日なしは0歳児(self, rust_core) -> None:
        if isinstance(rust_core, str):
            pytest.skip(rust_core)
        out = _call_rust(
            rust_core,
            "shift_ops_age_class_on_json",
            {"target_date": "2026-05-01", "birth_date": None},
        )
        assert out["age_class"] == py_age_class_on(date(2026, 5, 1), None).value


@requires_rust
class TestDetectDayGapsEquivalence:
    """detect_day_gaps の等価性（gap_detector.py ⇔ shift_ops_detect_day_gaps_json）。"""

    def test_不足なし(self, rust_core) -> None:
        if isinstance(rust_core, str):
            pytest.skip(rust_core)
        reqs = [
            {
                "slot_label": "07:00-07:30",
                "slot_start": [7, 0],
                "slot_end": [7, 30],
                "needed_staff": 1,
            }
        ]
        cells = [
            {"staff_user_id": "s1", "slot_label": "07:00-09:00", "placeable": True}
        ]
        rust = _call_rust(
            rust_core,
            "shift_ops_detect_day_gaps_json",
            {"target_date": "2026-12-14", "requirements": reqs, "cells": cells},
        )
        assert rust["warnings"] == py_detect_day_gaps("2026-12-14", reqs, cells)

    def test_不足あり_同題職員は1人換算(self, rust_core) -> None:
        if isinstance(rust_core, str):
            pytest.skip(rust_core)
        reqs = [
            {
                "slot_label": "07:00-07:30",
                "slot_start": [7, 0],
                "slot_end": [7, 30],
                "needed_staff": 3,
            }
        ]
        cells = [
            {"staff_user_id": "s1", "slot_label": "07:00-09:00", "placeable": True},
            {"staff_user_id": "s1", "slot_label": "07:30-08:00", "placeable": True},
            {"staff_user_id": "s2", "slot_label": "早番", "placeable": True},
            {"staff_user_id": "s3", "slot_label": "07:00-09:00", "placeable": False},
        ]
        rust = _call_rust(
            rust_core,
            "shift_ops_detect_day_gaps_json",
            {"target_date": "2026-12-14", "requirements": reqs, "cells": cells},
        )
        expected = py_detect_day_gaps("2026-12-14", reqs, cells)
        assert rust["warnings"] == expected
        assert len(rust["warnings"]) == 1
        assert rust["warnings"][0]["actual_count"] == 2

    def test_時間帯ラベルの重複判定が_cell_covers_slotと一致(self, rust_core) -> None:
        if isinstance(rust_core, str):
            pytest.skip(rust_core)
        # Python の _parse_time_range / _cell_covers_slot と直接比較
        assert rust_core is not None
        pairs = [
            ("07:00-09:00", "08:30-09:00"),
            ("09:00-10:00", "07:00-07:30"),
            ("07:00〜09:00", "08:30-09:00"),
            ("早番", "07:00-07:30"),
            ("WORK", "07:00-07:30"),
        ]
        for cell_label, slot_label in pairs:
            slot_start, slot_end = _parse_time_range(slot_label)  # type: ignore[misc]
            py_covered = _cell_covers_slot(
                cell_label, slot_label, slot_start, slot_end, {}
            )
            s_h, s_m = slot_start.hour, slot_start.minute
            e_h, e_m = slot_end.hour, slot_end.minute
            reqs = [
                {
                    "slot_label": slot_label,
                    "slot_start": [s_h, s_m],
                    "slot_end": [e_h, e_m],
                    "needed_staff": 1,
                }
            ]
            cells = [
                {"staff_user_id": "s1", "slot_label": cell_label, "placeable": True}
            ]
            rust = _call_rust(
                rust_core,
                "shift_ops_detect_day_gaps_json",
                {"target_date": "2026-12-14", "requirements": reqs, "cells": cells},
            )
            # Python でカバーされるなら Rust も警告なし、カバーされないなら警告あり
            assert (len(rust["warnings"]) == 0) == py_covered, (cell_label, slot_label)


@requires_rust
class TestComputePlanDiffEquivalence:
    """compute_plan_diff の等価性（diff_review.py ⇔ shift_ops_compute_plan_diff_json）。"""

    def test_追加_削除_変更の分類が一致(self, rust_core) -> None:
        if isinstance(rust_core, str):
            pytest.skip(rust_core)
        existing = [
            {
                "staff_user_id": "s1",
                "target_date": "2026-12-14",
                "slot_label": "07:00-07:30",
                "cell_state": "WORK",
            },
            {
                "staff_user_id": "s2",
                "target_date": "2026-12-14",
                "slot_label": "07:00-07:30",
                "cell_state": "WORK",
            },
            {
                "staff_user_id": "s3",
                "target_date": "2026-12-14",
                "slot_label": "07:00-07:30",
                "cell_state": "BREAK",
            },
        ]
        proposal = [
            {
                "staff_user_id": "s1",
                "target_date": "2026-12-14",
                "slot_label": "07:00-07:30",
                "cell_state": "OFF",
            },
            {
                "staff_user_id": "s1",
                "target_date": "2026-12-14",
                "slot_label": "08:00-08:30",
                "cell_state": "WORK",
            },
            {
                "staff_user_id": "s2",
                "target_date": "2026-12-14",
                "slot_label": "07:00-07:30",
                "cell_state": "unspecified",
            },
            {
                "staff_user_id": "s3",
                "target_date": "2026-12-14",
                "slot_label": "07:00-07:30",
                "cell_state": "WORK",
            },
            {
                "staff_user_id": "s4",
                "target_date": "2026-12-14",
                "slot_label": "07:00-07:30",
                "cell_state": "WORK",
            },
        ]
        out = _call_rust(
            rust_core,
            "shift_ops_compute_plan_diff_json",
            {"existing_cells": existing, "proposal_cells": proposal},
        )
        expected = py_compute_plan_diff(existing, proposal)
        for key in (
            "added_count",
            "removed_count",
            "modified_count",
            "unchanged_count",
            "total_proposals",
            "affected_staff_count",
            "affected_staff_ids",
            "added",
            "removed",
            "modified",
        ):
            assert out[key] == expected[key], key

    def test_既存のみのキーは削除扱い(self, rust_core) -> None:
        if isinstance(rust_core, str):
            pytest.skip(rust_core)
        existing = [
            {
                "staff_user_id": "s1",
                "target_date": "2026-12-14",
                "slot_label": "07:00-07:30",
                "cell_state": "WORK",
            }
        ]
        out = _call_rust(
            rust_core,
            "shift_ops_compute_plan_diff_json",
            {"existing_cells": existing, "proposal_cells": []},
        )
        expected = py_compute_plan_diff(existing, [])
        assert out["removed_count"] == expected["removed_count"] == 1
        assert out["removed"][0]["new_state"] == "OFF"


@requires_rust
class TestMonthlyHolidayTargetEquivalence:
    """calculate_monthly_holiday_target の等価性（duty_patterns.py ⇔ Rust）。"""

    @pytest.mark.parametrize(
        ("month", "closed"),
        [
            ("2026-12", []),
            ("2026-12", ["2026-12-06", "2026-12-24"]),
            ("2026-02", []),
            (
                "2026-02",
                ["2026-02-02", "2026-02-03", "2026-02-04", "2026-02-05", "2026-02-06"],
            ),
            ("2027-01", ["2027-01-01", "2027-01-02", "2027-01-11"]),
        ],
    )
    def test_公休日数が一致(self, rust_core, month: str, closed: list[str]) -> None:
        if isinstance(rust_core, str):
            pytest.skip(rust_core)
        out = _call_rust(
            rust_core,
            "shift_ops_monthly_holiday_target_json",
            {"target_month": month, "closed_days": closed},
        )
        expected = py_calculate_monthly_holiday_target(
            month, {date.fromisoformat(d) for d in closed}
        )
        assert out["holiday_target"] == expected


@requires_rust
class TestSuggestionIdEquivalence:
    """compute_suggestion_id の等価性（diagnostics_service.py ⇔ Rust）。"""

    @pytest.mark.parametrize(
        ("stype", "target", "ids"),
        [
            ("SHIFT_REQUEST_CONCESSION", "2026-12-14", ["s1", "s2"]),
            ("SHIFT_REQUEST_CONCESSION", "2026-12-14", ["s2", "s1"]),  # 順序非依存
            ("EXTERNAL_OR_OVERTIME", "2026-12-15", []),
            ("T", "2026-12-14", ["abc"]),
        ],
    )
    def test_提案IDが一致(
        self, rust_core, stype: str, target: str, ids: list[str]
    ) -> None:
        if isinstance(rust_core, str):
            pytest.skip(rust_core)
        out = _call_rust(
            rust_core,
            "shift_ops_suggestion_id_json",
            {"suggestion_type": stype, "target_date": target, "action_staff_ids": ids},
        )
        expected = py_compute_suggestion_id(stype, target, ids)
        assert out["suggestion_id"] == expected

    def test_ハッシュ直接比較(self, rust_core) -> None:
        if isinstance(rust_core, str):
            pytest.skip(rust_core)
        raw = "T|2026-12-14|s1,s2"
        digest = hashlib.sha256(raw.encode("utf-8")).hexdigest()[:16]
        assert digest == "913779e642eba7d5"
        out = _call_rust(
            rust_core,
            "shift_ops_suggestion_id_json",
            {
                "suggestion_type": "T",
                "target_date": "2026-12-14",
                "action_staff_ids": ["s1", "s2"],
            },
        )
        assert out["suggestion_id"] == f"sg_{digest}"
