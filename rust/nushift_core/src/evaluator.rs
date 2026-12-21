use serde::Deserialize;

use crate::statutory::required_break_minutes;

#[allow(dead_code)]
pub const CELL_OFF: u8 = 0;
pub const CELL_WORK: u8 = 1;
pub const CELL_BREAK: u8 = 2;

#[allow(dead_code)]
pub const SLOT_NORMAL: u8 = 0;
pub const SLOT_EARLY: u8 = 1;
pub const SLOT_LATE: u8 = 2;

#[derive(Debug, Clone, Deserialize)]
pub struct SlotInfo {
    pub start_minutes: i32,
    pub end_minutes: i32,
    pub minutes: i32,
    pub kind: u8,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StaffInfo {
    pub is_placeable: bool,
    pub is_hoikushi: bool,
    pub is_nurse: bool,
    pub daily_cap_minutes: i32,
    pub overtime_allowed: bool,
    pub has_36_agreement: bool,
    pub earliest_start_min: i32,
    pub latest_end_min: i32,
    pub min_daily_minutes: i32,
    pub max_daily_minutes: i32,
    pub max_consecutive_days: i32,
    pub max_weekly_days: i32,
    pub min_rest_minutes: i32,
    pub target_break_minutes: i32,
    pub max_work_blocks: i32,
    pub avoid_early: bool,
    pub max_early_shifts: i32,
    pub avoid_late: bool,
    pub max_late_shifts: i32,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize)]
pub struct ScoreWeights {
    pub shortfall_penalty: f64,
    pub overstaff_penalty: f64,
    pub break_deficit_penalty: f64,
    pub split_duty_penalty: f64,
    pub preference_miss_penalty: f64,
    pub break_conflict_penalty: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EvalProblem {
    pub num_days: usize,
    pub num_staff: usize,
    pub num_slots: usize,
    pub slots: Vec<SlotInfo>,
    pub staff: Vec<StaffInfo>,
    /// D * S
    pub needed_staff: Vec<i32>,
    /// D * S
    pub needed_qualified: Vec<i32>,
    /// D * S
    pub is_binding: Vec<bool>,
    /// D
    pub is_closed_day: Vec<bool>,
    /// D * N * S
    pub unavailable: Vec<bool>,
    /// D (epoch days for rest calculation)
    pub day_epochs: Vec<i32>,
    pub nurse_as_qualified_cap: usize,
    pub qualified_extra_nurses: bool,
    pub opening_over_11h: bool,
    pub weights: ScoreWeights,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EvalScore {
    pub hard_score: i64,
    pub medium_score: f64,
    pub soft_score: f64,
}

impl EvalScore {
    pub fn is_better_than(&self, other: &Self) -> bool {
        if self.hard_score != other.hard_score {
            return self.hard_score > other.hard_score;
        }
        if (self.medium_score - other.medium_score).abs() > 1e-6 {
            return self.medium_score > other.medium_score;
        }
        self.soft_score > other.soft_score
    }

    pub fn is_ge(&self, other: &Self) -> bool {
        if self.hard_score != other.hard_score {
            return self.hard_score > other.hard_score;
        }
        if (self.medium_score - other.medium_score).abs() > 1e-6 {
            return self.medium_score > other.medium_score;
        }
        self.soft_score >= other.soft_score - 1e-9
    }
}

pub struct EvalResult {
    pub score: EvalScore,
    pub violated_days: Vec<bool>,
}

/// 1 回の評価で許容する D*N*S（日数×職員数×時間帯数）の上限。
/// 通常の月次問題は数十万程度。不正・巨大な入力でのメモリ枯渇を防ぐ。
pub const MAX_PROBLEM_CELLS: usize = 20_000_000;

fn expect_len(name: &str, actual: usize, expected: usize) -> Result<(), String> {
    if actual != expected {
        return Err(format!(
            "{name} の長さが不正です（期待 {expected} / 実際 {actual}）"
        ));
    }
    Ok(())
}

impl EvalProblem {
    /// `D * N * S`（オーバーフロー・上限超過を検査済み）を返す。
    pub fn total_cells(&self) -> Result<usize, String> {
        let cells = self
            .num_days
            .checked_mul(self.num_staff)
            .and_then(|v| v.checked_mul(self.num_slots))
            .ok_or_else(|| "num_days * num_staff * num_slots が大きすぎます".to_string())?;
        if cells > MAX_PROBLEM_CELLS {
            return Err(format!(
                "問題サイズが上限を超えています（{cells} > {MAX_PROBLEM_CELLS}）"
            ));
        }
        Ok(cells)
    }

    /// 評価・探索が添字アクセスする全配列の長さが次元と一致することを検査する。
    /// 不一致のまま評価するとスライス範囲外でパニックするため、事前に Err にする。
    pub fn validate_dimensions(&self) -> Result<(), String> {
        let dns = self.total_cells()?;
        let ds = self
            .num_days
            .checked_mul(self.num_slots)
            .ok_or_else(|| "num_days * num_slots が大きすぎます".to_string())?;
        expect_len("slots", self.slots.len(), self.num_slots)?;
        expect_len("staff", self.staff.len(), self.num_staff)?;
        expect_len("needed_staff", self.needed_staff.len(), ds)?;
        expect_len("needed_qualified", self.needed_qualified.len(), ds)?;
        expect_len("is_binding", self.is_binding.len(), ds)?;
        expect_len("is_closed_day", self.is_closed_day.len(), self.num_days)?;
        expect_len("unavailable", self.unavailable.len(), dns)?;
        expect_len("day_epochs", self.day_epochs.len(), self.num_days)?;
        Ok(())
    }

    /// 次元検査に加えて、割当配列（D*N*S）の長さも検査する。
    pub fn validate_assignments(&self, assignments: &[u8]) -> Result<(), String> {
        self.validate_dimensions()?;
        expect_len("assignments", assignments.len(), self.total_cells()?)
    }
}

pub fn evaluate_schedule(problem: &EvalProblem, assignments: &[u8]) -> EvalResult {
    let d_cnt = problem.num_days;
    let n_cnt = problem.num_staff;
    let s_cnt = problem.num_slots;

    let mut hard_count: i64 = 0;
    let mut medium_penalty: f64 = 0.0;
    let mut soft_penalty: f64 = 0.0;
    let mut violated_days = vec![false; d_cnt];

    let mut overstaff_slots: i64 = 0;
    let mut break_overlap_found = false;

    // 1. Day x Slot checks (shortfall, qualified, opening coverage, overstaff, break overlap)
    for d in 0..d_cnt {
        let mut day_has_violation = false;
        for s in 0..s_cnt {
            let ds_idx = d * s_cnt + s;
            let needed = problem.needed_staff[ds_idx];
            let needed_q = problem.needed_qualified[ds_idx];
            let binding = problem.is_binding[ds_idx];

            let mut actual = 0i32;
            let mut hoikushi_q = 0usize;
            let mut nurse_q = 0usize;
            let mut on_duty = 0i32;
            let mut breaks = 0i32;

            for n in 0..n_cnt {
                let cell = assignments[(d * n_cnt + n) * s_cnt + s];
                if cell == CELL_WORK {
                    actual += 1;
                    on_duty += 1;
                    let st = &problem.staff[n];
                    if st.is_hoikushi {
                        hoikushi_q += 1;
                    } else if st.is_nurse {
                        nurse_q += 1;
                    }
                } else if cell == CELL_BREAK {
                    on_duty += 1;
                    breaks += 1;
                }
            }

            let actual_q = if problem.qualified_extra_nurses {
                (hoikushi_q + nurse_q) as i32
            } else if problem.nurse_as_qualified_cap > 0 {
                (hoikushi_q + nurse_q.min(problem.nurse_as_qualified_cap)) as i32
            } else {
                hoikushi_q as i32
            };

            if binding {
                if actual < needed {
                    hard_count += (needed - actual) as i64;
                    day_has_violation = true;
                }
                if actual_q < needed_q {
                    hard_count += (needed_q - actual_q) as i64;
                    day_has_violation = true;
                }
                if problem.opening_over_11h && needed > 0 && actual < 2 {
                    hard_count += 1;
                    day_has_violation = true;
                }
            }

            if needed > 0 && actual > needed {
                overstaff_slots += (actual - needed) as i64;
            }

            if on_duty > 0 && breaks > 1 {
                let limit = ((0.25 * (on_duty as f64)) as i32).max(1);
                if breaks > limit && !break_overlap_found {
                    break_overlap_found = true;
                    soft_penalty += 10.0;
                    day_has_violation = true;
                }
            }
        }
        if day_has_violation {
            violated_days[d] = true;
        }
    }

    if overstaff_slots > 0 {
        medium_penalty += (overstaff_slots as f64) * problem.weights.overstaff_penalty;
    }

    // 2. Per-staff checks
    let mut daily_work_mins = vec![0i32; d_cnt];
    let mut worked_day_flags = vec![false; d_cnt];
    let mut first_active_slot = vec![-1i32; d_cnt];
    let mut last_active_slot = vec![-1i32; d_cnt];

    for n in 0..n_cnt {
        let st = &problem.staff[n];
        if !st.is_placeable {
            continue;
        }

        let mut early_days = 0i32;
        let mut late_days = 0i32;

        for d in 0..d_cnt {
            let mut work_mins = 0i32;
            let mut break_mins = 0i32;
            let mut work_runs = 0i32;
            let mut break_runs = 0i32;
            let mut prev_work = false;
            let mut prev_break = false;
            let mut has_early = false;
            let mut has_late = false;
            let mut first_act = -1i32;
            let mut last_act = -1i32;
            let mut outside_contract = false;

            let base_idx = (d * n_cnt + n) * s_cnt;
            for s in 0..s_cnt {
                let cell = assignments[base_idx + s];
                let slot = &problem.slots[s];
                if cell == CELL_WORK {
                    work_mins += slot.minutes;
                    if !prev_work {
                        work_runs += 1;
                    }
                    prev_work = true;
                    prev_break = false;

                    if first_act < 0 {
                        first_act = s as i32;
                    }
                    last_act = s as i32;

                    if problem.unavailable[base_idx + s] {
                        soft_penalty += problem.weights.preference_miss_penalty * 10.0;
                        violated_days[d] = true;
                    }
                    if problem.is_closed_day[d] {
                        hard_count += 1;
                        violated_days[d] = true;
                    }
                    if slot.start_minutes < st.earliest_start_min
                        || slot.end_minutes > st.latest_end_min
                    {
                        outside_contract = true;
                    }
                    if slot.kind == SLOT_EARLY {
                        has_early = true;
                    } else if slot.kind == SLOT_LATE {
                        has_late = true;
                    }
                } else if cell == CELL_BREAK {
                    break_mins += slot.minutes;
                    if !prev_break {
                        break_runs += 1;
                    }
                    prev_break = true;
                    prev_work = false;
                    if first_act < 0 {
                        first_act = s as i32;
                    }
                    last_act = s as i32;
                } else {
                    prev_work = false;
                    prev_break = false;
                }
            }

            daily_work_mins[d] = work_mins;
            worked_day_flags[d] = work_mins > 0;
            first_active_slot[d] = first_act;
            last_active_slot[d] = last_act;

            if work_mins == 0 {
                continue;
            }

            if has_early {
                early_days += 1;
            }
            if has_late {
                late_days += 1;
            }
            if outside_contract {
                soft_penalty += 5.0;
                violated_days[d] = true;
            }

            if work_mins > st.daily_cap_minutes {
                hard_count += 1;
                violated_days[d] = true;
            }
            if work_mins > 480 && (!st.overtime_allowed || !st.has_36_agreement) {
                hard_count += 1;
                violated_days[d] = true;
            }
            if st.min_daily_minutes > 0 && work_mins < st.min_daily_minutes {
                soft_penalty += 5.0;
                violated_days[d] = true;
            }
            if st.max_daily_minutes > 0 && work_mins > st.max_daily_minutes {
                hard_count += 1;
                violated_days[d] = true;
            }

            let stat_break = required_break_minutes(work_mins as i64) as i32;
            let mut req_break = stat_break;
            if work_mins > 360 {
                req_break = req_break.max(st.target_break_minutes);
            }
            if req_break > 0 && break_mins < req_break {
                if stat_break > break_mins {
                    hard_count += 1;
                } else {
                    soft_penalty += problem.weights.break_deficit_penalty;
                }
                violated_days[d] = true;
            }
            if break_runs > 1 {
                soft_penalty += problem.weights.break_conflict_penalty;
                violated_days[d] = true;
            }
            if work_runs > st.max_work_blocks {
                if work_runs >= 3 {
                    hard_count += 1;
                } else {
                    soft_penalty += problem.weights.split_duty_penalty;
                }
                violated_days[d] = true;
            }
        }

        // Consecutive days
        if st.max_consecutive_days > 0 {
            let mut streak = 0i32;
            let mut worst_streak = 0i32;
            for &worked in worked_day_flags.iter().take(d_cnt) {
                if worked {
                    streak += 1;
                    if streak > worst_streak {
                        worst_streak = streak;
                    }
                } else {
                    streak = 0;
                }
            }
            if worst_streak > st.max_consecutive_days {
                hard_count += 1;
            }
        }

        // Weekly windows (7-day chunks)
        if d_cnt >= 1 {
            let mut w_start = 0;
            while w_start < d_cnt {
                let w_end = (w_start + 7).min(d_cnt);
                let mut w_mins = 0i32;
                let mut w_days = 0i32;
                for d in w_start..w_end {
                    w_mins += daily_work_mins[d];
                    if worked_day_flags[d] {
                        w_days += 1;
                    }
                }
                if w_mins > 44 * 60 {
                    if !st.has_36_agreement || !st.overtime_allowed {
                        hard_count += 1;
                    } else {
                        medium_penalty += 50.0;
                    }
                }
                if st.max_weekly_days > 0 && w_days > st.max_weekly_days {
                    soft_penalty += 5.0;
                }
                w_start += 7;
            }
        }

        // Rest hours between consecutive days
        for d in 0..d_cnt.saturating_sub(1) {
            let prev_last = last_active_slot[d];
            let cur_first = first_active_slot[d + 1];
            if prev_last >= 0 && cur_first >= 0 {
                let day_diff = problem.day_epochs[d + 1] - problem.day_epochs[d];
                let rest = day_diff * 24 * 60
                    - problem.slots[prev_last as usize].end_minutes
                    + problem.slots[cur_first as usize].start_minutes;
                if rest < st.min_rest_minutes {
                    hard_count += 1;
                    violated_days[d + 1] = true;
                }
            }
        }

        if st.avoid_early && early_days > st.max_early_shifts {
            soft_penalty += 20.0;
        }
        if st.avoid_late && late_days > st.max_late_shifts {
            soft_penalty += 20.0;
        }
    }

    EvalResult {
        score: EvalScore {
            hard_score: -hard_count,
            medium_score: -medium_penalty,
            soft_score: -soft_penalty,
        },
        violated_days,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// D 日 × N 人 × S コマの、配列長がすべて正しい問題 JSON を作る。
    pub(crate) fn problem_json(d: usize, n: usize, s: usize) -> String {
        let slots: Vec<String> = (0..s)
            .map(|i| {
                format!(
                    r#"{{"start_minutes":{},"end_minutes":{},"minutes":30,"kind":0}}"#,
                    480 + i * 30,
                    510 + i * 30
                )
            })
            .collect();
        let staff = r#"{"is_placeable":true,"is_hoikushi":true,"is_nurse":false,"daily_cap_minutes":480,"overtime_allowed":false,"has_36_agreement":false,"earliest_start_min":0,"latest_end_min":1440,"min_daily_minutes":0,"max_daily_minutes":600,"max_consecutive_days":6,"max_weekly_days":5,"min_rest_minutes":660,"target_break_minutes":60,"max_work_blocks":2,"avoid_early":false,"max_early_shifts":0,"avoid_late":false,"max_late_shifts":0}"#;
        let staffs: Vec<&str> = (0..n).map(|_| staff).collect();
        let zeros = |len: usize| vec!["0"; len].join(",");
        let falses = |len: usize| vec!["false"; len].join(",");
        let epochs: Vec<String> = (0..d).map(|i| (20000 + i).to_string()).collect();
        format!(
            r#"{{"num_days":{d},"num_staff":{n},"num_slots":{s},
            "slots":[{}],"staff":[{}],
            "needed_staff":[{}],"needed_qualified":[{}],"is_binding":[{}],
            "is_closed_day":[{}],"unavailable":[{}],"day_epochs":[{}],
            "nurse_as_qualified_cap":0,"qualified_extra_nurses":false,"opening_over_11h":false,
            "weights":{{"shortfall_penalty":1000.0,"overstaff_penalty":1.0,"break_deficit_penalty":6000.0,
            "split_duty_penalty":1.0,"preference_miss_penalty":1.0,"break_conflict_penalty":1.0}}}}"#,
            slots.join(","),
            staffs.join(","),
            zeros(d * s),
            zeros(d * s),
            falses(d * s),
            falses(d),
            falses(d * n * s),
            epochs.join(",")
        )
    }

    fn parse(json: &str) -> EvalProblem {
        serde_json::from_str(json).expect("テスト用 JSON が不正")
    }

    #[test]
    fn valid_problem_passes_validation_and_evaluates() {
        let problem = parse(&problem_json(2, 3, 4));
        let assignments = vec![0u8; 2 * 3 * 4];
        problem.validate_assignments(&assignments).unwrap();
        let _ = evaluate_schedule(&problem, &assignments);
    }

    #[test]
    fn rejects_empty_assignments_for_non_empty_problem() {
        // 再現ケース: num_days=1, num_staff=1, num_slots=4 なのに assignments が空
        let problem = parse(&problem_json(1, 1, 4));
        let err = problem.validate_assignments(&[]).unwrap_err();
        assert!(err.contains("assignments"));
    }

    #[test]
    fn rejects_mismatched_array_lengths() {
        let mut problem = parse(&problem_json(2, 2, 3));
        problem.needed_staff.pop();
        assert!(problem.validate_dimensions().unwrap_err().contains("needed_staff"));

        let mut problem = parse(&problem_json(2, 2, 3));
        problem.day_epochs.pop();
        assert!(problem.validate_dimensions().unwrap_err().contains("day_epochs"));

        let mut problem = parse(&problem_json(2, 2, 3));
        problem.unavailable.push(false);
        assert!(problem.validate_dimensions().unwrap_err().contains("unavailable"));

        let mut problem = parse(&problem_json(2, 2, 3));
        problem.slots.pop();
        assert!(problem.validate_dimensions().unwrap_err().contains("slots"));

        let mut problem = parse(&problem_json(2, 2, 3));
        problem.staff.pop();
        assert!(problem.validate_dimensions().unwrap_err().contains("staff"));
    }

    #[test]
    fn rejects_overflowing_and_oversized_dimensions() {
        let mut problem = parse(&problem_json(1, 1, 1));
        problem.num_days = usize::MAX;
        problem.num_staff = 2;
        assert!(problem.validate_dimensions().unwrap_err().contains("大きすぎ"));

        let mut problem = parse(&problem_json(1, 1, 1));
        problem.num_days = 10_000;
        problem.num_staff = 10_000;
        problem.num_slots = 10_000;
        assert!(problem.validate_dimensions().unwrap_err().contains("上限"));
    }
}
