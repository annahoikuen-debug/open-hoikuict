"""extended_care_billing_transfer の Python vs Rust 等価テスト。

- evaluate_billing_transfer_preview（純粋ロジック部、DB 非依存）

Rust コアが未導入の環境では自動スキップされる。
"""

from __future__ import annotations

import json
import sys
from pathlib import Path
from types import ModuleType

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))


@pytest.fixture(scope="module")
def core(rust_core):
    if not isinstance(rust_core, ModuleType):
        pytest.skip(str(rust_core))
    return rust_core


# ============================================================================
# Python 側等価実装（Rust evaluate_billing_transfer_preview の純粋再現）
# ============================================================================

TRANSFERABLE_STATUSES = {"confirmed", "manual_adjusted"}


def _py_evaluate_billing_transfer_preview(payload: dict) -> dict:
    """Rust evaluate_billing_transfer_preview の Python 純粋再現。"""
    errors: list[str] = []
    warnings: list[str] = []
    child_rows: list[dict] = []

    target_charge_count = 0
    target_amount = 0
    current_amount = 0

    sorted_children = sorted(payload.get("children", []), key=lambda c: c["childId"])

    for child in sorted_children:
        row_errors: list[str] = []

        if child.get("childName", "") == "":
            row_errors.append("園児情報が見つかりません。")
        if child.get("familyId") is None:
            row_errors.append("家族情報が設定されていません。")

        existing_line = child.get("existingLine")
        if existing_line is not None:
            if (
                existing_line.get("sourceType") != "extension_auto"
                or not existing_line.get("isLocked", False)
            ):
                row_errors.append("既存の転送明細の状態が不正です。")

        if child.get("manualLinesAmount", 0) > 0:
            row_errors.append(
                f"手入力の延長保育料 {child['manualLinesAmount']:,}円と競合しています。"
            )

        for charge in child.get("charges", []):
            line_id = charge.get("billingChargeLineId")
            if line_id is not None and existing_line is not None:
                if existing_line.get("id") != line_id:
                    row_errors.append("別の請求明細に転送済みの料金が含まれています。")
                    break

        charge_count = len(child.get("charges", []))
        extended_minutes = sum(c.get("extendedMinutes", 0) for c in child.get("charges", []))
        target_amount_child = sum(
            c.get("finalAmount", 0)
            for c in child.get("charges", [])
            if c.get("status") in TRANSFERABLE_STATUSES
        )
        current_amount_child = existing_line.get("amount", 0) if existing_line else 0

        existing_id = existing_line.get("id") if existing_line else None
        all_linked = existing_id is not None and all(
            c.get("billingChargeLineId") == existing_id
            for c in child.get("charges", [])
        )
        if row_errors:
            state = "転送不可"
        elif existing_line is None:
            state = "新規"
        elif target_amount_child == current_amount_child and all_linked:
            state = "変更なし"
        else:
            state = "更新"

        child_rows.append(
            {
                "child_id": child["childId"],
                "child_name": child.get("childName", ""),
                "classroom_name": child.get("classroomName", ""),
                "family_id": child.get("familyId"),
                "charge_count": charge_count,
                "extended_minutes": extended_minutes,
                "target_amount": target_amount_child,
                "current_amount": current_amount_child,
                "difference": target_amount_child - current_amount_child,
                "state": state,
                "errors": row_errors,
            }
        )

        errors.extend(row_errors)

        target_charge_count += charge_count
        target_amount += target_amount_child
        current_amount += current_amount_child

    if not child_rows and not errors:
        errors.append("転送対象の延長保育料金がありません。")

    return {
        "child_rows": child_rows,
        "errors": errors,
        "warnings": warnings,
        "target_charge_count": target_charge_count,
        "target_child_count": len(child_rows),
        "target_amount": target_amount,
        "current_amount": current_amount,
    }


# ============================================================================
# テストケース
# ============================================================================

BASE_CHARGE = {
    "finalAmount": 1000,
    "extendedMinutes": 60,
    "billingChargeLineId": None,
    "status": "confirmed",
}

BASE_LINE = {
    "amount": 1000,
    "sourceType": "extension_auto",
    "isLocked": True,
    "id": 1,
}


def _child(
    child_id: int,
    child_name: str = "テスト太郎",
    classroom_name: str = "さくら組",
    family_id: int | None = 1,
    charges: list[dict] | None = None,
    existing_line: dict | None = None,
    manual_lines_amount: int = 0,
) -> dict:
    return {
        "childId": child_id,
        "childName": child_name,
        "classroomName": classroom_name,
        "familyId": family_id,
        "charges": charges or [],
        "existingLine": existing_line,
        "manualLinesAmount": manual_lines_amount,
    }


CASES = [
    (
        "new_child",
        [_child(1, charges=[BASE_CHARGE])],
        {
            "child_rows": [
                {
                    "child_id": 1,
                    "child_name": "テスト太郎",
                    "classroom_name": "さくら組",
                    "family_id": 1,
                    "charge_count": 1,
                    "extended_minutes": 60,
                    "target_amount": 1000,
                    "current_amount": 0,
                    "difference": 1000,
                    "state": "新規",
                    "errors": [],
                }
            ],
            "errors": [],
            "warnings": [],
            "target_charge_count": 1,
            "target_child_count": 1,
            "target_amount": 1000,
            "current_amount": 0,
        },
    ),
    (
        "no_changes",
        [
            _child(
                1,
                charges=[{**BASE_CHARGE, "billingChargeLineId": 1}],
                existing_line={**BASE_LINE, "amount": 1000},
            )
        ],
        {
            "child_rows": [
                {
                    "child_id": 1,
                    "child_name": "テスト太郎",
                    "classroom_name": "さくら組",
                    "family_id": 1,
                    "charge_count": 1,
                    "extended_minutes": 60,
                    "target_amount": 1000,
                    "current_amount": 1000,
                    "difference": 0,
                    "state": "変更なし",
                    "errors": [],
                }
            ],
            "errors": [],
            "warnings": [],
            "target_charge_count": 1,
            "target_child_count": 1,
            "target_amount": 1000,
            "current_amount": 1000,
        },
    ),
    (
        "update",
        [
            _child(
                1,
                charges=[{**BASE_CHARGE, "finalAmount": 1500}],
                existing_line={**BASE_LINE, "amount": 1000},
            )
        ],
        {
            "child_rows": [
                {
                    "child_id": 1,
                    "child_name": "テスト太郎",
                    "classroom_name": "さくら組",
                    "family_id": 1,
                    "charge_count": 1,
                    "extended_minutes": 60,
                    "target_amount": 1500,
                    "current_amount": 1000,
                    "difference": 500,
                    "state": "更新",
                    "errors": [],
                }
            ],
            "errors": [],
            "warnings": [],
            "target_charge_count": 1,
            "target_child_count": 1,
            "target_amount": 1500,
            "current_amount": 1000,
        },
    ),
    (
        "manual_line_conflict",
        [
            _child(
                1,
                charges=[BASE_CHARGE],
                existing_line={**BASE_LINE, "amount": 1000},
                manual_lines_amount=500,
            )
        ],
        {
            "child_rows": [
                {
                    "child_id": 1,
                    "child_name": "テスト太郎",
                    "classroom_name": "さくら組",
                    "family_id": 1,
                    "charge_count": 1,
                    "extended_minutes": 60,
                    "target_amount": 1000,
                    "current_amount": 1000,
                    "difference": 0,
                    "state": "転送不可",
                    "errors": ["手入力の延長保育料 500円と競合しています。"],
                }
            ],
            "errors": ["手入力の延長保育料 500円と競合しています。"],
            "warnings": [],
            "target_charge_count": 1,
            "target_child_count": 1,
            "target_amount": 1000,
            "current_amount": 1000,
        },
    ),
    (
        "existing_line_invalid_state",
        [
            _child(
                1,
                charges=[BASE_CHARGE],
                existing_line={**BASE_LINE, "sourceType": "manual", "isLocked": False},
            )
        ],
        {
            "child_rows": [
                {
                    "child_id": 1,
                    "child_name": "テスト太郎",
                    "classroom_name": "さくら組",
                    "family_id": 1,
                    "charge_count": 1,
                    "extended_minutes": 60,
                    "target_amount": 1000,
                    "current_amount": 1000,
                    "difference": 0,
                    "state": "転送不可",
                    "errors": ["既存の転送明細の状態が不正です。"],
                }
            ],
            "errors": ["既存の転送明細の状態が不正です。"],
            "warnings": [],
            "target_charge_count": 1,
            "target_child_count": 1,
            "target_amount": 1000,
            "current_amount": 1000,
        },
    ),
    (
        "missing_family_info",
        [
            _child(1, family_id=None, charges=[BASE_CHARGE])
        ],
        {
            "child_rows": [
                {
                    "child_id": 1,
                    "child_name": "テスト太郎",
                    "classroom_name": "さくら組",
                    "family_id": None,
                    "charge_count": 1,
                    "extended_minutes": 60,
                    "target_amount": 1000,
                    "current_amount": 0,
                    "difference": 1000,
                    "state": "転送不可",
                    "errors": ["家族情報が設定されていません。"],
                }
            ],
            "errors": ["家族情報が設定されていません。"],
            "warnings": [],
            "target_charge_count": 1,
            "target_child_count": 1,
            "target_amount": 1000,
            "current_amount": 0,
        },
    ),
    (
        "empty_input",
        [],
        {
            "child_rows": [],
            "errors": ["転送対象の延長保育料金がありません。"],
            "warnings": [],
            "target_charge_count": 0,
            "target_child_count": 0,
            "target_amount": 0,
            "current_amount": 0,
        },
    ),
    (
        "excluded_charges_not_counted",
        [
            _child(
                1,
                charges=[
                    {**BASE_CHARGE, "status": "draft", "finalAmount": 500},
                    {**BASE_CHARGE, "status": "excluded", "finalAmount": 300},
                    {**BASE_CHARGE, "status": "confirmed", "finalAmount": 1000},
                ],
            )
        ],
        {
            "child_rows": [
                {
                    "child_id": 1,
                    "child_name": "テスト太郎",
                    "classroom_name": "さくら組",
                    "family_id": 1,
                    "charge_count": 3,
                    "extended_minutes": 180,
                    "target_amount": 1000,
                    "current_amount": 0,
                    "difference": 1000,
                    "state": "新規",
                    "errors": [],
                }
            ],
            "errors": [],
            "warnings": [],
            "target_charge_count": 3,
            "target_child_count": 1,
            "target_amount": 1000,
            "current_amount": 0,
        },
    ),
    (
        "multiple_children_sorted",
        [
            _child(3, child_name="子C", charges=[BASE_CHARGE]),
            _child(1, child_name="子A", charges=[BASE_CHARGE]),
            _child(2, child_name="子B", charges=[BASE_CHARGE]),
        ],
        {
            "child_rows": [
                {
                    "child_id": 1,
                    "child_name": "子A",
                    "classroom_name": "さくら組",
                    "family_id": 1,
                    "charge_count": 1,
                    "extended_minutes": 60,
                    "target_amount": 1000,
                    "current_amount": 0,
                    "difference": 1000,
                    "state": "新規",
                    "errors": [],
                },
                {
                    "child_id": 2,
                    "child_name": "子B",
                    "classroom_name": "さくら組",
                    "family_id": 1,
                    "charge_count": 1,
                    "extended_minutes": 60,
                    "target_amount": 1000,
                    "current_amount": 0,
                    "difference": 1000,
                    "state": "新規",
                    "errors": [],
                },
                {
                    "child_id": 3,
                    "child_name": "子C",
                    "classroom_name": "さくら組",
                    "family_id": 1,
                    "charge_count": 1,
                    "extended_minutes": 60,
                    "target_amount": 1000,
                    "current_amount": 0,
                    "difference": 1000,
                    "state": "新規",
                    "errors": [],
                },
            ],
            "errors": [],
            "warnings": [],
            "target_charge_count": 3,
            "target_child_count": 3,
            "target_amount": 3000,
            "current_amount": 0,
        },
    ),
    (
        "transfer_to_different_line",
        [
            _child(
                1,
                charges=[{**BASE_CHARGE, "billingChargeLineId": 99}],
                existing_line={**BASE_LINE, "id": 1, "amount": 1000},
            )
        ],
        {
            "child_rows": [
                {
                    "child_id": 1,
                    "child_name": "テスト太郎",
                    "classroom_name": "さくら組",
                    "family_id": 1,
                    "charge_count": 1,
                    "extended_minutes": 60,
                    "target_amount": 1000,
                    "current_amount": 1000,
                    "difference": 0,
                    "state": "転送不可",
                    "errors": ["別の請求明細に転送済みの料金が含まれています。"],
                }
            ],
            "errors": ["別の請求明細に転送済みの料金が含まれています。"],
            "warnings": [],
            "target_charge_count": 1,
            "target_child_count": 1,
            "target_amount": 1000,
            "current_amount": 1000,
        },
    ),
    (
        "missing_child_name",
        [
            _child(1, child_name="", charges=[BASE_CHARGE])
        ],
        {
            "child_rows": [
                {
                    "child_id": 1,
                    "child_name": "",
                    "classroom_name": "さくら組",
                    "family_id": 1,
                    "charge_count": 1,
                    "extended_minutes": 60,
                    "target_amount": 1000,
                    "current_amount": 0,
                    "difference": 1000,
                    "state": "転送不可",
                    "errors": ["園児情報が見つかりません。"],
                }
            ],
            "errors": ["園児情報が見つかりません。"],
            "warnings": [],
            "target_charge_count": 1,
            "target_child_count": 1,
            "target_amount": 1000,
            "current_amount": 0,
        },
    ),
]


@pytest.mark.parametrize("case_name,children,expected", CASES, ids=[c[0] for c in CASES])
def test_transfer_preview_matches_python(core, case_name, children, expected):
    """Rust evaluate_billing_transfer_preview_json と Python 実装が一致することを確認。"""
    payload = {"children": children}
    payload_json = json.dumps(payload, ensure_ascii=False)

    rust_raw = core.extended_care_evaluate_billing_transfer_preview_json(payload_json)
    rust_result = json.loads(rust_raw)

    py_result = _py_evaluate_billing_transfer_preview(payload)

    assert rust_result == py_result, f"ケース '{case_name}' で不一致"


def test_transfer_preview_invalid_json(core):
    """不正な JSON 入力に対してエラーが返ることを確認。"""
    with pytest.raises(Exception) as exc_info:
        core.extended_care_evaluate_billing_transfer_preview_json("{invalid json")
    msg = str(exc_info.value)
    assert "VALIDATION:" in msg
