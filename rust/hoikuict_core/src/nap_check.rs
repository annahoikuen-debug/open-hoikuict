use serde::{Deserialize, Serialize};

// ============================================================================
// 午睡チェック（nap_check）ロジック
//
// Python 側 nap_check_service.py の get_next_posture / generate_time_slots /
// get_current_nearest_slot を Rust 側に移植し、PyO3 JSON 境界で公開する。
// ============================================================================

const POSTURE_CYCLE: &[&str] = &["", "back", "right", "left", "prone", "awake"];

// ---------------------------------------------------------------------------
// get_next_posture
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct GetNextPostureInput {
    pub current: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct GetNextPostureOutput {
    pub next_posture: String,
}

pub fn get_next_posture(input: &GetNextPostureInput) -> Result<GetNextPostureOutput, String> {
    let curr = input.current.as_deref().unwrap_or("");
    let idx = POSTURE_CYCLE.iter().position(|&p| p == curr).unwrap_or(0);
    let next_idx = (idx + 1) % POSTURE_CYCLE.len();
    Ok(GetNextPostureOutput {
        next_posture: POSTURE_CYCLE[next_idx].to_string(),
    })
}

// ---------------------------------------------------------------------------
// generate_time_slots
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct GenerateTimeSlotsInput {
    pub hour_str: Option<String>,
    pub interval: Option<i32>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct GenerateTimeSlotsOutput {
    pub slots: Vec<String>,
}

pub fn generate_time_slots(input: &GenerateTimeSlotsInput) -> Result<GenerateTimeSlotsOutput, String> {
    let hour = input
        .hour_str
        .as_deref()
        .and_then(|s| s.split(':').next())
        .and_then(|part| part.parse::<i32>().ok())
        .unwrap_or(13);
    let interval = input.interval.unwrap_or(5);
    let interval = if interval == 10 { 10 } else { 5 };
    let mut slots = Vec::new();
    for minute in (0..60).step_by(interval as usize) {
        slots.push(format!("{:02}:{:02}", hour, minute));
    }
    Ok(GenerateTimeSlotsOutput { slots })
}

// ---------------------------------------------------------------------------
// get_current_nearest_slot
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct GetCurrentNearestSlotInput {
    pub hour: Option<i32>,
    pub minute: Option<i32>,
    pub interval: Option<i32>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct GetCurrentNearestSlotOutput {
    pub slot: String,
}

pub fn get_current_nearest_slot(input: &GetCurrentNearestSlotInput) -> Result<GetCurrentNearestSlotOutput, String> {
    let hour = input.hour.unwrap_or(13);
    let minute = input.minute.unwrap_or(0);
    let interval = input.interval.unwrap_or(5);
    let interval = if interval == 10 { 10 } else { 5 };

    let slot = if hour < 11 {
        "11:00".to_string()
    } else if hour > 15 {
        "15:55".to_string()
    } else {
        let nearest_minute = (minute / interval) * interval;
        format!("{:02}:{:02}", hour, nearest_minute)
    };

    Ok(GetCurrentNearestSlotOutput { slot })
}

// ============================================================================
// PyO3 ラッパー
// ============================================================================

use pyo3::prelude::*;

#[pyfunction]
pub fn nap_check_get_next_posture_json(payload_json: &str) -> PyResult<String> {
    let input: GetNextPostureInput = serde_json::from_str(payload_json).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: invalid JSON: {}", e))
    })?;
    let output = get_next_posture(&input).map_err(pyo3::exceptions::PyValueError::new_err)?;
    serde_json::to_string(&output).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: serialize error: {}", e))
    })
}

#[pyfunction]
pub fn nap_check_generate_time_slots_json(payload_json: &str) -> PyResult<String> {
    let input: GenerateTimeSlotsInput = serde_json::from_str(payload_json).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: invalid JSON: {}", e))
    })?;
    let output = generate_time_slots(&input).map_err(pyo3::exceptions::PyValueError::new_err)?;
    serde_json::to_string(&output).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: serialize error: {}", e))
    })
}

#[pyfunction]
pub fn nap_check_get_current_nearest_slot_json(payload_json: &str) -> PyResult<String> {
    let input: GetCurrentNearestSlotInput = serde_json::from_str(payload_json).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: invalid JSON: {}", e))
    })?;
    let output = get_current_nearest_slot(&input).map_err(pyo3::exceptions::PyValueError::new_err)?;
    serde_json::to_string(&output).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: serialize error: {}", e))
    })
}

// ---------------------------------------------------------------------------
// summarize_nap_sheet_status
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RowSlotInfo {
    pub posture: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RowInfo {
    pub slots: Option<Vec<RowSlotInfo>>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SummarizeNapSheetStatusInput {
    pub rows: Vec<RowInfo>,
    pub slots: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SummarizeNapSheetStatusOutput {
    pub total_children: i64,
    pub recorded_children: i64,
    pub prone_children: i64,
    pub total_recorded_slots: i64,
    pub total_expected_slots: i64,
    pub record_rate: f64,
}

pub fn summarize_nap_sheet_status(
    input: &SummarizeNapSheetStatusInput,
) -> Result<SummarizeNapSheetStatusOutput, String> {
    let total_children = input.rows.len() as i64;
    let mut recorded_children = 0i64;
    let mut prone_children = 0i64;
    let mut total_recorded_slots = 0i64;

    for row in &input.rows {
        let mut has_record = false;
        let mut latest_posture = "";

        if let Some(slots) = &row.slots {
            for slot_info in slots {
                if let Some(posture) = &slot_info.posture {
                    if !posture.is_empty() {
                        has_record = true;
                        total_recorded_slots += 1;
                    }
                    latest_posture = posture;
                }
            }
        }

        if has_record {
            recorded_children += 1;
        }
        if latest_posture == "prone" {
            prone_children += 1;
        }
    }

    let total_expected = total_children * input.slots.len() as i64;
    let record_rate = if total_expected > 0 {
        total_recorded_slots as f64 / total_expected as f64
    } else {
        0.0
    };

    Ok(SummarizeNapSheetStatusOutput {
        total_children,
        recorded_children,
        prone_children,
        total_recorded_slots,
        total_expected_slots: total_expected,
        record_rate: (record_rate * 10000.0).round() / 10000.0,
    })
}

#[pyfunction]
pub fn nap_check_summarize_nap_sheet_status_json(payload_json: &str) -> PyResult<String> {
    let input: SummarizeNapSheetStatusInput = serde_json::from_str(payload_json).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: invalid JSON: {}", e))
    })?;
    let output = summarize_nap_sheet_status(&input).map_err(pyo3::exceptions::PyValueError::new_err)?;
    serde_json::to_string(&output).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: serialize error: {}", e))
    })
}

// ============================================================================
// 単体テスト
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    // ---- get_next_posture ----

    #[test]
    fn get_next_posture_empty_returns_back() {
        let input = GetNextPostureInput { current: None };
        let output = get_next_posture(&input).unwrap();
        assert_eq!(output.next_posture, "back");
    }

    #[test]
    fn get_next_posture_back_to_right() {
        let input = GetNextPostureInput {
            current: Some("back".to_string()),
        };
        let output = get_next_posture(&input).unwrap();
        assert_eq!(output.next_posture, "right");
    }

    #[test]
    fn get_next_posture_right_to_left() {
        let input = GetNextPostureInput {
            current: Some("right".to_string()),
        };
        let output = get_next_posture(&input).unwrap();
        assert_eq!(output.next_posture, "left");
    }

    #[test]
    fn get_next_posture_left_to_prone() {
        let input = GetNextPostureInput {
            current: Some("left".to_string()),
        };
        let output = get_next_posture(&input).unwrap();
        assert_eq!(output.next_posture, "prone");
    }

    #[test]
    fn get_next_posture_prone_to_awake() {
        let input = GetNextPostureInput {
            current: Some("prone".to_string()),
        };
        let output = get_next_posture(&input).unwrap();
        assert_eq!(output.next_posture, "awake");
    }

    #[test]
    fn get_next_posture_awake_to_empty() {
        let input = GetNextPostureInput {
            current: Some("awake".to_string()),
        };
        let output = get_next_posture(&input).unwrap();
        assert_eq!(output.next_posture, "");
    }

    #[test]
    fn get_next_posture_unknown_returns_back() {
        let input = GetNextPostureInput {
            current: Some("unknown".to_string()),
        };
        let output = get_next_posture(&input).unwrap();
        assert_eq!(output.next_posture, "back");
    }

    // ---- generate_time_slots ----

    #[test]
    fn generate_time_slots_default_13_00_interval_5() {
        let input = GenerateTimeSlotsInput {
            hour_str: Some("13:00".to_string()),
            interval: None,
        };
        let output = generate_time_slots(&input).unwrap();
        assert_eq!(output.slots.len(), 12);
        assert_eq!(output.slots[0], "13:00");
        assert_eq!(output.slots[1], "13:05");
        assert_eq!(output.slots[11], "13:55");
    }

    #[test]
    fn generate_time_slots_interval_10() {
        let input = GenerateTimeSlotsInput {
            hour_str: Some("13:00".to_string()),
            interval: Some(10),
        };
        let output = generate_time_slots(&input).unwrap();
        assert_eq!(output.slots.len(), 6);
        assert_eq!(output.slots[0], "13:00");
        assert_eq!(output.slots[1], "13:10");
        assert_eq!(output.slots[5], "13:50");
    }

    #[test]
    fn generate_time_slots_invalid_hour_defaults_13() {
        let input = GenerateTimeSlotsInput {
            hour_str: Some("not-a-time".to_string()),
            interval: None,
        };
        let output = generate_time_slots(&input).unwrap();
        assert_eq!(output.slots[0], "13:00");
    }

    #[test]
    fn generate_time_slots_hour_11() {
        let input = GenerateTimeSlotsInput {
            hour_str: Some("11:00".to_string()),
            interval: Some(5),
        };
        let output = generate_time_slots(&input).unwrap();
        assert_eq!(output.slots[0], "11:00");
        assert_eq!(output.slots[11], "11:55");
    }

    #[test]
    fn generate_time_slots_hour_15() {
        let input = GenerateTimeSlotsInput {
            hour_str: Some("15:00".to_string()),
            interval: Some(5),
        };
        let output = generate_time_slots(&input).unwrap();
        assert_eq!(output.slots[0], "15:00");
        assert_eq!(output.slots[11], "15:55");
    }

    // ---- get_current_nearest_slot ----

    #[test]
    fn get_current_nearest_slot_default() {
        let input = GetCurrentNearestSlotInput {
            hour: None,
            minute: None,
            interval: None,
        };
        let output = get_current_nearest_slot(&input).unwrap();
        assert_eq!(output.slot, "13:00");
    }

    #[test]
    fn get_current_nearest_slot_hour_13_minute_7_interval_5() {
        let input = GetCurrentNearestSlotInput {
            hour: Some(13),
            minute: Some(7),
            interval: Some(5),
        };
        let output = get_current_nearest_slot(&input).unwrap();
        assert_eq!(output.slot, "13:05");
    }

    #[test]
    fn get_current_nearest_slot_hour_13_minute_7_interval_10() {
        let input = GetCurrentNearestSlotInput {
            hour: Some(13),
            minute: Some(7),
            interval: Some(10),
        };
        let output = get_current_nearest_slot(&input).unwrap();
        assert_eq!(output.slot, "13:00");
    }

    #[test]
    fn get_current_nearest_slot_hour_10_returns_11_00() {
        let input = GetCurrentNearestSlotInput {
            hour: Some(10),
            minute: Some(30),
            interval: Some(5),
        };
        let output = get_current_nearest_slot(&input).unwrap();
        assert_eq!(output.slot, "11:00");
    }

    #[test]
    fn get_current_nearest_slot_hour_16_returns_15_55() {
        let input = GetCurrentNearestSlotInput {
            hour: Some(16),
            minute: Some(0),
            interval: Some(5),
        };
        let output = get_current_nearest_slot(&input).unwrap();
        assert_eq!(output.slot, "15:55");
    }

    #[test]
    fn get_current_nearest_slot_hour_15_minute_58_interval_5() {
        let input = GetCurrentNearestSlotInput {
            hour: Some(15),
            minute: Some(58),
            interval: Some(5),
        };
        let output = get_current_nearest_slot(&input).unwrap();
        assert_eq!(output.slot, "15:55");
    }

    #[test]
    fn get_current_nearest_slot_hour_15_minute_57_interval_5() {
        let input = GetCurrentNearestSlotInput {
            hour: Some(15),
            minute: Some(57),
            interval: Some(5),
        };
        let output = get_current_nearest_slot(&input).unwrap();
        assert_eq!(output.slot, "15:55");
    }

    // ---- summarize_nap_sheet_status ----

    #[test]
    fn summarize_nap_sheet_status_all_empty() {
        let input = SummarizeNapSheetStatusInput {
            rows: vec![
                RowInfo { slots: None },
                RowInfo { slots: Some(vec![]) },
            ],
            slots: vec!["13:00".to_string(), "13:05".to_string()],
        };
        let output = summarize_nap_sheet_status(&input).unwrap();
        assert_eq!(output.total_children, 2);
        assert_eq!(output.recorded_children, 0);
        assert_eq!(output.prone_children, 0);
        assert_eq!(output.total_recorded_slots, 0);
        assert_eq!(output.total_expected_slots, 4);
        assert_eq!(output.record_rate, 0.0);
    }

    #[test]
    fn summarize_nap_sheet_status_all_recorded() {
        let input = SummarizeNapSheetStatusInput {
            rows: vec![
                RowInfo {
                    slots: Some(vec![
                        RowSlotInfo { posture: Some("back".to_string()) },
                        RowSlotInfo { posture: Some("right".to_string()) },
                    ]),
                },
                RowInfo {
                    slots: Some(vec![
                        RowSlotInfo { posture: Some("prone".to_string()) },
                        RowSlotInfo { posture: Some("awake".to_string()) },
                    ]),
                },
            ],
            slots: vec!["13:00".to_string(), "13:05".to_string()],
        };
        let output = summarize_nap_sheet_status(&input).unwrap();
        assert_eq!(output.total_children, 2);
        assert_eq!(output.recorded_children, 2);
        assert_eq!(output.prone_children, 0);
        assert_eq!(output.total_recorded_slots, 4);
        assert_eq!(output.total_expected_slots, 4);
        assert_eq!(output.record_rate, 1.0);
    }

    #[test]
    fn summarize_nap_sheet_status_partial_recorded() {
        let input = SummarizeNapSheetStatusInput {
            rows: vec![
                RowInfo {
                    slots: Some(vec![
                        RowSlotInfo { posture: Some("back".to_string()) },
                        RowSlotInfo { posture: None },
                    ]),
                },
                RowInfo { slots: None },
            ],
            slots: vec!["13:00".to_string(), "13:05".to_string()],
        };
        let output = summarize_nap_sheet_status(&input).unwrap();
        assert_eq!(output.total_children, 2);
        assert_eq!(output.recorded_children, 1);
        assert_eq!(output.prone_children, 0);
        assert_eq!(output.total_recorded_slots, 1);
        assert_eq!(output.total_expected_slots, 4);
        assert_eq!(output.record_rate, 0.25);
    }

    #[test]
    fn summarize_nap_sheet_status_no_children() {
        let input = SummarizeNapSheetStatusInput {
            rows: vec![],
            slots: vec!["13:00".to_string(), "13:05".to_string()],
        };
        let output = summarize_nap_sheet_status(&input).unwrap();
        assert_eq!(output.total_children, 0);
        assert_eq!(output.recorded_children, 0);
        assert_eq!(output.prone_children, 0);
        assert_eq!(output.total_recorded_slots, 0);
        assert_eq!(output.total_expected_slots, 0);
        assert_eq!(output.record_rate, 0.0);
    }

    #[test]
    fn summarize_nap_sheet_status_empty_slots() {
        let input = SummarizeNapSheetStatusInput {
            rows: vec![RowInfo {
                slots: Some(vec![RowSlotInfo { posture: Some("back".to_string()) }]),
            }],
            slots: vec![],
        };
        let output = summarize_nap_sheet_status(&input).unwrap();
        assert_eq!(output.total_children, 1);
        assert_eq!(output.recorded_children, 1);
        assert_eq!(output.prone_children, 0);
        assert_eq!(output.total_recorded_slots, 1);
        assert_eq!(output.total_expected_slots, 0);
        assert_eq!(output.record_rate, 0.0);
    }
}
