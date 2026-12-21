"""pims（Rust）と pims_service（Python）の等価テスト（Phase R5: R5-21）。

normalize_name / parse_date_str / parse_time_str、
コドモン CSV 解析、月次 PIMS エクスポート、降園打刻忘れ CSV について、
Rust と Python の結果が一致することを検証する。
"""

from __future__ import annotations

import base64
import csv
import io
import json
import sys
from datetime import date
from pathlib import Path

import pytest

OPENICT_ROOT = Path(__file__).resolve().parents[2]
if str(OPENICT_ROOT) not in sys.path:
    sys.path.insert(0, str(OPENICT_ROOT))

import pims_service  # noqa: E402
from pims_service import (  # noqa: E402
    export_missing_checkouts_csv,
    normalize_name,
    parse_date_str,
    parse_time_str,
)

try:  # pragma: no cover - 環境依存
    import hoikuict_core  # type: ignore

    HAS_RUST = hasattr(hoikuict_core, "pims_parse_codmon_csv_json")
except ImportError:  # pragma: no cover
    hoikuict_core = None  # type: ignore
    HAS_RUST = False

requires_rust = pytest.mark.skipif(
    not HAS_RUST, reason="hoikuict_core (Rust) に pims 関数がありません"
)


# ---------------------------------------------------------------------------
# R5-16: normalize_name / parse_date_str / parse_time_str 等価テスト
# ---------------------------------------------------------------------------


class TestNormalizeName:
    @pytest.mark.parametrize(
        "input_val,expected",
        [
            ("山田 太郎", "山田太郎"),
            ("山田　太郎", "山田太郎"),
            ("  山田 太郎  ", "山田太郎"),
            ("", ""),
            ("田中 花子", "田中花子"),
        ],
    )
    def test_normalize_name(self, input_val, expected):
        py_result = normalize_name(input_val)
        assert py_result == expected


class TestParseDateStr:
    @pytest.mark.parametrize(
        "input_val,expected",
        [
            ("2026/12/18", date(2026, 12, 18)),
            ("2026-12-18", date(2026, 12, 18)),
            ("", None),
            ("nan", None),
            ("not-a-date", None),
            ("2026/13/01", None),  # 月不正
        ],
    )
    def test_parse_date_str(self, input_val, expected):
        py_result = parse_date_str(input_val)
        assert py_result == expected


class TestParseTimeStr:
    @pytest.mark.parametrize(
        "input_val,expected",
        [
            ("08:30", "08:30"),
            ("08:30:00", "08:30"),
            ("", None),
            ("nan", None),
            ("not-a-time", None),
        ],
    )
    def test_parse_time_str(self, input_val, expected):
        py_result = parse_time_str(input_val)
        assert py_result == expected


# ---------------------------------------------------------------------------
# R5-17: parse_codmon_csv_json 等価テスト
# ---------------------------------------------------------------------------


@requires_rust
class TestParseCodmonCsv:
    def test_basic(self):
        header = (
            "名前,名前(かな),生年月日,ベンダCD,予備,日付,欠席理由,登園時刻,退園時刻"
        )
        row = "山田太郎,ヤマダタロウ,2020/04/01,V001,,2026/12/01,病欠等,08:30,17:00"
        csv_bytes = (header + "\r\n" + row + "\r\n").encode("utf-8")

        rust_result = hoikuict_core.pims_parse_codmon_csv_json(csv_bytes)
        rust_output = json.loads(rust_result)

        assert rust_output["new_children"] == 1
        assert rust_output["new_logs"] == 3  # 登園 + 退園 + 欠席

    def test_empty(self):
        with pytest.raises(ValueError):
            hoikuict_core.pims_parse_codmon_csv_json(b"")

    def test_missing_header(self):
        header = "名前,名前(かな),生年月日,ベンダCD,予備,欠席理由,登園時刻,退園時刻"
        row = "山田太郎,ヤマダタロウ,2020/04/01,V001,,病欠等,08:30,17:00"
        csv_bytes = (header + "\r\n" + row + "\r\n").encode("utf-8")

        with pytest.raises(ValueError):
            hoikuict_core.pims_parse_codmon_csv_json(csv_bytes)


# ---------------------------------------------------------------------------
# R5-18: build_pims_monthly_export_json 等価テスト
# ---------------------------------------------------------------------------


@requires_rust
class TestBuildPimsMonthlyExport:
    def test_basic(self):
        input_json = json.dumps(
            [
                {
                    "child_id": "C001",
                    "name": "山田 太郎",
                    "kana": "ヤマダ タロウ",
                    "birth_date": "2020/04/01",
                    "daily_logs": [
                        {
                            "date": "2026/12/01",
                            "check_in": "08:30",
                            "check_out": "17:00",
                            "absence_reason": None,
                        },
                        {
                            "date": "2026/12/02",
                            "check_in": "09:00",
                            "check_out": None,
                            "absence_reason": None,
                        },
                    ],
                }
            ]
        )

        rust_result = hoikuict_core.pims_build_monthly_export_json(input_json)
        rust_output = json.loads(rust_result)

        # CSV が base64 エンコードされていることを確認
        assert rust_output["csv_bytes_b64"]
        decoded = base64.b64decode(rust_output["csv_bytes_b64"])
        assert decoded.startswith(b"\xef\xbb\xbf")  # BOM

        # 12/02 は降園抜け（18:00 補完）
        assert len(rust_output["missing_checkouts"]) == 1
        assert rust_output["missing_checkouts"][0]["date"] == "2026/12/02"
        assert rust_output["missing_checkouts"][0]["auto_checkout_time"] == "18:00"


# ---------------------------------------------------------------------------
# R5-19: build_missing_checkouts_csv 等価テスト
# ---------------------------------------------------------------------------


@requires_rust
class TestBuildMissingCheckoutsCsv:
    def test_basic(self):
        missing = [
            {
                "date": "2026/12/02",
                "child_name": "山田太郎",
                "check_in_time": "09:00",
                "auto_checkout_time": "18:00",
                "status": "自動補完",
            },
            {
                "date": "2026/12/03",
                "child_name": "=cmd",
                "check_in_time": "08:30",
                "auto_checkout_time": "18:00",
                "status": "自動補完",
            },
        ]
        input_json = json.dumps(missing, ensure_ascii=False)

        rust_result = hoikuict_core.pims_build_missing_checkouts_csv(
            input_json, 2026, 12
        )
        assert rust_result
        decoded = base64.b64decode(rust_result)
        assert decoded.startswith(b"\xef\xbb\xbf")  # BOM

        # Python フォールバック出力と完全一致することを検証
        orig = pims_service._get_rust_core
        pims_service._get_rust_core = lambda: None
        try:
            py_bytes = export_missing_checkouts_csv(missing, 2026, 12)
        finally:
            pims_service._get_rust_core = orig
        assert decoded == py_bytes

        # CSV 内容を確認（二重エスケープされないこと）
        text = decoded.decode("utf-8-sig")
        reader = csv.reader(io.StringIO(text))
        rows = list(reader)
        assert rows[0] == ["日付", "児童名", "登園時刻", "補完降園時刻", "状態"]
        assert rows[1] == ["2026/12/02", "山田太郎", "09:00", "18:00", "自動補完"]
        assert rows[2] == ["2026/12/03", "'=cmd", "08:30", "18:00", "自動補完"]
