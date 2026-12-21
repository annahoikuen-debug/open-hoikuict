"""survey_service の Python vs Rust 等価テスト。

- `survey_effective_status_key` vs `survey_evaluate_status_json`
- `closes_soon` vs `survey_closes_soon_json`
- `survey_matches_parent_targets` vs `survey_matches_parent_targets_json`
- `validate_survey_definition` vs `survey_validate_definition_json`
- `normalize_question_specs` vs `survey_normalize_questions_json`
- `sanitize_csv_header_label` vs `survey_sanitize_csv_header`
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))


@pytest.fixture(scope="module")
def core(rust_core):
    if isinstance(rust_core, str):
        pytest.skip(rust_core)
    return rust_core


# ============================================================================
# survey_effective_status_key
# ============================================================================


def test_survey_effective_status_key_draft(core):
    got = json.loads(core.survey_evaluate_status_json("draft", None, None, None))
    assert got == "draft"


def test_sanitize_csv_header_label_japanese_truncation(core):
    long_jp = "あ" * 50
    got = core.survey_sanitize_csv_header(long_jp)
    assert len(got) == 40
    assert got == "あ" * 40


def test_validate_survey_definition_japanese_255_chars(core):
    payload = {
        "title": "あ" * 255,
        "audience_type": "parent",
        "answer_unit": "family",
        "target_type": "all",
        "target_value": None,
        "questions": [{"label": "Q1", "question_type": "text_short", "options": []}],
        "opens_at": None,
        "closes_at": None,
    }
    got = json.loads(
        core.survey_validate_definition_json(json.dumps(payload, ensure_ascii=False))
    )
    assert got["errors"] == []
    got = json.loads(core.survey_evaluate_status_json("draft", None, None, None))
    assert got == "draft"


def test_survey_effective_status_key_closed(core):
    got = json.loads(core.survey_evaluate_status_json("closed", None, None, None))
    assert got == "closed"


def test_survey_effective_status_key_scheduled(core):
    got = json.loads(
        core.survey_evaluate_status_json("published", "2026-12-25", None, "2026-12-19")
    )
    assert got == "scheduled"


def test_survey_effective_status_key_published(core):
    got = json.loads(
        core.survey_evaluate_status_json(
            "published", "2026-12-01", "2026-12-31", "2026-12-19"
        )
    )
    assert got == "published"


def test_survey_effective_status_key_expired(core):
    got = json.loads(
        core.survey_evaluate_status_json(
            "published", "2026-12-01", "2026-12-10", "2026-12-19"
        )
    )
    assert got == "closed"


# ============================================================================
# closes_soon
# ============================================================================


def test_closes_soon_within_3_days(core):
    assert json.loads(core.survey_closes_soon_json("2026-12-22", "2026-12-19")) is True
    assert json.loads(core.survey_closes_soon_json("2026-12-19", "2026-12-19")) is True


def test_closes_soon_outside_3_days(core):
    assert json.loads(core.survey_closes_soon_json("2026-12-23", "2026-12-19")) is False
    assert json.loads(core.survey_closes_soon_json(None, "2026-12-19")) is False


# ============================================================================
# survey_matches_parent_targets
# ============================================================================


def test_survey_matches_parent_targets_all(core):
    targets = '[{"target_type":"all","target_value":null}]'
    assert json.loads(core.survey_matches_parent_targets_json(targets, "", "")) is True


def test_survey_matches_parent_targets_classroom(core):
    targets = '[{"target_type":"classroom","target_value":"5"}]'
    assert json.loads(core.survey_matches_parent_targets_json(targets, "", "5")) is True
    assert (
        json.loads(core.survey_matches_parent_targets_json(targets, "", "3")) is False
    )


def test_survey_matches_parent_targets_child(core):
    targets = '[{"target_type":"child","target_value":"10"}]'
    assert (
        json.loads(core.survey_matches_parent_targets_json(targets, "10", "")) is True
    )
    assert (
        json.loads(core.survey_matches_parent_targets_json(targets, "11", "")) is False
    )


# ============================================================================
# validate_survey_definition
# ============================================================================


def test_validate_survey_definition_empty_title(core):
    payload = {
        "title": "",
        "audience_type": "parent",
        "answer_unit": "family",
        "target_type": "all",
        "target_value": None,
        "questions": [],
        "opens_at": None,
        "closes_at": None,
    }
    got = json.loads(core.survey_validate_definition_json(json.dumps(payload)))
    errors = got["errors"]
    assert len(errors) > 0
    assert any("タイトル" in e for e in errors)


def test_validate_survey_definition_no_questions(core):
    payload = {
        "title": "テスト",
        "audience_type": "parent",
        "answer_unit": "family",
        "target_type": "all",
        "target_value": None,
        "questions": [],
        "opens_at": None,
        "closes_at": None,
    }
    got = json.loads(core.survey_validate_definition_json(json.dumps(payload)))
    errors = got["errors"]
    assert any("質問" in e for e in errors)


# ============================================================================
# normalize_question_specs
# ============================================================================


def test_normalize_question_specs(core):
    specs = [
        {
            "label": "  名前  ",
            "question_type": "text_short",
            "is_required": True,
            "options": [],
        },
        {
            "label": "",
            "question_type": "text_long",
            "is_required": False,
            "options": [],
        },
    ]
    got = json.loads(core.survey_normalize_questions_json(json.dumps(specs)))
    assert len(got) == 1
    assert got[0]["label"] == "名前"
    assert got[0]["is_required"] is True


# ============================================================================
# sanitize_csv_header_label
# ============================================================================


def test_sanitize_csv_header_label(core):
    assert (
        core.survey_sanitize_csv_header("  名前（フルネーム）  ") == "名前_フルネーム"
    )
    assert core.survey_sanitize_csv_header("") == "question"
    assert core.survey_sanitize_csv_header("   ") == "question"
    long_label = "a" * 50
    result = core.survey_sanitize_csv_header(long_label)
    assert len(result) <= 40
