"""primitives の Python vs Rust 等価テスト。

- `calendar.monthrange` vs `days_in_month` / `parse_year_month_json`
- `Decimal.quantize(ROUND_HALF_UP/ROUND_FLOOR/ROUND_CEILING)` vs `primitives_apply_proration_rounding`
- `ninka_transfer_service._fiscal_age` vs `primitives_fiscal_age`
"""

from __future__ import annotations

import calendar
import sys
import types
from datetime import date
from decimal import ROUND_CEILING, ROUND_FLOOR, ROUND_HALF_UP, Decimal
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))


@pytest.fixture(scope="module")
def core(rust_core):
    if isinstance(rust_core, str):
        pytest.skip(rust_core)
    return rust_core


# ============================================================================
# calendar.monthrange vs days_in_month / parse_year_month_json
# ============================================================================


def test_days_in_month_matches_monthrange(core):
    for year in range(1998, 2031):
        for month in range(1, 13):
            expected_last_day = calendar.monthrange(year, month)[1]
            got = __import__("json").loads(
                core.primitives_parse_year_month_json(f"{year:04d}-{month:02d}")
            )
            assert got["days"] == expected_last_day
            assert (
                got["last"]["iso"] == f"{year:04d}-{month:02d}-{expected_last_day:02d}"
            )
            assert got["first"]["iso"] == f"{year:04d}-{month:02d}-01"


def test_ordinal_matches_python_date(core):
    for d in (date(1, 1, 1), date(2000, 2, 29), date(2026, 4, 1), date(2026, 12, 31)):
        got = __import__("json").loads(
            core.primitives_parse_year_month_json(d.isoformat()[:7])
        )
        # 月末日の weekday は Python date.weekday()（月=0）と一致
        assert (
            got["last"]["weekday_mon0"]
            == d.replace(day=calendar.monthrange(d.year, d.month)[1]).weekday()
        )


def test_parse_year_month_errors_match_python_behavior(core):
    for raw in ("2026-13", "2026-00", "2026/02", "2026"):
        with pytest.raises(ValueError):
            core.primitives_parse_year_month_json(raw)


# ============================================================================
# Decimal.quantize vs primitives_apply_proration_rounding
# ============================================================================


@pytest.mark.parametrize(
    "num,den",
    [
        (1, 2),
        (3, 2),
        (7, 3),
        (8, 3),
        (0, 3),
        (6, 3),
        (-1, 2),
        (-3, 2),
        (-7, 3),
        (-8, 3),
        (10, 4),
        (15, 4),
        (-15, 4),
        (123456, 1000),
        (999, 7),
        (1024, 3),
    ],
)
def test_proration_rounding_matches_decimal(core, num, den):
    quant = Decimal(num) / Decimal(den)
    expected = {
        "round": int(quant.quantize(Decimal("1"), rounding=ROUND_HALF_UP)),
        "floor": int(quant.quantize(Decimal("1"), rounding=ROUND_FLOOR)),
        "ceil": int(quant.quantize(Decimal("1"), rounding=ROUND_CEILING)),
    }
    for mode, exp in expected.items():
        got = core.primitives_apply_proration_rounding(num, den, mode)
        assert got == exp, f"mode={mode} num={num} den={den}: {got} != {exp}"


def test_proration_rounding_zero_denominator(core):
    with pytest.raises(ValueError):
        core.primitives_apply_proration_rounding(1, 0, "round")


def test_proration_rounding_invalid_mode(core):
    with pytest.raises(ValueError):
        core.primitives_apply_proration_rounding(1, 3, "bankers")


# ============================================================================
# ninka_transfer_service._fiscal_age vs primitives_fiscal_age
# ============================================================================


def _fiscal_age(birth_date: date, fiscal_start: date) -> int:
    age = (
        fiscal_start.year
        - birth_date.year
        - ((fiscal_start.month, fiscal_start.day) < (birth_date.month, birth_date.day))
    )
    return min(5, max(0, age))


@pytest.mark.parametrize(
    "birth,fiscal_year",
    [
        (date(2021, 4, 1), 2026),  # 誕生日 = 年度開始日 → 5
        (date(2021, 4, 2), 2026),  # 誕生日前 → 4
        (date(2020, 4, 1), 2026),  # 6歳 → クランプ 5
        (date(2019, 3, 31), 2026),  # 7歳 → クランプ 5
        (date(2023, 3, 31), 2026),  # 3歳
        (date(2023, 4, 1), 2026),  # 3歳（誕生日当日）
        (date(2024, 2, 29), 2026),  # うるう日生まれ
        (date(2021, 3, 31), 2025),  # 4歳
        (date(2025, 12, 31), 2026),  # 0歳
        (date(2026, 4, 1), 2026),  # 生まれが年度開始日と同日 → 0
    ],
)
def test_fiscal_age_matches_ninka_transfer_service(core, birth, fiscal_year):
    expected = _fiscal_age(birth, date(fiscal_year, 4, 1))
    got = core.primitives_fiscal_age(birth.isoformat(), fiscal_year)
    assert got == expected, (
        f"birth={birth} fiscal_year={fiscal_year}: {got} != {expected}"
    )


def test_fiscal_age_future_birth_rejected(core):
    # 生年月日が年度開始日より後は Python 実装でも論理不正 → Rust は VALIDATION エラー
    with pytest.raises(ValueError):
        core.primitives_fiscal_age("2027-01-01", 2026)


def test_fiscal_age_invalid_date_rejected(core):
    with pytest.raises(ValueError):
        core.primitives_fiscal_age("2026-02-30", 2026)


# ============================================================================
# SHA-256 一致（Python hashlib vs sha256_hex_str は lib.rs 未公開のため
# Rust 単体テストで検証済み。ここでは bridge の整合のみ確認）
# ============================================================================


def test_bridge_available(core):
    assert isinstance(core, types.ModuleType)
