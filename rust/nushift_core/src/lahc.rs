use serde::{Deserialize, Serialize};

use crate::evaluator::{evaluate_schedule, EvalProblem, EvalScore, CELL_WORK};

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
                    for j in (i + 1)..working_staff.len() {
                        let s2 = working_staff[j];
                        if staff_day_fixed[target_day * n_cnt + s2] {
                            continue;
                        }

                        let b1 = (target_day * n_cnt + s1) * s_cnt;
                        let b2 = (target_day * n_cnt + s2) * s_cnt;
                        for k in 0..s_cnt {
                            trial[b1 + k] = current[b2 + k];
                            trial[b2 + k] = current[b1 + k];
                        }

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
