"""calendar_service の Python vs Rust 等価テスト。

- `start_of_week` vs `calendar_start_of_week_json`
- `shift_anchor_date` vs `calendar_shift_anchor_date_json`
- `view_window_dates` vs `calendar_view_window_dates_json`
- `add_months` vs `calendar_add_months_json`
- `clamp_month_day` vs `calendar_clamp_month_day_json`
- `monthly_weekday_date` vs `calendar_monthly_weekday_date_json`
- `generate_series_instances` vs `calendar_generate_series_instances_json`
"""

from __future__ import annotations

import json
import sys
from datetime import date, datetime, timedelta, timezone
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))


@pytest.fixture(scope="module")
def core(rust_core):
    if isinstance(rust_core, str):
        pytest.skip(rust_core)
    return rust_core


# ============================================================================
# start_of_week
# ============================================================================


def test_start_of_week_matches_python(core):
    """start_of_week は Python date.weekday()（月=0）と同一の週開始日を返す。"""
    base = date(2026, 12, 19)  # 土曜日
    for i in range(14):
        d = base + timedelta(days=i)
        expected = d - timedelta(days=d.weekday())
        got = json.loads(core.calendar_start_of_week_json(d.isoformat()))
        assert got["year"] == expected.year
        assert got["month"] == expected.month
        assert got["day"] == expected.day


# ============================================================================
# shift_anchor_date
# ============================================================================


def test_shift_anchor_date_day_matches_python(core):
    anchor = date(2026, 12, 19)
    for direction in (-2, -1, 0, 1, 2):
        expected = anchor + timedelta(days=direction)
        got = json.loads(
            core.calendar_shift_anchor_date_json("day", anchor.isoformat(), direction)
        )
        assert (got["year"], got["month"], got["day"]) == (
            expected.year,
            expected.month,
            expected.day,
        )


def test_shift_anchor_date_week_matches_python(core):
    anchor = date(2026, 12, 19)
    for direction in (-1, 0, 1):
        expected = anchor + timedelta(days=7 * direction)
        got = json.loads(
            core.calendar_shift_anchor_date_json("week", anchor.isoformat(), direction)
        )
        assert (got["year"], got["month"], got["day"]) == (
            expected.year,
            expected.month,
            expected.day,
        )


def test_shift_anchor_date_month_matches_python(core):
    anchor = date(2026, 12, 31)
    # 1ヶ月後は 2027-01-31
    got = json.loads(
        core.calendar_shift_anchor_date_json("month", anchor.isoformat(), 1)
    )
    assert (got["year"], got["month"], got["day"]) == (2027, 1, 31)
    # 1ヶ月前は 2026-11-30（11月は30日なのでクランプ）
    got = json.loads(
        core.calendar_shift_anchor_date_json("month", anchor.isoformat(), -1)
    )
    assert (got["year"], got["month"], got["day"]) == (2026, 11, 30)


# ============================================================================
# view_window_dates
# ============================================================================


def test_view_window_dates_day_matches_python(core):
    anchor = date(2026, 12, 19)
    expected_start = anchor
    expected_end = anchor + timedelta(days=1)
    got = json.loads(core.calendar_view_window_dates_json("day", anchor.isoformat()))
    assert (got["start"], got["end"]) == (
        expected_start.isoformat(),
        expected_end.isoformat(),
    )


def test_view_window_dates_week_matches_python(core):
    anchor = date(2026, 12, 19)  # 土曜日
    expected_start = anchor - timedelta(days=anchor.weekday())  # 月曜日
    expected_end = expected_start + timedelta(days=7)
    got = json.loads(core.calendar_view_window_dates_json("week", anchor.isoformat()))
    assert (got["start"], got["end"]) == (
        expected_start.isoformat(),
        expected_end.isoformat(),
    )


def test_view_window_dates_month_matches_python(core):
    anchor = date(2026, 12, 19)
    month_start = anchor.replace(day=1)
    expected_start = month_start - timedelta(days=month_start.weekday())
    expected_end = expected_start + timedelta(days=42)
    got = json.loads(core.calendar_view_window_dates_json("month", anchor.isoformat()))
    assert (got["start"], got["end"]) == (
        expected_start.isoformat(),
        expected_end.isoformat(),
    )


# ============================================================================
# add_months
# ============================================================================


def test_add_months_matches_python(core):
    cases = [
        (2026, 12, 1, 2027, 1),
        (2026, 1, -1, 2025, 12),
        (2026, 3, 12, 2027, 3),
        (2026, 12, 0, 2026, 12),
        (2026, 2, -1, 2026, 1),
    ]
    for year, month, delta, exp_year, exp_month in cases:
        got = json.loads(core.calendar_add_months_json(year, month, delta))
        assert (got["year"], got["month"]) == (exp_year, exp_month)


# ============================================================================
# clamp_month_day
# ============================================================================


def test_clamp_month_day_matches_python(core):
    # 2月30日は無効（None）
    got = core.calendar_clamp_month_day_json(2026, 2, 30)
    assert got == "null"
    # 2月28日は有効
    got = json.loads(core.calendar_clamp_month_day_json(2026, 2, 28))
    assert (got["year"], got["month"], got["day"]) == (2026, 2, 28)
    # 閏年2月29日は有効
    got = json.loads(core.calendar_clamp_month_day_json(2024, 2, 29))
    assert (got["year"], got["month"], got["day"]) == (2024, 2, 29)
    # 1月31日は有効
    got = json.loads(core.calendar_clamp_month_day_json(2026, 1, 31))
    assert (got["year"], got["month"], got["day"]) == (2026, 1, 31)
    # day < 1 は無効
    got = core.calendar_clamp_month_day_json(2026, 1, 0)
    assert got == "null"


# ============================================================================
# monthly_weekday_date
# ============================================================================


def test_monthly_weekday_date_matches_python(core):
    # Python monthly_weekday_date は expression[:-2] が ordinal, expression[-2:] が weekday
    # 例: "3TU" = 第3火曜日 = 2026-12-15
    got = json.loads(core.calendar_monthly_weekday_date_json(2026, 12, "3TU"))
    assert (got["year"], got["month"], got["day"]) == (2026, 12, 15)
    # 2026-12 の最終金曜日 (-1FR) = 2026-12-25
    got = json.loads(core.calendar_monthly_weekday_date_json(2026, 12, "-1FR"))
    assert (got["year"], got["month"], got["day"]) == (2026, 12, 25)
    # 第5週が存在する月（2026-12 は第5木曜=2026-12-31が存在する）
    got = json.loads(core.calendar_monthly_weekday_date_json(2026, 12, "5TH"))
    assert (got["year"], got["month"], got["day"]) == (2026, 12, 31)
    # 1月の第1月曜日
    got = json.loads(core.calendar_monthly_weekday_date_json(2026, 1, "1MO"))
    assert (got["year"], got["month"], got["day"]) == (2026, 1, 5)
    # 第5週が存在しない月（2026-02 は第5月曜なし）= null
    got = core.calendar_monthly_weekday_date_json(2026, 2, "5MO")
    assert got == "null"
    # 不正な式（コロン付きなど）は null
    got = core.calendar_monthly_weekday_date_json(2026, 12, "3:TU")
    assert got == "null"


# ============================================================================
# generate_series_instances
# ============================================================================


def test_generate_series_instances_daily_weekly_monthly_yearly(core):
    # 1. daily with count=3
    spec_daily = {
        "freq": "daily",
        "interval": 1,
        "by_weekday": None,
        "by_month_day": None,
        "until_at": None,
        "count": 3,
        "event_start_utc": "2026-12-19T01:00:00+00:00",
        "event_end_utc": "2026-12-19T02:00:00+00:00",
        "range_start_utc": "2026-12-19T00:00:00+00:00",
        "range_end_utc": "2026-12-25T00:00:00+00:00",
        "tz_offset_seconds": 9 * 3600,
    }
    got = json.loads(
        core.calendar_generate_series_instances_json(json.dumps(spec_daily))
    )
    assert len(got) == 3
    assert [s["generated_start_iso"] for s in got] == [
        "2026-12-19T01:00:00+00:00",
        "2026-12-20T01:00:00+00:00",
        "2026-12-21T01:00:00+00:00",
    ]

    # 2. monthly 5TH (2026-12 has 5th Thursday=2026-12-31, 2027-01 does not)
    spec_monthly = {
        "freq": "monthly",
        "interval": 1,
        "by_weekday": "5TH",
        "by_month_day": None,
        "until_at": "2027-04-30T00:00:00+00:00",
        "count": None,
        "event_start_utc": "2026-12-01T00:00:00+00:00",
        "event_end_utc": "2026-12-01T01:00:00+00:00",
        "range_start_utc": "2026-12-01T00:00:00+00:00",
        "range_end_utc": "2027-05-01T00:00:00+00:00",
        "tz_offset_seconds": 9 * 3600,
    }
    # 2. monthly 5TH (2026-12-31 と 2027-04-29 の 2 件)
    got_m = json.loads(
        core.calendar_generate_series_instances_json(json.dumps(spec_monthly))
    )
    assert len(got_m) == 2
    assert [s["generated_start_iso"] for s in got_m] == [
        "2026-12-31T00:00:00+00:00",
        "2027-04-29T00:00:00+00:00",
    ]

    # 3. 閏年 2/29 yearly
    spec_leap = {
        "freq": "yearly",
        "interval": 1,
        "by_weekday": None,
        "by_month_day": "29",
        "until_at": None,
        "count": 2,
        "event_start_utc": "2024-02-29T00:00:00+00:00",
        "event_end_utc": "2024-02-29T01:00:00+00:00",
        "range_start_utc": "2024-01-01T00:00:00+00:00",
        "range_end_utc": "2030-01-01T00:00:00+00:00",
        "tz_offset_seconds": 9 * 3600,
    }
    got_l = json.loads(
        core.calendar_generate_series_instances_json(json.dumps(spec_leap))
    )
    assert [s["generated_start_iso"] for s in got_l] == [
        "2024-02-29T00:00:00+00:00",
        "2028-02-29T00:00:00+00:00",
    ]


def test_calendar_service_generate_series_matches_fallback(core):
    from types import SimpleNamespace
    from unittest.mock import patch

    import calendar_service

    event = SimpleNamespace(
        start_at=datetime(2026, 12, 1, 0, 0, tzinfo=timezone.utc),
        end_at=datetime(2026, 12, 1, 1, 0, tzinfo=timezone.utc),
        timezone="Asia/Tokyo",
    )
    rule = SimpleNamespace(
        freq=calendar_service.RecurrenceFrequency.weekly,
        interval=1,
        by_weekday="MO,FR",
        by_month_day=None,
        until_at=None,
        count=4,
        timezone="Asia/Tokyo",
    )
    r_start = datetime(2026, 12, 1, 0, 0, tzinfo=timezone.utc)
    r_end = datetime(2027, 1, 1, 0, 0, tzinfo=timezone.utc)

    rust_res = calendar_service.generate_series_instances(event, rule, r_start, r_end)
    with patch.object(calendar_service, "_get_rust_core", return_value=None):
        py_res = calendar_service.generate_series_instances(event, rule, r_start, r_end)
    assert rust_res == py_res
