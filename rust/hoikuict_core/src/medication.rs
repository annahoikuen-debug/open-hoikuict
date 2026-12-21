use pyo3::prelude::*;
use serde::{Deserialize, Serialize};

// ============================================================================
// 薬剤投薬・与薬記録のバリデーション（medication）
// Phase R3: R3-24 validate_medication_transition
// ============================================================================

/// 与薬記録のステータス遷移を検証する。
/// Python 側 medication_service の遷移ロジックと等価。
///
/// 有効な遷移:
///   "requested" -> "administered"  (職員が与薬実施を記録)
///   "administered" -> "confirmed"  (第2職員が二重確認)
///   任意 -> "void"                 (無効化、訂正は void のみ)
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ValidateMedicationTransitionInput {
    pub current_status: String,
    pub new_status: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct ValidateMedicationTransitionOutput {
    pub valid: bool,
    pub error: Option<String>,
}

pub fn validate_medication_transition(input: &ValidateMedicationTransitionInput) -> ValidateMedicationTransitionOutput {
    let current = input.current_status.as_str();
    let new = input.new_status.as_str();

    let valid = match current {
        "requested" => new == "administered" || new == "void",
        "administered" => new == "confirmed" || new == "void",
        "confirmed" => new == "void",
        "void" => false, // void からの遷移は不可（訂正は新規レコードで行う）
        _ => false,
    };

    let error = if valid {
        None
    } else {
        Some(format!(
            "invalid medication status transition: {} -> {}",
            current, new
        ))
    };

    ValidateMedicationTransitionOutput { valid, error }
}

// ============================================================================
// PyO3 ラッパー (R3-24)
// ============================================================================

#[pyfunction]
pub fn medication_validate_transition_json(payload_json: &str) -> PyResult<String> {
    let input: ValidateMedicationTransitionInput = serde_json::from_str(payload_json).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: invalid JSON: {}", e))
    })?;
    let output = validate_medication_transition(&input);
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

    #[test]
    fn validate_medication_transition_requested_to_administered_is_valid() {
        let input = ValidateMedicationTransitionInput {
            current_status: "requested".to_string(),
            new_status: "administered".to_string(),
        };
        let out = validate_medication_transition(&input);
        assert!(out.valid);
        assert!(out.error.is_none());
    }

    #[test]
    fn validate_medication_transition_administered_to_confirmed_is_valid() {
        let input = ValidateMedicationTransitionInput {
            current_status: "administered".to_string(),
            new_status: "confirmed".to_string(),
        };
        let out = validate_medication_transition(&input);
        assert!(out.valid);
        assert!(out.error.is_none());
    }

    #[test]
    fn validate_medication_transition_any_to_void_is_valid() {
        for current in ["requested", "administered", "confirmed"] {
            let input = ValidateMedicationTransitionInput {
                current_status: current.to_string(),
                new_status: "void".to_string(),
            };
            let out = validate_medication_transition(&input);
            assert!(out.valid, "{} -> void should be valid", current);
            assert!(out.error.is_none());
        }
    }

    #[test]
    fn validate_medication_transition_void_has_no_outgoing() {
        let input = ValidateMedicationTransitionInput {
            current_status: "void".to_string(),
            new_status: "administered".to_string(),
        };
        let out = validate_medication_transition(&input);
        assert!(!out.valid);
        assert!(out.error.is_some());
    }

    #[test]
    fn validate_medication_transition_requested_to_confirmed_is_invalid() {
        let input = ValidateMedicationTransitionInput {
            current_status: "requested".to_string(),
            new_status: "confirmed".to_string(),
        };
        let out = validate_medication_transition(&input);
        assert!(!out.valid);
        assert!(out.error.is_some());
    }

    #[test]
    fn validate_medication_transition_administered_to_administered_is_invalid() {
        let input = ValidateMedicationTransitionInput {
            current_status: "administered".to_string(),
            new_status: "administered".to_string(),
        };
        let out = validate_medication_transition(&input);
        assert!(!out.valid);
        assert!(out.error.is_some());
    }

    #[test]
    fn validate_medication_transition_unknown_status_is_invalid() {
        let input = ValidateMedicationTransitionInput {
            current_status: "unknown".to_string(),
            new_status: "administered".to_string(),
        };
        let out = validate_medication_transition(&input);
        assert!(!out.valid);
        assert!(out.error.is_some());
    }
}
