"""NuShift compliance/gap_analysis/fairness/score（Python）と nushift_core（Rust）の等価テスト（Phase R4: R4-16）。

- ``compliance.audit_facility`` の純粋判定部と ``nushift_core.audit_facility_json``
- ``gap_analysis.analyze_gap`` の過不足集計部と ``check_violations_json`` の gaps
- ``fairness.counts`` と ``compute_fairness_json``
- ``score.compute_shift_score`` の違反集計部と ``compute_shift_score_json``

Python 側は vendor の純粋ロジックを再現して比較する（pandas / SolveResult に依存しない形）。
Rust core が利用できない環境ではスキップする。
"""

from __future__ import annotations

import json
import math
import sys
from datetime import date, time
from pathlib import Path

import pytest

NUSHIFT_VENDOR = Path(__file__).resolve().parents[2] / "vendor" / "nushift"
if str(NUSHIFT_VENDOR) not in sys.path:
    sys.path.insert(0, str(NUSHIFT_VENDOR))

from shiftai import config  # noqa: E402
from shiftai.domain import (  # noqa: E402
    CellState,
    ObjectiveWeights,
    Slot,
    Violation,
    ViolationSeverity,
)
from shiftai.fairness import (  # noqa: E402
    block_indices,
)

try:  # pragma: no cover - 環境依存
    import nushift_core  # type: ignore

    HAS_RUST = hasattr(nushift_core, "check_violations_json")
except ImportError:  # pragma: no cover
    nushift_core = None  # type: ignore
    HAS_RUST = False

requires_rust = pytest.mark.skipif(
    not HAS_RUST, reason="nushift_core (Rust) が利用できません"
)

DAY1 = "2026-12-14"
DAY2 = "2026-12-15"


# ---------------------------------------------------------------------------
# compliance.audit_facility 等価
# ---------------------------------------------------------------------------


def _audit_payload() -> dict:
    """Rust `AuditFacilityInput` 用ペイロード（認可外・定員25・共同利用・per_class）。"""
    return {
        "capacity": 25,
        "is_unlicensed": True,
        "is_shared_operator": True,
        "opening_minutes": 7 * 60,
        "closing_minutes": 20 * 60,
        "monthly_children": [
            ["0歳児", 5],
            ["1歳児", 8],
            ["3歳児", 10],
            ["4・5歳児", 2],
        ],
        "average_daily_children": [],
        "staff": [
            {"staff_id": "s1", "roles": ["保育士"], "weekly_hours": 40.0},
            {"staff_id": "s2", "roles": ["保育士"], "weekly_hours": 32.5},
            {"staff_id": "s3", "roles": ["看護師"], "weekly_hours": 40.0},
            {"staff_id": "s4", "roles": ["調理員"], "weekly_hours": 20.0},
        ],
        "qualified_policy": {
            "nurse_in_extra_roles": False,
            "nurse_as_qualified_cap": 0,
        },
        "headcount_mode": "per_class",
        "ratios": [
            ["0歳児", 3.0],
            ["1歳児", 6.0],
            ["2歳児", 6.0],
            ["3歳児", 20.0],
            ["4・5歳児", 30.0],
        ],
        "min_staff_per_room": 2,
    }


def _py_audit_checks(payload: dict) -> dict[str, tuple[str, float | None]]:
    """Python compliance の該当チェック（数値中心の判定部）を再現する。"""
    checks: dict[str, tuple[str, float | None]] = {}
    capacity = payload["capacity"]
    is_unlicensed = payload["is_unlicensed"]
    # filing
    if is_unlicensed:
        checks["filing"] = (
            "ok" if capacity >= 6 else "na",
            float(capacity) if capacity >= 6 else None,
        )
    else:
        checks["filing"] = ("na", None)
    # 必要人員（per_class: 区分ごと切上げ→合計、最低2名）
    children_by_age: dict[str, int] = {}
    for ac, n in payload["monthly_children"] + payload["average_daily_children"]:
        children_by_age[ac] = children_by_age.get(ac, 0) + max(0, n)
    ratios = dict(payload["ratios"])
    total_children = sum(children_by_age.values())
    needed = sum(
        math.ceil(n / ratios[ac]) for ac, n in children_by_age.items() if n > 0
    )
    needed = max(needed, payload["min_staff_per_room"] if total_children > 0 else 0)
    # 常勤換算
    hoikushi_fte = sum(
        r["weekly_hours"] / 40.0 for r in payload["staff"] if "保育士" in r["roles"]
    )
    other_fte = sum(
        r["weekly_hours"] / 40.0
        for r in payload["staff"]
        if "保育士" not in r["roles"] and "調理員" not in r["roles"]
    )
    total_fte = hoikushi_fte + other_fte
    if total_children <= 0:
        checks["headcount"] = ("na", None)
    elif is_unlicensed:
        checks["headcount"] = ("ok" if total_fte >= needed else "ng", None)
    else:
        checks["headcount"] = ("na", None)
    # 保育士比率（認可外のみ。分子=保育士のみ、分母=保育従事者）
    if is_unlicensed:
        required_ratio = (
            0.75 if (payload["is_shared_operator"] and capacity >= 20) else 0.5
        )
        actual = hoikushi_fte / total_fte if total_fte > 0 else 0.0
        checks["qualified_ratio"] = (
            "ok" if actual + 1e-9 >= required_ratio else "ng",
            None,
        )
    # 11時間ルール
    hours = (payload["closing_minutes"] - payload["opening_minutes"]) / 60.0
    if not is_unlicensed:
        checks["main_hours"] = ("na", None)
    elif hours <= 11:
        checks["main_hours"] = ("ok", None)
    else:
        present = [s for s in payload["staff"] if "調理員" not in s["roles"]]
        checks["main_hours"] = ("ok" if len(present) >= 2 else "ng", None)
    return checks


def _rust_audit_checks() -> dict[str, str]:
    result = json.loads(nushift_core.audit_facility_json(json.dumps(_audit_payload())))
    return {c["key"]: c["status"] for c in result["checks"]}


@requires_rust
class TestAuditFacilityEquivalence:
    def test_全チェック項目のstatusが一致(self):
        rust = _rust_audit_checks()
        expected = _py_audit_checks(_audit_payload())
        for key, (status, _) in expected.items():
            assert rust[key] == status, f"key={key} rust={rust[key]} py={status}"

    def test_checksの出力キーが数値契約どおり(self):
        result = json.loads(
            nushift_core.audit_facility_json(json.dumps(_audit_payload()))
        )
        for c in result["checks"]:
            assert set(c) >= {"key", "status"}
        # headcount ng（常勤換算 2.8125 < 必要 6）のため all_ok は False
        expected = _py_audit_checks(_audit_payload())
        assert result["all_ok"] == all(s != "ng" for s, _ in expected.values())


# ---------------------------------------------------------------------------
# gap_analysis（check_violations の gaps 集計）等価
# ---------------------------------------------------------------------------


def _slot_rows() -> list[dict]:
    """07:00-19:00 を 30 分刻み。"""
    slots = []
    for hm in range(7 * 60, 19 * 60, 30):
        end = hm + 30
        slots.append(
            {
                "start": f"{hm // 60:02d}:{hm % 60:02d}",
                "end": f"{end // 60:02d}:{end % 60:02d}",
            }
        )
    return slots


def _gap_payload(
    states_day1: dict[str, list[str]], states_day2: dict[str, list[str]]
) -> dict:
    """2日ぶんの GapAnalysisInput を作る。

    states_dayX: staff_id -> 勤務セル列（07:00 から勤務、残りはオフ）
    """
    slots = _slot_rows()
    n_cells = len(slots)

    def cells(states: list[str]) -> list[str]:
        return (states + ["オフ"] * n_cells)[:n_cells]

    requirements = []
    for day in (DAY1, DAY2):
        for s in slots:
            requirements.append(
                {
                    "day": day,
                    "slot": {"start": s["start"], "end": s["end"]},
                    "needed_staff": 2,
                    "needed_qualified": 1,
                    "slot_kind": None,
                    "is_binding": True,
                }
            )
    staff = [
        {"staff_id": "s1", "roles": ["保育士"]},
        {"staff_id": "s2", "roles": ["保育士"]},
    ]
    assignments = []
    for day, states_map in ((DAY1, states_day1), (DAY2, states_day2)):
        for sid, states in states_map.items():
            for s, st in zip(slots, cells(states)):
                assignments.append(
                    {
                        "staff_id": sid,
                        "day": day,
                        "slot_label": f"{s['start']}-{s['end']}",
                        "state": st,
                    }
                )
    return {
        "requirements": requirements,
        "slots": slots,
        "staff": staff,
        "assignments": assignments,
        "preferences": {},
        "contracts": {
            "s1": {
                "daily_hours": 8.0,
                "weekly_hours": 40.0,
                "overtime_allowed": False,
                "has_36_agreement": False,
                "max_consecutive_days": 6,
                "max_weekly_days": 5,
                "min_rest_hours": 11.0,
            },
            "s2": {
                "daily_hours": 8.0,
                "weekly_hours": 40.0,
                "overtime_allowed": False,
                "has_36_agreement": False,
                "max_consecutive_days": 6,
                "max_weekly_days": 5,
                "min_rest_hours": 11.0,
            },
        },
        "settings": {"day_open": "07:00", "day_close": "19:00"},
        "qualified_policy": {
            "nurse_in_extra_roles": False,
            "nurse_as_qualified_cap": 0,
        },
    }


def _work_states(hours: int, break_at: int | None = None) -> list[str]:
    """07:00 から hours 時間ぶん勤務（休憩は break_at セル目に1セル）。"""
    n = hours * 2
    states = ["勤務"] * n
    if break_at is not None:
        states[break_at] = "休憩"
    return states


@requires_rust
class TestCheckViolationsEquivalence:
    def test_2名フル勤務なら不足違反なし(self):
        payload = _gap_payload(
            {"s1": _work_states(12), "s2": _work_states(12)},
            {"s1": _work_states(12), "s2": _work_states(12)},
        )
        result = json.loads(nushift_core.check_violations_json(json.dumps(payload)))
        codes = {v["code"] for v in result["violations"]}
        assert "SHORTFALL_STAFF" not in codes
        assert "SHORTFALL_QUALIFIED" not in codes

    def test_1名のみだと日ごとに不足24スロットが集約(self):
        payload = _gap_payload({"s1": _work_states(12)}, {"s1": _work_states(12)})
        result = json.loads(nushift_core.check_violations_json(json.dumps(payload)))
        shorts = [v for v in result["violations"] if v["code"] == "SHORTFALL_STAFF"]
        # 日ごとに集約（2日分）
        assert len(shorts) == 2
        for v in shorts:
            assert v["detail"]["count"] == 24
            assert v["detail"]["needed"] == 2
            assert v["detail"]["actual"] == 1
            assert len(v["detail"]["slots"]) == 24
        # s1 は保育士のため必要保育士数 1 は満たす
        assert not any(v["code"] == "SHORTFALL_QUALIFIED" for v in result["violations"])

    def test_blocker_count_が正の整数(self):
        payload = _gap_payload({"s1": _work_states(12)}, {})
        result = json.loads(nushift_core.check_violations_json(json.dumps(payload)))
        for key in ("blocker_count", "warning_count", "info_count"):
            assert key in result
        assert result["blocker_count"] > 0  # 1名のみ → SHORTFALL 系の blocker がある

    def test_python_再現と不足スロット集合が一致(self):
        """Python analyze_gap 相当（needed=2, 実働=勤務セル数）と不足スロット集合を比較。"""
        payload = _gap_payload(
            {"s1": _work_states(10), "s2": _work_states(8)},
            {"s1": _work_states(4), "s2": _work_states(12)},
        )
        result = json.loads(nushift_core.check_violations_json(json.dumps(payload)))
        labels = [f"{s['start']}-{s['end']}" for s in _slot_rows()]
        # 日ごとの勤務セル数（07:00 から連続）
        working_by_day = {DAY1: {"s1": 20, "s2": 16}, DAY2: {"s1": 8, "s2": 24}}
        shorts = [v for v in result["violations"] if v["code"] == "SHORTFALL_STAFF"]
        assert len(shorts) == 2
        for v in shorts:
            day = v["day"]
            c1 = working_by_day[day]["s1"]
            c2 = working_by_day[day]["s2"]
            expected_slots = [
                lab for i, lab in enumerate(labels) if (i < c1) + (i < c2) < 2
            ]
            assert v["detail"]["slots"] == expected_slots, day
            assert v["detail"]["count"] == len(expected_slots), day
            assert v["detail"]["needed"] == 2, day
            assert v["severity"] == "法令違反"


# ---------------------------------------------------------------------------
# fairness.counts 等価
# ---------------------------------------------------------------------------


def _fairness_slots() -> list[Slot]:
    """07:00-19:00 を 30 分刻みの Slot。"""
    slots = []
    for hm in range(7 * 60, 19 * 60, 30):
        end = hm + 30
        start = time(hm // 60, hm % 60)
        end_t = time(end // 60, end % 60) if end < 24 * 60 else time(0, 0)
        slots.append(Slot(start, end_t))
    return slots


def _fairness_payload(
    days: list[str], staff_states: dict[str, dict[str, list[str]]]
) -> dict:
    slots = _fairness_slots()
    labels = [s.label for s in slots]
    assignments = []
    for sid, by_day in staff_states.items():
        for day, states in by_day.items():
            for label, st in zip(labels, states):
                assignments.append(
                    {"staff_id": sid, "day": day, "slot_label": label, "state": st}
                )
    return {
        "days": days,
        "slots": [
            {
                "start": s.start.strftime("%H:%M"),
                "end": s.end.strftime("%H:%M") if s.end != time(0, 0) else "24:00",
            }
            for s in slots
        ],
        "staff": [
            {"staff_id": "s1", "roles": ["保育士"]},
            {"staff_id": "s2", "roles": ["保育士"]},
        ],
        "assignments": assignments,
        "early_care_window": ["07:00", "09:00"],
        "late_care_window": ["16:00", "19:00"],
    }


def _states_from_cells(cells: list[str]) -> list[CellState]:
    return [
        CellState.WORK
        if c == "勤務"
        else (CellState.BREAK if c == "休憩" else CellState.OFF)
        for c in cells
    ]


@requires_rust
class TestFairnessEquivalence:
    def test_早番_遅番_土曜カウントが一致(self):
        # day1=月曜、day2=土曜（2026-12-14 が月曜、2026-12-19 が土曜）
        days = ["2026-12-14", "2026-12-19"]
        # s1: 両日 07:00-10:00（早番窓内）、s2: day2 は 16:00-19:00（遅番窓内）
        s1_states = _work_states(3)
        s2_states_day2 = ["オフ"] * 18 + _work_states(3)
        payload = _fairness_payload(
            days,
            {
                "s1": {days[0]: s1_states, days[1]: s1_states},
                "s2": {days[1]: s2_states_day2},
            },
        )
        rust = {
            r["staff_id"]: r
            for r in json.loads(nushift_core.compute_fairness_json(json.dumps(payload)))
        }

        # Python 側を再現（placeable 職員全員が返る。勤務日がなくても 0 件）。
        # standard の早朝・延長窓 = ペイロードの early/late_care_window に相当し、
        # Python `counts` は標準の早朝境界（窓の開始）・延長境界（窓の終了）で判定する。
        py_slots = _fairness_slots()
        early_boundary = 7 * 60  # standard.early_care_window[0] = 07:00
        late_boundary = 19 * 60  # standard.late_care_window[1] = 19:00
        early_window = None  # patterns 空 → 枠一致判定なし
        late_window = None

        def _py_early(start: int, end: int) -> bool:
            if early_window is not None:
                ws, we = early_window
                if (
                    py_slots[start].start_minutes >= ws
                    and py_slots[end].end_minutes <= we
                ):
                    return True
            return py_slots[start].start_minutes <= early_boundary

        def _py_late(start: int, end: int) -> bool:
            if late_window is not None:
                ws, we = late_window
                if (
                    py_slots[start].start_minutes >= ws
                    and py_slots[end].end_minutes <= we
                ):
                    return True
            return py_slots[end].end_minutes >= late_boundary

        cells_by_sid: dict[str, dict[str, list[CellState]]] = {
            "s1": {
                "2026-12-14": _states_from_cells(s1_states),
                "2026-12-19": _states_from_cells(s1_states),
            },
            "s2": {"2026-12-19": _states_from_cells(s2_states_day2)},
        }
        assert set(rust) == set(cells_by_sid)
        for sid, by_day in cells_by_sid.items():
            early = late = saturday = 0
            for day_str, cells in by_day.items():
                day = date.fromisoformat(day_str)
                if not any(st is CellState.WORK for st in cells):
                    continue
                for start, end in block_indices(cells):
                    if _py_early(start, end):
                        early += 1
                    if _py_late(start, end):
                        late += 1
                if day.weekday() == config.WEEKEND_START_WEEKDAY:
                    saturday += 1
            got = rust.get(sid)
            assert got is not None, f"staff {sid} missing"
            assert got["totals"]["early"] == early, (
                f"staff={sid} early rust={got['totals']['early']} py={early}"
            )
            assert got["totals"]["late"] == late, (
                f"staff={sid} late rust={got['totals']['late']} py={late}"
            )
            assert got["totals"]["saturday"] == saturday, f"staff={sid} saturday"

    def test_週別集計の配列長が窓数に一致(self):
        days = ["2026-12-14", "2026-12-15", "2026-12-16"]
        payload = _fairness_payload(days, {"s1": {d: _work_states(3) for d in days}})
        rust = {
            r["staff_id"]: r
            for r in json.loads(nushift_core.compute_fairness_json(json.dumps(payload)))
        }
        assert set(rust) == {"s1", "s2"}
        weekly = rust["s1"]["weekly"]
        # 3日とも同じ7日窓（第0週）に含まれる
        for key in ("early", "late", "saturday"):
            assert len(weekly[key]) == 1
        assert weekly["early"][0] == 3
        # s2 は勤務日なし → 全 0
        for key in ("early", "late", "saturday"):
            assert rust["s2"]["totals"][key] == 0


# ---------------------------------------------------------------------------
# score.compute_shift_score（違反集計部）等価
# ---------------------------------------------------------------------------


def _violation(
    code: str, severity: str, staff_id: str | None, day: str, message: str
) -> dict:
    return {
        "code": code,
        "severity": severity,
        "message": message,
        "day": day,
        "slot_label": None,
        "staff_id": staff_id,
        "detail": None,
    }


def _py_score(violations: list[Violation], weights: ObjectiveWeights):
    """Python compute_shift_score の違反集計部分（requirements なし）。"""
    matches: dict[str, tuple[str, str, float, int, float, list[str]]] = {}
    metadata = {
        "SHORTFALL_STAFF": ("必要人員配置基準", "HARD", weights.shortfall_penalty),
        "SHORTFALL_QUALIFIED": (
            "保育士比率配置基準",
            "HARD",
            weights.shortfall_penalty * 1.2,
        ),
        "BREAK_INSUFFICIENT": (
            "法定休憩時間確保",
            "HARD",
            weights.break_deficit_penalty,
        ),
        "SPLIT_SHIFT": ("1日勤務の3分割禁止", "HARD", weights.split_duty_penalty),
        "DAILY_HOURS_EXCEEDED": ("1日法定/契約労働時間上限", "HARD", 2000.0),
        "CONSECUTIVE_DAYS": ("連続勤務日数上限", "HARD", 1500.0),
        "REST_HOURS_SHORT": ("勤務間インターバル不足", "HARD", 1500.0),
        "MAIN_OPENING_COVERAGE": ("11時間開所常時2名基準", "HARD", 3000.0),
        "OVERSTAFF": ("余剰配置抑制", "MEDIUM", weights.overstaff_penalty),
        "HOLIDAY_TARGET_DIFF": ("月間公休目標の乖離", "MEDIUM", 15.0),
        "WEEKLY_HOURS_EXCEEDED": ("週40時間超過", "MEDIUM", 50.0),
        "OVERCONSTRAINED_SHORTFALL": ("外部応援・欠員枠", "MEDIUM", 10000.0),
        "WORK_ON_UNAVAILABLE": (
            "希望休の尊重",
            "SOFT",
            weights.preference_miss_penalty * 10,
        ),
        "BREAK_FRAGMENTED": ("休憩の分割防止", "SOFT", weights.break_conflict_penalty),
        "BREAK_OVERLAP": ("同時休憩集中の防止", "SOFT", 10.0),
        "AVOID_EARLY_CONFLICT": ("早番回避希望の尊重", "SOFT", 20.0),
        "AVOID_LATE_CONFLICT": ("遅番回避希望の尊重", "SOFT", 20.0),
        "FAIRNESS_SPREAD": ("早番・遅番・土曜出勤の平準化", "SOFT", 10.0),
    }
    groups: dict[str, list[Violation]] = {}
    for v in violations:
        groups.setdefault(v.code, []).append(v)

    hard_count = 0
    medium_total = 0.0
    soft_total = 0.0
    indict: dict[tuple[str, str | None], dict] = {}

    for code, v_list in groups.items():
        meta = metadata.get(code)
        if meta:
            c_name, level_str, weight = meta
            is_hard = level_str == "HARD"
        else:
            is_hard = any(v.severity is ViolationSeverity.BLOCKER for v in v_list)
            level_str = "HARD" if is_hard else "SOFT"
            c_name = v_list[0].message.split(" ")[0] if v_list else code
            weight = weights.shortfall_penalty if is_hard else 5.0
        count = len(v_list)
        details = [
            f"{v.day} {v.slot.label if v.slot else ''}: {v.message}" for v in v_list
        ]
        impact = count * weight
        for v in v_list:
            ent_staff = v.staff_id if v.staff_id else "__FACILITY__"
            ent_key = (ent_staff, v.day)
            d = indict.setdefault(ent_key, {"hard": 0, "soft": 0.0, "violations": []})
            if is_hard:
                d["hard"] += 1
            else:
                d["soft"] += weight
            v_desc = f"[{c_name}] {v.message}"
            if v_desc not in d["violations"]:
                d["violations"].append(v_desc)
        if is_hard:
            hard_count += count
        elif level_str == "MEDIUM":
            medium_total += impact
        else:
            soft_total += impact
        matches[code] = (c_name, level_str, weight, count, -impact, details)

    return {
        "hard_score": -hard_count,
        "medium_score": -medium_total,
        "soft_score": -soft_total,
        "matches": matches,
        "indictments": indict,
    }


def _to_py_violations(raw: list[dict]) -> list[Violation]:
    out = []
    for r in raw:
        slot = None
        if r.get("slot_label"):
            start_s, end_s = r["slot_label"].split("-")
            sh, sm = map(int, start_s.split(":"))
            eh, em = map(int, end_s.split(":"))
            slot = Slot(time(sh, sm), time(0 if (eh, em) == (0, 0) else eh, em))
        out.append(
            Violation(
                severity=ViolationSeverity(r["severity"]),
                code=r["code"],
                message=r["message"],
                day=date.fromisoformat(r["day"]) if r.get("day") else None,
                slot=slot,
                staff_id=r.get("staff_id"),
                detail=r.get("detail"),
            )
        )
    return out


@requires_rust
class TestComputeShiftScoreEquivalence:
    def test_スコア3階層とmatches_中身が一致(self):
        raw = [
            _violation("SHORTFALL_STAFF", "法令違反", None, DAY1, "不足しています"),
            _violation("SHORTFALL_STAFF", "法令違反", None, DAY1, "不足しています2"),
            _violation(
                "BREAK_INSUFFICIENT", "法令違反", "s1", DAY1, "休憩が足りません"
            ),
            _violation("OVERSTAFF", "要調整", None, DAY2, "余剰です"),
            _violation("WORK_ON_UNAVAILABLE", "要調整", "s2", DAY2, "希望休に配置"),
        ]
        weights = ObjectiveWeights()
        payload = {
            "violations": raw,
            "weights": {
                "shortfall_penalty": weights.shortfall_penalty,
                "overstaff_penalty": weights.overstaff_penalty,
                "preference_miss_penalty": weights.preference_miss_penalty,
                "break_conflict_penalty": weights.break_conflict_penalty,
                "break_deficit_penalty": weights.break_deficit_penalty,
                "split_duty_penalty": weights.split_duty_penalty,
            },
        }
        got = json.loads(nushift_core.compute_shift_score_json(json.dumps(payload)))
        expected = _py_score(_to_py_violations(raw), weights)

        assert got["hard_score"] == expected["hard_score"]
        assert got["medium_score"] == pytest.approx(expected["medium_score"])
        assert got["soft_score"] == pytest.approx(expected["soft_score"])

        rust_matches = {m["constraint_id"]: m for m in got["matches"]}
        for code, (c_name, level, weight, count, impact, details) in expected[
            "matches"
        ].items():
            m = rust_matches[code]
            assert m["constraint_name"] == c_name, code
            assert m["is_hard"] == (level == "HARD"), code
            assert m["weight"] == pytest.approx(weight), code
            assert m["match_count"] == count, code
            assert m["score_impact"] == pytest.approx(impact), code
            assert m["details"] == details, code

    def test_indictments_が職員日別に集約(self):
        raw = [
            _violation("SHORTFALL_STAFF", "法令違反", "s1", DAY1, "不足A"),
            _violation("BREAK_INSUFFICIENT", "法令違反", "s1", DAY1, "休憩B"),
            _violation("WORK_ON_UNAVAILABLE", "要調整", "s1", DAY1, "希望休C"),
        ]
        payload = {"violations": raw}
        got = json.loads(nushift_core.compute_shift_score_json(json.dumps(payload)))
        assert len(got["indictments"]) == 1
        ind = got["indictments"][0]
        assert ind["staff_id"] == "s1"
        assert ind["day"] == DAY1
        assert ind["hard_penalty_count"] == 2
        assert ind["soft_penalty_total"] == pytest.approx(50.0)
        assert len(ind["violations"]) == 3
