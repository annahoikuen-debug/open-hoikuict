"""Timefold 思想に基づく高度な近傍探索（Local Search）および Ruin & Recreate エンジン。

多様な近傍ムーブ（SwapMove / ChangeMove / AddShiftMove / DaySwapMove）と、
Timefold 標準のメタヒューリスティクスである Late Acceptance Hill Climbing (LAHC)
により、MILP のタイムアウト解や暫定解の制約違反を高速かつ大域的に解消する。
"""

from __future__ import annotations

import copy
from collections.abc import Mapping, Sequence
from datetime import date
from typing import Any

from shiftai.domain import (
    CellState,
    FacilitySettings,
    ObjectiveWeights,
    RequirementTable,
    Role,
    ShiftDay,
    ShiftScore,
    Slot,
    SlotKind,
    SolveResult,
    SolveStatus,
    StaffingStandard,
    StaffMember,
    StaffPreferences,
    to_minutes,
)
from shiftai.gap_analysis import check_violations
from shiftai.score import compute_shift_score
from shiftai.shift_patterns import ShiftPattern, default_patterns
from shiftai.statutory_rules import daily_cap_minutes
from shiftai import rust_bridge


def _apply_pattern_to_day(
    target_assignments: dict[str, dict[str, CellState]],
    staff_member: StaffMember,
    pattern: ShiftPattern,
    slots: Sequence[Slot],
    settings: FacilitySettings | None = None,
) -> None:
    """指定された職員の当日のスロット割り当てにパターン（勤務・休憩）を適用する。"""
    p_start = to_minutes(pattern.start)
    p_end = to_minutes(pattern.end)
    span_m = p_end - p_start

    b_target = (
        staff_member.contract.break_minutes
        if staff_member.contract.break_minutes is not None
        else (settings.break_minutes if settings is not None else 60)
    )
    has_break = span_m > 6 * 60
    if has_break:
        actual_break_m = max(b_target, 60) if span_m > 8 * 60 else max(b_target, 45)
        granularity = slots[0].minutes if slots else 30
        break_slots_count = max(1, round(actual_break_m / granularity))
        break_duration = break_slots_count * granularity
        mid_m = p_start + (span_m - break_duration) // 2
        break_start = (mid_m // granularity) * granularity
        break_end = break_start + break_duration
    else:
        break_start = 0
        break_end = 0

    s_map: dict[str, CellState] = {}
    for slot in slots:
        if p_start <= slot.start_minutes and slot.end_minutes <= p_end:
            if has_break and (break_start <= slot.start_minutes < break_end):
                s_map[slot.label] = CellState.BREAK
            else:
                s_map[slot.label] = CellState.WORK
        else:
            s_map[slot.label] = CellState.OFF

    target_assignments[staff_member.staff_id] = s_map


def _is_staff_fixed_on_day(
    staff_id: str,
    target_day: date,
    slots: Sequence[Slot],
    fixed: Mapping[tuple[str, date, str], CellState],
) -> bool:
    """職員が対象日に固定セル（手動ピン留め）を持っているか。"""
    return any((staff_id, target_day, sl.label) in fixed for sl in slots)


def _clone_shift_days(
    shift_days: Sequence[ShiftDay],
    modified_days: set[date],
) -> list[ShiftDay]:
    """変更日のみディープコピーし、他の日は再利用して高速化する差分クローン。"""
    res: list[ShiftDay] = []
    for sd in shift_days:
        if sd.day in modified_days:
            res.append(
                ShiftDay(
                    day=sd.day,
                    assignments={sid: dict(smap) for sid, smap in sd.assignments.items()},
                )
            )
        else:
            res.append(sd)
    return res


def _build_rust_lahc_payload(
    shift_days: Sequence[ShiftDay],
    requirements: RequirementTable,
    staff: Sequence[StaffMember],
    prefs: Mapping[str, StaffPreferences],
    standard: StaffingStandard | None,
    settings: FacilitySettings | None,
    fixed: Mapping[tuple[str, date, str], CellState],
    cand_patterns: Sequence[ShiftPattern],
    weights: Any | None,
    max_iterations: int,
    lahc_size: int,
) -> dict[str, Any]:
    slots = tuple(requirements.slots)
    fac = settings or FacilitySettings()
    w = weights or ObjectiveWeights()
    cell_to_u8 = {CellState.OFF: 0, CellState.WORK: 1, CellState.BREAK: 2}

    slot_infos = []
    for sl in slots:
        kind = standard.slot_kind(sl) if standard else SlotKind.NORMAL
        kind_u8 = 1 if kind is SlotKind.EARLY else (2 if kind in (SlotKind.LATE, SlotKind.LATE_STRICT) else 0)
        slot_infos.append(
            {
                "start_minutes": sl.start_minutes,
                "end_minutes": sl.end_minutes,
                "minutes": sl.minutes,
                "kind": kind_u8,
            }
        )

    staff_infos = []
    for sm in staff:
        c = sm.contract
        p = prefs.get(sm.staff_id)
        min_daily_h = 0.0
        if c.min_daily_hours is not None:
            min_daily_h = float(c.min_daily_hours)
        elif getattr(c.employment_type, "value", str(c.employment_type)) == "正社員":
            min_daily_h = float(getattr(fac, "sei_min_daily_hours", 4.0))

        max_daily_h = 0.0
        if c.max_daily_hours is not None:
            max_daily_h = float(c.max_daily_hours)
        elif getattr(c.employment_type, "value", str(c.employment_type)) == "正社員":
            max_daily_h = float(getattr(fac, "sei_max_daily_hours", 8.0))

        target_brk = (
            int(c.break_minutes)
            if c.break_minutes is not None
            else int(getattr(fac, "break_minutes", 60) or (int(standard.break_minutes) if standard else 60))
        )
        max_blocks = (
            int(c.max_work_blocks_per_day)
            if c.max_work_blocks_per_day is not None
            else int(getattr(fac, "max_work_blocks_per_day", 2))
        )
        staff_infos.append(
            {
                "is_placeable": bool(sm.is_placeable),
                "is_hoikushi": bool(sm.has_role(Role.HOIKUSHI)),
                "is_nurse": bool(sm.is_nurse),
                "daily_cap_minutes": int(daily_cap_minutes(c)),
                "overtime_allowed": bool(c.overtime_allowed),
                "has_36_agreement": bool(c.has_36_agreement),
                "earliest_start_min": to_minutes(c.earliest_start),
                "latest_end_min": to_minutes(c.latest_end),
                "min_daily_minutes": int(round(min_daily_h * 60)),
                "max_daily_minutes": int(round(max_daily_h * 60)),
                "max_consecutive_days": int(c.max_consecutive_days),
                "max_weekly_days": int(c.max_weekly_days),
                "min_rest_minutes": int(round(c.min_rest_hours * 60)),
                "target_break_minutes": target_brk,
                "max_work_blocks": max_blocks,
                "avoid_early": bool(p.avoid_early) if p else False,
                "max_early_shifts": int(p.max_early_shifts) if p else 4,
                "avoid_late": bool(p.avoid_late) if p else False,
                "max_late_shifts": int(p.max_late_shifts) if p else 4,
            }
        )

    needed_staff: list[int] = []
    needed_qualified: list[int] = []
    is_binding: list[bool] = []
    is_closed_day: list[bool] = []
    day_epochs: list[int] = []
    initial_assignments: list[int] = []
    fixed_flags: list[bool] = []
    unavailable_flags: list[bool] = []

    closed_set = set(getattr(fac, "closed_days", ()) or ())
    for sd in shift_days:
        d = sd.day
        day_epochs.append(d.toordinal())
        is_closed_day.append(d in closed_set)
        rows_for_day = requirements.rows.get(d, ()) if hasattr(requirements, "rows") else ()
        day_binding = any(getattr(r, "is_binding", True) for r in rows_for_day) if rows_for_day else True
        for sl in slots:
            needed_staff.append(int(requirements.needed_staff(d, sl)))
            needed_qualified.append(int(requirements.needed_qualified(d, sl)))
            is_binding.append(day_binding)

        for sm in staff:
            s_assign = sd.assignments.get(sm.staff_id, {})
            p = prefs.get(sm.staff_id)
            for sl in slots:
                initial_assignments.append(cell_to_u8.get(s_assign.get(sl.label, CellState.OFF), 0))
                fixed_flags.append((sm.staff_id, d, sl.label) in fixed)
                unavailable_flags.append(bool(p and p.is_unavailable(d, sl)))

    # 勤務パターンをスロット列に事前展開
    dummy_staff = staff[0] if staff else None
    pattern_specs = []
    for pat in cand_patterns:
        if dummy_staff is not None:
            tmp: dict[str, dict[str, CellState]] = {}
            _apply_pattern_to_day(tmp, dummy_staff, pat, slots, settings)
            smap = tmp[dummy_staff.staff_id]
            pattern_specs.append({"cells": [cell_to_u8.get(smap.get(sl.label, CellState.OFF), 0) for sl in slots]})

    opening_over_11h = (to_minutes(fac.day_close) - to_minutes(fac.day_open)) > 11 * 60
    nurse_cap = int(standard.nurse_as_qualified_cap) if standard else 0
    extra_nurses = bool(standard and getattr(standard, "qualified_extra_roles", None))

    return {
        "problem": {
            "num_days": len(shift_days),
            "num_staff": len(staff),
            "num_slots": len(slots),
            "slots": slot_infos,
            "staff": staff_infos,
            "needed_staff": needed_staff,
            "needed_qualified": needed_qualified,
            "is_binding": is_binding,
            "is_closed_day": is_closed_day,
            "unavailable": unavailable_flags,
            "day_epochs": day_epochs,
            "nurse_as_qualified_cap": nurse_cap,
            "qualified_extra_nurses": extra_nurses,
            "opening_over_11h": opening_over_11h,
            "weights": {
                "shortfall_penalty": float(w.shortfall_penalty),
                "overstaff_penalty": float(w.overstaff_penalty),
                "break_deficit_penalty": float(w.break_deficit_penalty),
                "split_duty_penalty": float(w.split_duty_penalty),
                "preference_miss_penalty": float(w.preference_miss_penalty),
                "break_conflict_penalty": float(w.break_conflict_penalty),
            },
        },
        "initial_assignments": initial_assignments,
        "fixed": fixed_flags,
        "patterns": pattern_specs,
        "max_iterations": int(max_iterations),
        "lahc_size": int(lahc_size),
    }


def ruin_and_recreate(
    initial_result: SolveResult,
    requirements: RequirementTable,
    staff: Sequence[StaffMember],
    preferences: Mapping[str, StaffPreferences] | None = None,
    standard: StaffingStandard | None = None,
    settings: FacilitySettings | None = None,
    fixed_assignments: Mapping[tuple[str, date, str], CellState] | None = None,
    patterns: Sequence[ShiftPattern] | None = None,
    weights: Any | None = None,
    max_iterations: int = 50,
    lahc_size: int = 20,
) -> SolveResult:
    """Timefold の LAHC メタヒューリスティクスおよび多角ムーブによる局所探索フォールバック。"""
    prefs = preferences or {}
    fixed = fixed_assignments or {}
    cand_patterns = list(patterns or default_patterns())
    slots = tuple(requirements.slots)
    placeable_staff = [s for s in staff if s.is_placeable]

    current_shift_days = [copy.deepcopy(sd) for sd in initial_result.shift_days]
    existing_days = {sd.day for sd in current_shift_days}

    # 初期解に欠けている日があれば全職員 OFF (fixed は反映) で補完
    req_days = list(requirements.rows.keys()) if hasattr(requirements, "rows") else []
    for d in req_days:
        if d not in existing_days:
            day_assign: dict[str, dict[str, CellState]] = {}
            for s in staff:
                s_map: dict[str, CellState] = {}
                for sl in slots:
                    fixed_val = fixed.get((s.staff_id, d, sl.label))
                    s_map[sl.label] = fixed_val if fixed_val is not None else CellState.OFF
                day_assign[s.staff_id] = s_map
            current_shift_days.append(ShiftDay(day=d, assignments=day_assign))

    # Rust コア (nushift_core) が利用可能な場合は高速 LAHC を実行し、
    # 最後に公式の check_violations / compute_shift_score で互換レポートを生成する
    if rust_bridge.RUST_CORE_AVAILABLE and current_shift_days and staff and slots and cand_patterns:
        payload = _build_rust_lahc_payload(
            shift_days=current_shift_days,
            requirements=requirements,
            staff=staff,
            prefs=prefs,
            standard=standard,
            settings=settings,
            fixed=fixed,
            cand_patterns=cand_patterns,
            weights=weights,
            max_iterations=max_iterations,
            lahc_size=lahc_size,
        )
        rust_res = rust_bridge.ruin_and_recreate_json(payload)
        if rust_res is not None:
            u8_to_cell = (CellState.OFF, CellState.WORK, CellState.BREAK)
            flat = rust_res["assignments"]
            n_cnt = len(staff)
            s_cnt = len(slots)
            best_shift_days = []
            for d_idx, sd in enumerate(current_shift_days):
                new_assign: dict[str, dict[str, CellState]] = {}
                for n_idx, sm in enumerate(staff):
                    base = (d_idx * n_cnt + n_idx) * s_cnt
                    new_assign[sm.staff_id] = {
                        slots[s_idx].label: u8_to_cell[flat[base + s_idx]]
                        for s_idx in range(s_cnt)
                    }
                best_shift_days.append(ShiftDay(day=sd.day, assignments=new_assign))

            best_violations = check_violations(
                requirements,
                SolveResult(status=initial_result.status, shift_days=best_shift_days, violations=[]),
                staff,
                prefs,
                standard=standard,
                settings=settings,
            )
            best_score = compute_shift_score(
                shift_days=best_shift_days,
                violations=best_violations,
                requirements=requirements,
                staff=staff,
                preferences=prefs,
                weights=weights,
                standard=standard,
            )
            improved = bool(rust_res.get("improved", False))
            step = int(rust_res.get("steps", 0))
            final_status = SolveStatus.FEASIBLE if best_score.hard_score == 0 else SolveStatus.PARTIAL
            if best_score.hard_score == 0 and best_score.soft_score >= 0 and best_score.medium_score >= 0:
                final_status = SolveStatus.OPTIMAL
            return SolveResult(
                status=final_status,
                shift_days=best_shift_days,
                violations=best_violations,
                messages=[
                    f"高度近傍探索 (Rust nushift_core LAHC) を実行しました (改善: {improved}, 探索ステップ: {step})",
                    *initial_result.messages,
                ],
                stats={
                    "local_search_improved": improved,
                    "local_search_steps": step,
                    "best_hard_score": best_score.hard_score,
                    "best_medium_score": best_score.medium_score,
                    "best_soft_score": best_score.soft_score,
                    "rust_core": True,
                },
                score=best_score,
            )

    # 初期スコアを算出
    current_violations = check_violations(
        requirements,
        SolveResult(status=initial_result.status, shift_days=current_shift_days, violations=[]),
        staff,
        prefs,
        standard=standard,
        settings=settings,
    )
    current_score = compute_shift_score(
        shift_days=current_shift_days,
        violations=current_violations,
        requirements=requirements,
        staff=staff,
        preferences=prefs,
        weights=weights,
    )

    best_shift_days = [copy.deepcopy(sd) for sd in current_shift_days]
    best_violations = list(current_violations)
    best_score = current_score

    # Timefold の Late Acceptance Hill Climbing (LAHC) リスト初期化
    lahc_history: list[ShiftScore] = [current_score] * max(1, lahc_size)
    improved = False
    step = 0

    for _iteration in range(max_iterations):
        if best_score.hard_score == 0 and len(best_violations) == 0:
            break

        # 違反日の特定
        violated_dates = {v.day for v in best_violations if v.day}
        if not violated_dates:
            violated_dates = {sd.day for sd in best_shift_days}

        any_move_accepted = False

        for target_day in sorted(violated_dates):
            current_sd = next((d for d in current_shift_days if d.day == target_day), None)
            if not current_sd:
                continue

            # 出勤職員と非勤務職員を分類
            working_staff: list[StaffMember] = []
            off_staff: list[StaffMember] = []
            for s in placeable_staff:
                if any(
                    current_sd.assignments.get(s.staff_id, {}).get(sl.label) == CellState.WORK
                    for sl in slots
                ):
                    working_staff.append(s)
                else:
                    off_staff.append(s)

            # -------------------------------------------------------------
            # ムーブ 1: SwapMove（同一日の出勤者2名のパターンスワップ）
            # -------------------------------------------------------------
            if len(working_staff) >= 2:
                for i in range(len(working_staff)):
                    s1 = working_staff[i]
                    if _is_staff_fixed_on_day(s1.staff_id, target_day, slots, fixed):
                        continue
                    for j in range(i + 1, len(working_staff)):
                        s2 = working_staff[j]
                        if _is_staff_fixed_on_day(s2.staff_id, target_day, slots, fixed):
                            continue

                        # 2名の割り当てを交換
                        trial_days = _clone_shift_days(current_shift_days, {target_day})
                        target_trial_sd = next(d for d in trial_days if d.day == target_day)
                        a1 = dict(target_trial_sd.assignments.get(s1.staff_id, {}))
                        a2 = dict(target_trial_sd.assignments.get(s2.staff_id, {}))
                        target_trial_sd.assignments[s1.staff_id] = a2
                        target_trial_sd.assignments[s2.staff_id] = a1

                        # スコア評価
                        trial_res = SolveResult(
                            status=SolveStatus.FEASIBLE,
                            shift_days=trial_days,
                            violations=[],
                        )
                        trial_viols = check_violations(
                            requirements,
                            trial_res,
                            staff,
                            prefs,
                            standard=standard,
                            settings=settings,
                        )
                        trial_score = compute_shift_score(
                            shift_days=trial_days,
                            violations=trial_viols,
                            requirements=requirements,
                            staff=staff,
                            preferences=prefs,
                            weights=weights,
                        )

                        # LAHC 受容判定
                        accepted = trial_score >= lahc_history[step % len(lahc_history)]
                        if accepted:
                            current_shift_days = trial_days
                            current_violations = trial_viols
                            current_score = trial_score
                            any_move_accepted = True

                        if trial_score > best_score:
                            best_shift_days = [copy.deepcopy(sd) for sd in trial_days]
                            best_violations = list(trial_viols)
                            best_score = trial_score
                            improved = True

                        lahc_history[step % len(lahc_history)] = current_score
                        step += 1
                        if any_move_accepted:
                            break
                    if any_move_accepted:
                        break

            if any_move_accepted:
                continue

            # -------------------------------------------------------------
            # ムーブ 2: ChangeMove（出勤者の勤務パターン変更）
            # -------------------------------------------------------------
            for sm in working_staff:
                if _is_staff_fixed_on_day(sm.staff_id, target_day, slots, fixed):
                    continue
                pref = prefs.get(sm.staff_id)
                for pat in cand_patterns:
                    p_start = to_minutes(pat.start)
                    p_end = to_minutes(pat.end)
                    if pref and any(
                        pref.is_unavailable(target_day, sl)
                        for sl in slots
                        if p_start <= sl.start_minutes and sl.end_minutes <= p_end
                    ):
                        continue

                    trial_days = _clone_shift_days(current_shift_days, {target_day})
                    target_trial_sd = next(d for d in trial_days if d.day == target_day)
                    _apply_pattern_to_day(target_trial_sd.assignments, sm, pat, slots, settings)

                    trial_res = SolveResult(
                        status=SolveStatus.FEASIBLE,
                        shift_days=trial_days,
                        violations=[],
                    )
                    trial_viols = check_violations(
                        requirements,
                        trial_res,
                        staff,
                        prefs,
                        standard=standard,
                        settings=settings,
                    )
                    trial_score = compute_shift_score(
                        shift_days=trial_days,
                        violations=trial_viols,
                        requirements=requirements,
                        staff=staff,
                        preferences=prefs,
                        weights=weights,
                    )

                    accepted = trial_score >= lahc_history[step % len(lahc_history)]
                    if accepted:
                        current_shift_days = trial_days
                        current_violations = trial_viols
                        current_score = trial_score
                        any_move_accepted = True

                    if trial_score > best_score:
                        best_shift_days = [copy.deepcopy(sd) for sd in trial_days]
                        best_violations = list(trial_viols)
                        best_score = trial_score
                        improved = True

                    lahc_history[step % len(lahc_history)] = current_score
                    step += 1
                    if any_move_accepted:
                        break
                if any_move_accepted:
                    break

            if any_move_accepted:
                continue

            # -------------------------------------------------------------
            # ムーブ 3: AddShiftMove（非勤務者への勤務パターン割当）
            # -------------------------------------------------------------
            for sm in off_staff:
                if _is_staff_fixed_on_day(sm.staff_id, target_day, slots, fixed):
                    continue
                pref = prefs.get(sm.staff_id)
                for pat in cand_patterns:
                    p_start = to_minutes(pat.start)
                    p_end = to_minutes(pat.end)
                    if pref and any(
                        pref.is_unavailable(target_day, sl)
                        for sl in slots
                        if p_start <= sl.start_minutes and sl.end_minutes <= p_end
                    ):
                        continue

                    trial_days = _clone_shift_days(current_shift_days, {target_day})
                    target_trial_sd = next(d for d in trial_days if d.day == target_day)
                    _apply_pattern_to_day(target_trial_sd.assignments, sm, pat, slots, settings)

                    trial_res = SolveResult(
                        status=SolveStatus.FEASIBLE,
                        shift_days=trial_days,
                        violations=[],
                    )
                    trial_viols = check_violations(
                        requirements,
                        trial_res,
                        staff,
                        prefs,
                        standard=standard,
                        settings=settings,
                    )
                    trial_score = compute_shift_score(
                        shift_days=trial_days,
                        violations=trial_viols,
                        requirements=requirements,
                        staff=staff,
                        preferences=prefs,
                        weights=weights,
                    )

                    accepted = trial_score >= lahc_history[step % len(lahc_history)]
                    if accepted:
                        current_shift_days = trial_days
                        current_violations = trial_viols
                        current_score = trial_score
                        any_move_accepted = True

                    if trial_score > best_score:
                        best_shift_days = [copy.deepcopy(sd) for sd in trial_days]
                        best_violations = list(trial_viols)
                        best_score = trial_score
                        improved = True

                    lahc_history[step % len(lahc_history)] = current_score
                    step += 1
                    if any_move_accepted:
                        break
                if any_move_accepted:
                    break

        if not any_move_accepted:
            break

    final_status = SolveStatus.FEASIBLE if best_score.hard_score == 0 else SolveStatus.PARTIAL
    if best_score.hard_score == 0 and best_score.soft_score >= 0 and best_score.medium_score >= 0:
        final_status = SolveStatus.OPTIMAL

    return SolveResult(
        status=final_status,
        shift_days=best_shift_days,
        violations=best_violations,
        messages=[
            f"高度近傍探索 (Timefold LAHC & Swap/Change Moves) を実行しました (改善: {improved}, 探索ステップ: {step})",
            *initial_result.messages,
        ],
        stats={
            "local_search_improved": improved,
            "local_search_steps": step,
            "best_hard_score": best_score.hard_score,
            "best_medium_score": best_score.medium_score,
            "best_soft_score": best_score.soft_score,
        },
        score=best_score,
    )
