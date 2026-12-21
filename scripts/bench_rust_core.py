"""Python 対 Rust コア（hoikuict_core / nushift_core）主要処理ベンチマーク (R6-24)。

使い方::

    cd open-hoikuict
    python scripts/bench_rust_core.py
    python scripts/bench_rust_core.py --repeat 20
"""

from __future__ import annotations

import argparse
import sys
import timeit
from datetime import datetime, timezone
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

ROOT = Path(__file__).resolve().parent.parent
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

import calendar_service  # noqa: E402
import extended_care_fee_service  # noqa: E402
import rust_core_bridge  # noqa: E402
import zengin_service  # noqa: E402
from plan_docs.services import bunrei  # noqa: E402
from rust_core_bridge import HOIKUICT_CORE_AVAILABLE  # noqa: E402


def _measure(fn, repeat: int) -> float:
    elapsed = timeit.timeit(fn, number=repeat)
    return (elapsed / max(repeat, 1)) * 1000.0


def _bench_calendar_series() -> tuple[str, object, object]:
    event = SimpleNamespace(
        start_at=datetime(2026, 4, 1, 0, 0, tzinfo=timezone.utc),
        end_at=datetime(2026, 4, 1, 1, 0, tzinfo=timezone.utc),
        timezone="Asia/Tokyo",
    )
    rule = SimpleNamespace(
        freq=calendar_service.RecurrenceFrequency.weekly,
        interval=1,
        by_weekday="MO,WE,FR",
        by_month_day=None,
        until_at=None,
        count=100,
        timezone="Asia/Tokyo",
    )
    r_start = datetime(2026, 4, 1, 0, 0, tzinfo=timezone.utc)
    r_end = datetime(2027, 4, 1, 0, 0, tzinfo=timezone.utc)

    def run_rust():
        return calendar_service.generate_series_instances(event, rule, r_start, r_end)

    def run_py():
        with patch.object(calendar_service, "_get_rust_core", return_value=None):
            return calendar_service.generate_series_instances(
                event, rule, r_start, r_end
            )

    return "繰り返し予定展開 (weekly x100)", run_rust, run_py


def _bench_zengin() -> tuple[str, object, object]:
    raw_records = ["2" + f"{i:0119d}" for i in range(50)]

    def run_rust():
        return zengin_service.build_file_bytes(raw_records, "cp932", "CRLF")

    def run_py():
        with patch.object(zengin_service, "_get_rust_core", return_value=None):
            return zengin_service.build_file_bytes(raw_records, "cp932", "CRLF")

    return "全銀データ生成 (50件)", run_rust, run_py


def _bench_extended_care() -> tuple[str, object, object]:
    def run_rust():
        return [
            extended_care_fee_service.parse_month(f"2026-{(i % 12) + 1:02d}")
            for i in range(60)
        ]

    def run_py():
        with patch.object(
            extended_care_fee_service, "_get_rust_core", return_value=None
        ):
            return [
                extended_care_fee_service.parse_month(f"2026-{(i % 12) + 1:02d}")
                for i in range(60)
            ]

    return "延長保育対象月解析 (60件)", run_rust, run_py


def _bench_csv_xlsx() -> tuple[str, object, object]:
    rows = [
        ["園児名", "年齢", "クラス"],
        *[[f"園児{i}", str(i % 6), "ひまわり"] for i in range(100)],
    ]
    xlsx_bytes = bunrei._build_xlsx(rows)

    def run_rust():
        return bunrei._read_xlsx_rows(xlsx_bytes)

    def run_py():
        with patch.object(bunrei, "_get_rust_core", return_value=None):
            return bunrei._read_xlsx_rows(xlsx_bytes)

    return "XLSX 生成・解析 (100行)", run_rust, run_py


def _bench_nushift_standards() -> tuple[str, object, object]:
    try:
        from vendor.nushift.shiftai.rust_bridge import (
            RUST_CORE_AVAILABLE,
            get_rust_core,
        )
        from vendor.nushift.shiftai.standards import required_for_slot_counts
    except Exception:
        return "配置基準算出 (nushift_core)", (lambda: None), (lambda: None)

    counts = {"0歳": 6, "1歳": 10, "2歳": 12, "3歳": 20, "4歳": 25, "5歳": 25}

    def run_rust():
        if not RUST_CORE_AVAILABLE or get_rust_core() is None:
            return None
        return required_for_slot_counts(counts)

    def run_py():
        return required_for_slot_counts(counts)

    return "配置基準算出 (nushift_core)", run_rust, run_py


def main() -> int:
    parser = argparse.ArgumentParser(description="Python vs Rust 主要処理ベンチマーク")
    parser.add_argument(
        "--repeat", type=int, default=10, help="各処理の計測回数 (既定: 10)"
    )
    args = parser.parse_args()

    print("=== Python vs Rust 主要処理ベンチマーク ===")
    print(f"hoikuict_core 利用可否: {'有効' if HOIKUICT_CORE_AVAILABLE else '無効'}")
    print(f"繰り返し回数: {args.repeat}\n")

    header = f"{'処理':<34} {'Rust(ms)':>10} {'Python(ms)':>12} {'倍率':>8}"
    print(header)
    print("-" * len(header))

    cases = [
        _bench_calendar_series(),
        _bench_zengin(),
        _bench_extended_care(),
        _bench_csv_xlsx(),
        _bench_nushift_standards(),
    ]
    for label, rust_fn, py_fn in cases:
        r_ms = _measure(rust_fn, args.repeat)
        p_ms = _measure(py_fn, args.repeat)
        ratio = f"{p_ms / r_ms:.2f}x" if r_ms > 0 else "N/A"
        print(f"{label:<34} {r_ms:>10.3f} {p_ms:>12.3f} {ratio:>8}")

    # 未使用警告回避のために参照
    _ = rust_core_bridge.HOIKUICT_CORE_AVAILABLE
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
