"""billing_calculation_service の Python vs Rust 等価テスト。

- count_enrolled_days（在籍日数）
- calculate_monthly_fixed_meal_fee（月額固定給食費の日割り）
- validate_charge_amount（明細金額検証）

Python 側は DB モデル非依存の純粋計算で再現し、Rust 側は PyO3 公開関数を呼ぶ。
"""

from __future__ import annotations

import sys
from datetime import date
from decimal import ROUND_CEILING, ROUND_FLOOR, ROUND_HALF_UP, Decimal
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from billing_calculation_service import (  # noqa: E402
    apply_proration_rounding,
    count_enrolled_days,
    validate_charge_amount,
)


@pytest.fixture(scope="module")
def core(rust_core):
    if isinstance(rust_core, str):
        pytest.skip(rust_core)
    return rust_core


# ============================================================================
# count_enrolled_days
# ============================================================================


class _FakeChild:
    def __init__(self, enrollment: date, withdrawal: date | None = None):
        self.enrollment_date = enrollment
        self.withdrawal_date = withdrawal


@pytest.mark.parametrize(
    "enrollment,withdrawal,ps,pe",
    [
        ("2026-04-01", None, "2026-04-01", "2026-04-30"),
        ("2026-04-11", None, "2026-04-01", "2026-04-30"),
        ("2026-04-01", "2026-04-10", "2026-04-01", "2026-04-30"),
        ("2026-04-01", "2026-05-10", "2026-04-01", "2026-04-30"),
        ("2026-05-01", None, "2026-04-01", "2026-04-30"),
        ("2026-04-01", None, "2026-04-15", "2026-04-15"),
        ("2025-11-01", "2026-03-15", "2026-02-01", "2026-02-28"),
        ("2026-02-10", None, "2026-01-01", "2026-03-31"),
    ],
)
def test_count_enrolled_days_matches_python(core, enrollment, withdrawal, ps, pe):
    child = _FakeChild(
        date.fromisoformat(enrollment),
        date.fromisoformat(withdrawal) if withdrawal else None,
    )
    expected = count_enrolled_days(
        child, date.fromisoformat(ps), date.fromisoformat(pe)
    )
    got = core.billing_count_enrolled_days(enrollment, withdrawal, ps, pe)
    assert got == expected


def test_count_enrolled_days_leap_feb_matches_python(core):
    # うるう年2月（29日）
    child = _FakeChild(date(2024, 2, 10))
    expected = count_enrolled_days(child, date(2024, 2, 1), date(2024, 2, 29))
    got = core.billing_count_enrolled_days(
        "2024-02-10", None, "2024-02-01", "2024-02-29"
    )
    assert got == expected == 20


def test_count_enrolled_days_invalid_date_raises(core):
    with pytest.raises(ValueError):
        core.billing_count_enrolled_days("bad", None, "2026-04-01", "2026-04-30")


# ============================================================================
# calculate_monthly_fixed_meal_fee
# ============================================================================


def _py_meal_fee(
    monthly_amount: int,
    policy: str,
    rounding: str,
    enrollment: str,
    withdrawal: str | None,
    ps: str,
    pe: str,
) -> int:
    """Python 側ロジックの純粋再現（DB 非依存）。"""

    def _enrolled_days() -> int:
        return count_enrolled_days(
            _FakeChild(
                date.fromisoformat(enrollment),
                date.fromisoformat(withdrawal) if withdrawal else None,
            ),
            date.fromisoformat(ps),
            date.fromisoformat(pe),
        )

    if policy == "none":
        return monthly_amount if _enrolled_days() > 0 else 0
    if policy == "manual_adjustment":
        return monthly_amount
    total_days = (date.fromisoformat(pe) - date.fromisoformat(ps)).days + 1
    if total_days <= 0:
        raise ValueError("請求対象期間が不正です")
    raw = Decimal(monthly_amount) * Decimal(_enrolled_days()) / Decimal(total_days)
    return apply_proration_rounding(raw, rounding)


def _rust_meal_fee(
    core, monthly_amount, policy, rounding, enrollment, withdrawal, ps, pe
) -> int:
    import json

    payload = json.dumps(
        {
            "enrollment_date": enrollment,
            "withdrawal_date": withdrawal,
            "period_start": ps,
            "period_end": pe,
            "monthly_amount": monthly_amount,
            "proration_policy": policy,
            "proration_rounding": rounding,
        },
        ensure_ascii=False,
    )
    return core.billing_calculate_monthly_fixed_meal_fee_json(payload)


@pytest.mark.parametrize(
    "policy", ["none", "manual_adjustment", "daily_by_enrolled_days"]
)
@pytest.mark.parametrize("rounding", ["round", "floor", "ceil"])
@pytest.mark.parametrize(
    "monthly,enrollment,withdrawal,ps,pe",
    [
        (5500, "2026-04-01", None, "2026-04-01", "2026-04-30"),
        (5500, "2026-04-16", None, "2026-04-01", "2026-04-30"),
        (5500, "2026-04-01", "2026-04-10", "2026-04-01", "2026-04-30"),
        (500, "2026-04-08", None, "2026-04-01", "2026-04-08"),
        (10000, "2026-02-15", None, "2026-02-01", "2026-02-28"),
        (7800, "2026-03-20", "2026-03-25", "2026-03-01", "2026-03-31"),
        (5500, "2026-05-01", None, "2026-04-01", "2026-04-30"),
    ],
)
def test_meal_fee_matches_python(
    core, monthly, enrollment, withdrawal, ps, pe, policy, rounding
):
    if policy == "none" and rounding != "round":
        pytest.skip("none は rounding の影響を受けない（round のみ検証）")
    if policy == "manual_adjustment" and rounding != "round":
        pytest.skip("manual_adjustment は rounding の影響を受けない（round のみ検証）")
    expected = _py_meal_fee(monthly, policy, rounding, enrollment, withdrawal, ps, pe)
    got = _rust_meal_fee(
        core, monthly, policy, rounding, enrollment, withdrawal, ps, pe
    )
    assert got == expected


def test_meal_fee_invalid_period_errors_both_sides(core):
    with pytest.raises(ValueError):
        _py_meal_fee(
            5500,
            "daily_by_enrolled_days",
            "round",
            "2026-04-01",
            None,
            "2026-04-30",
            "2026-04-01",
        )
    with pytest.raises(ValueError):
        _rust_meal_fee(
            core,
            5500,
            "daily_by_enrolled_days",
            "round",
            "2026-04-01",
            None,
            "2026-04-30",
            "2026-04-01",
        )


# ============================================================================
# validate_charge_amount
# ============================================================================


@pytest.mark.parametrize(
    "source,amount,allow_zero",
    [
        ("extension_auto", 1000, False),
        ("meal_auto", 500, False),
        ("adjustment", -500, False),
        ("manual", -500, False),
        ("carryover", 300, False),
        ("extension_auto", 0, True),
    ],
)
def test_validate_charge_amount_valid_matches_python(core, source, amount, allow_zero):
    # Python 側は正常系で例外を出さない
    try:
        validate_charge_amount(source, amount, allow_zero_note=allow_zero)
        py_raises = False
    except ValueError:
        py_raises = True
    try:
        core.billing_validate_charge_amount(source, amount, allow_zero)
        rust_raises = False
    except ValueError:
        rust_raises = True
    assert py_raises == rust_raises
    assert not py_raises  # このパラメータ表はすべて正常系


@pytest.mark.parametrize(
    "source,amount,allow_zero",
    [
        ("extension_auto", 0, False),
        ("carryover", 0, False),
        ("extension_auto", -100, False),
        ("carryover", -100, False),
        ("meal_auto", -100, False),
    ],
)
def test_validate_charge_amount_errors_match_python(core, source, amount, allow_zero):
    py_messages = []
    try:
        validate_charge_amount(source, amount, allow_zero_note=allow_zero)
    except ValueError as e:
        py_messages.append(str(e))
    rust_messages = []
    try:
        core.billing_validate_charge_amount(source, amount, allow_zero)
    except ValueError as e:
        rust_messages.append(str(e))
    assert py_messages and rust_messages
    # Rust 側は "VALIDATION:" プレフィックス付きで返すので剥がして比較
    rust_body = rust_messages[0]
    if rust_body.startswith("VALIDATION:"):
        rust_body = rust_body[len("VALIDATION:") :]
    assert rust_body == py_messages[0]


def test_validate_charge_amount_unknown_source_both_sides_reject(core):
    # 存在しない source_type は Python 側 Enum 生成で、Rust 側で JSON デコードエラー
    with pytest.raises(ValueError):
        validate_charge_amount("not_a_source", 100, allow_zero_note=False)
    with pytest.raises(ValueError):
        core.billing_validate_charge_amount("not_a_source", 100, False)


# ============================================================================
# apply_proration_rounding（既存 primitives 経由の再確認）
# ============================================================================


@pytest.mark.parametrize(
    "rounding,quantize_mode",
    [
        ("round", ROUND_HALF_UP),
        ("floor", ROUND_FLOOR),
        ("ceil", ROUND_CEILING),
    ],
)
def test_apply_proration_rounding_matches_python_direct(core, rounding, quantize_mode):
    from decimal import Decimal as D

    for raw in ("916.6666", "62.5", "2750.0", "0.4", "1833.3333"):
        expected = int(D(raw).quantize(D("1"), rounding=quantize_mode))
        # primitives_apply_proration_rounding は分子/分母で受ける
        num, den = D(raw).as_integer_ratio()
        got = core.primitives_apply_proration_rounding(num, den, rounding)
        assert got == expected
