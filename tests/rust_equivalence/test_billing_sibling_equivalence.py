"""billing_sibling_service の Python vs Rust 等価テスト。

DB に依存しないよう、Python 側ロジック（在園フィルタ→ソート→順位付与）を
純粋関数として再現し、Rust 実装 `billing_evaluate_sibling_ranks_json` と比較する。
"""

from __future__ import annotations

import json
import sys
from calendar import monthrange
from datetime import date
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))


@pytest.fixture(scope="module")
def core(rust_core):
    if isinstance(rust_core, str):
        pytest.skip(rust_core)
    return rust_core


def _py_evaluate(children: list[dict], target_month: str) -> list[dict]:
    """billing_sibling_service.evaluate_family_sibling_ranks の DB 以外を再現。"""
    year, month = (int(p) for p in target_month.split("-"))
    month_start = date(year, month, 1)
    month_end = date(year, month, monthrange(year, month)[1])

    active = []
    for c in children:
        enrollment = (
            date.fromisoformat(c["enrollment_date"])
            if c.get("enrollment_date")
            else None
        )
        withdrawal = (
            date.fromisoformat(c["withdrawal_date"])
            if c.get("withdrawal_date")
            else None
        )
        if enrollment and enrollment > month_end:
            continue
        if withdrawal and withdrawal < month_start:
            continue
        active.append({**c, "enrollment": enrollment, "withdrawal": withdrawal})

    active.sort(
        key=lambda c: (
            date.fromisoformat(c["birth_date"]) if c.get("birth_date") else date.max,
            c["child_id"],
        )
    )

    results = []
    total = len(active)
    for rank_idx, c in enumerate(active, start=1):
        base = {
            "child_id": c["child_id"],
            "birth_date": c["birth_date"] if c.get("birth_date") else "",
        }
        if total <= 1:
            results.append(
                {
                    **base,
                    "rank": 1,
                    "rank_label": "単身在園（対象外）",
                    "discount_type": "none",
                    "discount_percentage": 0,
                    "reason": "同月在園兄弟なし",
                }
            )
        elif rank_idx == 1:
            results.append(
                {
                    **base,
                    "rank": 1,
                    "rank_label": "第1子（基準児）",
                    "discount_type": "none",
                    "discount_percentage": 0,
                    "reason": "多子軽減 基準児（全額）",
                }
            )
        elif rank_idx == 2:
            results.append(
                {
                    **base,
                    "rank": 2,
                    "rank_label": "第2子",
                    "discount_type": "percentage",
                    "discount_percentage": 50,
                    "reason": "多子軽減 第2子（50%免除）",
                }
            )
        else:
            results.append(
                {
                    **base,
                    "rank": rank_idx,
                    "rank_label": f"第{rank_idx}子",
                    "discount_type": "full",
                    "discount_percentage": 100,
                    "reason": f"多子軽減 第{rank_idx}子以降（全額無償）",
                }
            )
    return results


def _rust_evaluate(core, children: list[dict], target_month: str) -> list[dict]:
    payload = json.dumps(
        {"target_month": target_month, "children": children}, ensure_ascii=False
    )
    return json.loads(core.billing_evaluate_sibling_ranks_json(payload))


SCENARIOS = [
    # (ラベル, 園児リスト, 対象月)
    (
        "single",
        [
            {
                "child_id": 1,
                "birth_date": "2022-01-01",
                "enrollment_date": "2025-04-01",
                "withdrawal_date": None,
            },
        ],
        "2026-04",
    ),
    (
        "two_siblings",
        [
            {
                "child_id": 1,
                "birth_date": "2022-01-01",
                "enrollment_date": "2025-04-01",
                "withdrawal_date": None,
            },
            {
                "child_id": 2,
                "birth_date": "2021-06-01",
                "enrollment_date": "2025-04-01",
                "withdrawal_date": None,
            },
        ],
        "2026-04",
    ),
    (
        "twins_same_birthdate",
        [
            {
                "child_id": 7,
                "birth_date": "2022-01-01",
                "enrollment_date": "2025-04-01",
                "withdrawal_date": None,
            },
            {
                "child_id": 3,
                "birth_date": "2022-01-01",
                "enrollment_date": "2025-04-01",
                "withdrawal_date": None,
            },
        ],
        "2026-04",
    ),
    (
        "three_children",
        [
            {
                "child_id": 3,
                "birth_date": "2023-01-01",
                "enrollment_date": "2025-04-01",
                "withdrawal_date": None,
            },
            {
                "child_id": 1,
                "birth_date": "2021-01-01",
                "enrollment_date": "2025-04-01",
                "withdrawal_date": None,
            },
            {
                "child_id": 2,
                "birth_date": "2022-01-01",
                "enrollment_date": "2025-04-01",
                "withdrawal_date": None,
            },
        ],
        "2026-04",
    ),
    (
        "withdrawn_before_month",
        [
            {
                "child_id": 1,
                "birth_date": "2021-01-01",
                "enrollment_date": "2025-04-01",
                "withdrawal_date": "2026-03-31",
            },
            {
                "child_id": 2,
                "birth_date": "2022-01-01",
                "enrollment_date": "2025-04-01",
                "withdrawal_date": None,
            },
        ],
        "2026-04",
    ),
    (
        "mid_month_withdrawal_still_active",
        [
            {
                "child_id": 1,
                "birth_date": "2021-01-01",
                "enrollment_date": "2025-04-01",
                "withdrawal_date": "2026-04-15",
            },
            {
                "child_id": 2,
                "birth_date": "2022-01-01",
                "enrollment_date": "2025-04-01",
                "withdrawal_date": None,
            },
        ],
        "2026-04",
    ),
    (
        "enrollment_after_month",
        [
            {
                "child_id": 1,
                "birth_date": "2021-01-01",
                "enrollment_date": "2026-05-01",
                "withdrawal_date": None,
            },
            {
                "child_id": 2,
                "birth_date": "2022-01-01",
                "enrollment_date": "2025-04-01",
                "withdrawal_date": None,
            },
        ],
        "2026-04",
    ),
    (
        "missing_birthdate",
        [
            {
                "child_id": 9,
                "birth_date": None,
                "enrollment_date": "2025-04-01",
                "withdrawal_date": None,
            },
            {
                "child_id": 1,
                "birth_date": "2022-01-01",
                "enrollment_date": "2025-04-01",
                "withdrawal_date": None,
            },
        ],
        "2026-04",
    ),
    (
        "four_children_leap_feb",
        [
            {
                "child_id": 4,
                "birth_date": "2024-02-29",
                "enrollment_date": "2025-04-01",
                "withdrawal_date": None,
            },
            {
                "child_id": 2,
                "birth_date": "2022-01-01",
                "enrollment_date": "2025-04-01",
                "withdrawal_date": None,
            },
            {
                "child_id": 1,
                "birth_date": "2021-01-01",
                "enrollment_date": "2025-04-01",
                "withdrawal_date": None,
            },
            {
                "child_id": 3,
                "birth_date": "2023-01-01",
                "enrollment_date": "2025-04-01",
                "withdrawal_date": None,
            },
        ],
        "2028-02",
    ),
]


@pytest.mark.parametrize(
    "label,children,target_month", SCENARIOS, ids=[s[0] for s in SCENARIOS]
)
def test_sibling_ranks_match_python(core, label, children, target_month):
    expected = _py_evaluate(children, target_month)
    got = _rust_evaluate(core, children, target_month)
    assert len(got) == len(expected)
    for e, g in zip(expected, got):
        assert g["child_id"] == e["child_id"]
        assert g["rank"] == e["rank"]
        assert g["rank_label"] == e["rank_label"]
        assert g["discount_type"] == e["discount_type"]
        assert g["discount_percentage"] == e["discount_percentage"]
        assert g["reason"] == e["reason"]
        assert g["birth_date"] == e["birth_date"]
