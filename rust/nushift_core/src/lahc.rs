use serde::{Deserialize, Serialize};

use crate::evaluator::{
    evaluate_schedule, EvalProblem, EvalScore, CELL_WORK, MAX_PROBLEM_CELLS,
};

#[derive(Debug, Clone, Deserialize)]
pub struct PatternSpec {
    /// Length S: 0=OFF, 1=WORK, 2=BREAK
    pub cells: Vec<u8>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LahcRequest {
    pub problem: EvalProblem,
    /// D * N * S
    pub initial_assignments: Vec<u8>,
    /// D * N * S
    pub fixed: Vec<bool>,
    pub patterns: Vec<PatternSpec>,
    pub max_iterations: usize,
    pub lahc_size: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct LahcResponse {
    pub assignments: Vec<u8>,
    pub improved: bool,
    pub steps: usize,
    pub best_hard_score: i64,
    pub best_medium_score: f64,
    pub best_soft_score: f64,
}

/// LAHC の履歴長の上限（`vec![score; lahc_size]` による過大確保を防ぐ）。
pub const MAX_LAHC_SIZE: usize = 1_000_000;
/// 候補パターン数の上限。
pub const MAX_PATTERNS: usize = 10_000;

impl LahcRequest {
    /// 問題の次元と各配列の長さが一致することを検査する（不一致なら探索前に Err）。
    pub fn validate(&self) -> Result<(), String> {
        self.problem.validate_assignments(&self.initial_assignments)?;
        let cells = self.problem.total_cells()?;
        if self.fixed.len() != cells {
            return Err(format!(
                "fixed の長さが不正です（期待 {cells} / 実際 {}）",
                self.fixed.len()
            ));
        }
        if self.lahc_size > MAX_LAHC_SIZE {
            return Err(format!("lahc_size が上限（{MAX_LAHC_SIZE}）を超えています"));
        }
        if self.patterns.len() > MAX_PATTERNS {
            return Err(format!("patterns の数が上限（{MAX_PATTERNS}）を超えています"));
        }
        let day_staff = self
            .problem
            .num_days
            .checked_mul(self.problem.num_staff)
            .and_then(|v| v.checked_mul(self.patterns.len()))
            .ok_or_else(|| "patterns の組み合わせ数が大きすぎます".to_string())?;
        if day_staff > MAX_PROBLEM_CELLS {
            return Err("patterns の組み合わせ数が上限を超えています".to_string());
        }
        for (i, pat) in self.patterns.iter().enumerate() {
            if pat.cells.len() != self.problem.num_slots {
                return Err(format!(
                    "patterns[{i}].cells の長さが不正です（期待 {} / 実際 {}）",
                    self.problem.num_slots,
                    pat.cells.len()
                ));
            }
        }
        Ok(())
    }
}

pub fn run_lahc(req: &LahcRequest) -> LahcResponse {
    let p = &req.problem;
    let d_cnt = p.num_days;
    let n_cnt = p.num_staff;
    let s_cnt = p.num_slots;

    let mut current = req.initial_assignments.clone();
    let initial_eval = evaluate_schedule(p, &current);
    let mut current_score = initial_eval.score;
    let mut current_violated = initial_eval.violated_days;

    let mut best = current.clone();
    let mut best_score = current_score;
    let mut best_violated = current_violated.clone();

    let hist_len = req.lahc_size.max(1);
    let mut lahc_history: Vec<EvalScore> = vec![current_score; hist_len];
    let mut improved = false;
    let mut step: usize = 0;

    // Precompute staff-day fixed flags: D * N
    let mut staff_day_fixed = vec![false; d_cnt * n_cnt];
    for d in 0..d_cnt {
        for n in 0..n_cnt {
            let base = (d * n_cnt + n) * s_cnt;
            staff_day_fixed[d * n_cnt + n] = (0..s_cnt).any(|s| req.fixed[base + s]);
        }
    }

    // Precompute pattern feasibility per (d, n, pat) -> bool (no unavailable WORK slot)
    let pat_cnt = req.patterns.len();
    let mut pat_allowed = vec![true; d_cnt * n_cnt * pat_cnt];
    for d in 0..d_cnt {
        for n in 0..n_cnt {
            let base = (d * n_cnt + n) * s_cnt;
            for (pi, pat) in req.patterns.iter().enumerate() {
                let ok = (0..s_cnt).all(|s| !(pat.cells[s] == CELL_WORK && p.unavailable[base + s]));
                pat_allowed[(d * n_cnt + n) * pat_cnt + pi] = ok;
            }
        }
    }

    let placeable_indices: Vec<usize> = (0..n_cnt).filter(|&n| p.staff[n].is_placeable).collect();
    let mut trial = current.clone();

    for _iter in 0..req.max_iterations {
        if best_score.hard_score == 0 && !best_violated.iter().any(|&v| v) {
            break;
        }

        let any_violated = best_violated.iter().any(|&v| v);
        let mut any_move_accepted = false;

        for target_day in 0..d_cnt {
            if any_violated && !best_violated[target_day] {
                continue;
            }

            let mut working_staff = Vec::new();
            let mut off_staff = Vec::new();
            for &n in &placeable_indices {
                let base = (target_day * n_cnt + n) * s_cnt;
                let is_working = (0..s_cnt).any(|s| current[base + s] == CELL_WORK);
                if is_working {
                    working_staff.push(n);
                } else {
                    off_staff.push(n);
                }
            }

            // Move 1: SwapMove
            if working_staff.len() >= 2 {
                'swap_outer: for i in 0..working_staff.len() {
                    let s1 = working_staff[i];
                    if staff_day_fixed[target_day * n_cnt + s1] {
                        continue;
                    }
                    for &s2 in working_staff.iter().skip(i + 1) {
                        if staff_day_fixed[target_day * n_cnt + s2] {
                            continue;
                        }

                        let b1 = (target_day * n_cnt + s1) * s_cnt;
                        let b2 = (target_day * n_cnt + s2) * s_cnt;
                        trial[b1..(b1 + s_cnt)].copy_from_slice(&current[b2..(b2 + s_cnt)]);
                        trial[b2..(b2 + s_cnt)].copy_from_slice(&current[b1..(b1 + s_cnt)]);

                        let eval = evaluate_schedule(p, &trial);
                        let hist_idx = step % hist_len;
                        if eval.score.is_ge(&lahc_history[hist_idx]) {
                            current[b1..b1 + s_cnt].copy_from_slice(&trial[b1..b1 + s_cnt]);
                            current[b2..b2 + s_cnt].copy_from_slice(&trial[b2..b2 + s_cnt]);
                            current_score = eval.score;
                            current_violated = eval.violated_days;
                            any_move_accepted = true;

                            if eval.score.is_better_than(&best_score) {
                                best.copy_from_slice(&current);
                                best_score = eval.score;
                                best_violated = current_violated.clone();
                                improved = true;
                            }
                        } else {
                            // Revert trial
                            trial[b1..b1 + s_cnt].copy_from_slice(&current[b1..b1 + s_cnt]);
                            trial[b2..b2 + s_cnt].copy_from_slice(&current[b2..b2 + s_cnt]);
                        }

                        lahc_history[hist_idx] = current_score;
                        step += 1;
                        if any_move_accepted {
                            break 'swap_outer;
                        }
                    }
                }
            }

            if any_move_accepted {
                continue;
            }

            // Move 2: ChangeMove
            'change_outer: for &n in &working_staff {
                if staff_day_fixed[target_day * n_cnt + n] {
                    continue;
                }
                let base = (target_day * n_cnt + n) * s_cnt;
                for (pi, pat) in req.patterns.iter().enumerate() {
                    if !pat_allowed[(target_day * n_cnt + n) * pat_cnt + pi] {
                        continue;
                    }
                    trial[base..base + s_cnt].copy_from_slice(&pat.cells);

                    let eval = evaluate_schedule(p, &trial);
                    let hist_idx = step % hist_len;
                    if eval.score.is_ge(&lahc_history[hist_idx]) {
                        current[base..base + s_cnt].copy_from_slice(&trial[base..base + s_cnt]);
                        current_score = eval.score;
                        current_violated = eval.violated_days;
                        any_move_accepted = true;

                        if eval.score.is_better_than(&best_score) {
                            best.copy_from_slice(&current);
                            best_score = eval.score;
                            best_violated = current_violated.clone();
                            improved = true;
                        }
                    } else {
                        trial[base..base + s_cnt].copy_from_slice(&current[base..base + s_cnt]);
                    }

                    lahc_history[hist_idx] = current_score;
                    step += 1;
                    if any_move_accepted {
                        break 'change_outer;
                    }
                }
            }

            if any_move_accepted {
                continue;
            }

            // Move 3: AddShiftMove
            'add_outer: for &n in &off_staff {
                if staff_day_fixed[target_day * n_cnt + n] {
                    continue;
                }
                let base = (target_day * n_cnt + n) * s_cnt;
                for (pi, pat) in req.patterns.iter().enumerate() {
                    if !pat_allowed[(target_day * n_cnt + n) * pat_cnt + pi] {
                        continue;
                    }
                    trial[base..base + s_cnt].copy_from_slice(&pat.cells);

                    let eval = evaluate_schedule(p, &trial);
                    let hist_idx = step % hist_len;
                    if eval.score.is_ge(&lahc_history[hist_idx]) {
                        current[base..base + s_cnt].copy_from_slice(&trial[base..base + s_cnt]);
                        current_score = eval.score;
                        current_violated = eval.violated_days;
                        any_move_accepted = true;

                        if eval.score.is_better_than(&best_score) {
                            best.copy_from_slice(&current);
                            best_score = eval.score;
                            best_violated = current_violated.clone();
                            improved = true;
                        }
                    } else {
                        trial[base..base + s_cnt].copy_from_slice(&current[base..base + s_cnt]);
                    }

                    lahc_history[hist_idx] = current_score;
                    step += 1;
                    if any_move_accepted {
                        break 'add_outer;
                    }
                }
            }
        }

        if !any_move_accepted {
            break;
        }
    }

    LahcResponse {
        assignments: best,
        improved,
        steps: step,
        best_hard_score: best_score.hard_score,
        best_medium_score: best_score.medium_score,
        best_soft_score: best_score.soft_score,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evaluator::tests::problem_json;

    fn request(d: usize, n: usize, s: usize) -> LahcRequest {
        let cells = d * n * s;
        let json = format!(
            r#"{{"problem":{},"initial_assignments":[{}],"fixed":[{}],
            "patterns":[{{"cells":[{}]}}],"max_iterations":5,"lahc_size":3}}"#,
            problem_json(d, n, s),
            vec!["0"; cells].join(","),
            vec!["false"; cells].join(","),
            vec!["1"; s].join(",")
        );
        serde_json::from_str(&json).expect("テスト用 JSON が不正")
    }

    #[test]
    fn valid_request_passes_and_runs() {
        let req = request(2, 2, 3);
        req.validate().unwrap();
        let resp = run_lahc(&req);
        assert_eq!(resp.assignments.len(), 2 * 2 * 3);
    }

    #[test]
    fn rejects_short_fixed_and_assignments() {
        let mut req = request(2, 2, 3);
        req.fixed.pop();
        assert!(req.validate().unwrap_err().contains("fixed"));

        let mut req = request(2, 2, 3);
        req.initial_assignments.clear();
        assert!(req.validate().unwrap_err().contains("assignments"));
    }

    #[test]
    fn rejects_pattern_with_wrong_slot_count() {
        let mut req = request(1, 1, 4);
        req.patterns[0].cells.pop();
        assert!(req.validate().unwrap_err().contains("patterns[0]"));
    }

    #[test]
    fn rejects_huge_lahc_size_and_pattern_count() {
        let mut req = request(1, 1, 2);
        req.lahc_size = MAX_LAHC_SIZE + 1;
        assert!(req.validate().unwrap_err().contains("lahc_size"));

        let mut req = request(1, 1, 2);
        let pattern = req.patterns[0].clone();
        req.patterns = vec![pattern; MAX_PATTERNS + 1];
        assert!(req.validate().unwrap_err().contains("patterns"));
    }
}
