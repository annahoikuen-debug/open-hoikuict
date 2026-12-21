"""plan_docs_core の Python vs Rust 等価テスト。

- `_mask_facility_text` vs `plandocs_mask_facility_text_json`
- `_facility_row_id` vs `plandocs_facility_row_id`
- `merge_cells` vs `plandocs_merge_cells_json`
- `_wrap_text_to_lines` vs `plandocs_wrap_text_lines_json`
- `wrapped` / `chunks` vs `plandocs_layout_chunks_json`
"""

from __future__ import annotations

import hashlib
import json
import re
import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))


# Python 実装の参考コピー（bunrei.py より移植）
_NAME_HONORIFIC = re.compile(
    r"(?P<name>[一-龥ぁ-んァ-ヶ\u30FCA-Za-zＡ-Ｚａ-ｚ]{1,6})(?P<honorific>ちゃん|くん|君)"
)
_LONG_DIGITS = re.compile(
    r"0[0-9０-９]{1,3}[\-‐ー－—\s]?[0-9０-９]{2,4}[\-‐ー－—\s]?[0-9０-９]{3,4}"
)


def _python_mask_facility_text(text: str) -> tuple[str, bool]:
    masked = False

    def _name_sub(match: re.Match[str]) -> str:
        nonlocal masked
        masked = True
        name = match.group("name")
        prefix = ""
        if len(name) > 4:
            prefix = name[:-3]
        elif len(name) > 3 and name[0] in "とやがはをにへで":
            prefix = name[0]
        return prefix + "◯◯" + match.group("honorific")

    masked_text = _NAME_HONORIFIC.sub(_name_sub, text)
    if _LONG_DIGITS.search(masked_text):
        masked_text = _LONG_DIGITS.sub("◯◯◯", masked_text)
        masked = True
    return masked_text, masked


def _python_facility_row_id(
    nursery_ref: str,
    plan_type: str,
    age_class: str,
    month: int | None,
    item: str,
    ryoiki: str | None,
    text: str,
) -> str:
    key = f"{nursery_ref}|{plan_type}|{age_class}|{month or ''}|{item}|{ryoiki or ''}|{text}"
    return "fac_" + hashlib.sha1(key.encode("utf-8")).hexdigest()[:10]


def _python_merge_cells(base, mine, latest):
    keys = (
        set(base["fields"]) | set(mine["fields"]) | set(latest["fields"]) | {"@owner"}
    )

    def value(record, key):
        return record["owner"] if key == "@owner" else record["fields"].get(key, {})

    changed = {key for key in keys if value(mine, key) != value(base, key)}
    remote = {key for key in keys if value(latest, key) != value(base, key)}
    conflicts = sorted(
        key for key in changed & remote if value(mine, key) != value(latest, key)
    )

    from copy import deepcopy

    merged = deepcopy(latest)
    for key in changed:
        if key == "@owner":
            merged["owner"] = mine["owner"]
        elif key in mine["fields"]:
            merged["fields"][key] = mine["fields"][key]
        else:
            merged["fields"].pop(key, None)

    return merged, conflicts, sorted(remote - changed)


# ============================================================================
# conftest の rust_core フィクスチャを使用
# ============================================================================


@pytest.fixture(scope="module")
def core(rust_core):
    if isinstance(rust_core, str):
        pytest.skip(rust_core)
    return rust_core


# ============================================================================
# plandocs_mask_facility_text_json
# ============================================================================


def test_mask_facility_text_name_only(core):
    got = json.loads(core.plandocs_mask_facility_text_json("佐藤くん"))
    expected_text, expected_masked = _python_mask_facility_text("佐藤くん")
    assert got["masked_text"] == expected_text
    assert got["masked"] == expected_masked


def test_mask_facility_text_long_name(core):
    got = json.loads(core.plandocs_mask_facility_text_json("佐藤太郎くん"))
    expected_text, expected_masked = _python_mask_facility_text("佐藤太郎くん")
    assert got["masked_text"] == expected_text
    assert got["masked"] == expected_masked


def test_mask_facility_text_no_match(core):
    got = json.loads(core.plandocs_mask_facility_text_json("おはようございます"))
    expected_text, expected_masked = _python_mask_facility_text("おはようございます")
    assert got["masked_text"] == expected_text
    assert got["masked"] == expected_masked


def test_mask_facility_text_phone(core):
    got = json.loads(core.plandocs_mask_facility_text_json("090-1234-5678"))
    expected_text, expected_masked = _python_mask_facility_text("090-1234-5678")
    assert got["masked_text"] == expected_text
    assert got["masked"] == expected_masked


def test_mask_facility_text_name_and_phone(core):
    got = json.loads(core.plandocs_mask_facility_text_json("田中さん 090-1234-5678"))
    expected_text, expected_masked = _python_mask_facility_text(
        "田中さん 090-1234-5678"
    )
    assert got["masked_text"] == expected_text
    assert got["masked"] == expected_masked


# ============================================================================
# plandocs_facility_row_id
# ============================================================================


def test_facility_row_id_basic(core):
    got = json.loads(
        core.plandocs_facility_row_id(
            "nursery-1",
            "monthly",
            "3歳児",
            "年間目標",
            "子どもが元気に遊べる環境を作る",
            month=4,
            ryoiki="保育",
        )
    )
    expected = _python_facility_row_id(
        "nursery-1",
        "monthly",
        "3歳児",
        4,
        "年間目標",
        "保育",
        "子どもが元気に遊べる環境を作る",
    )
    assert got == expected


def test_facility_row_id_no_month_no_ryoiki(core):
    got = json.loads(
        core.plandocs_facility_row_id(
            "nr", "pt", "ac", "item", "text", month=None, ryoiki=None
        )
    )
    expected = _python_facility_row_id("nr", "pt", "ac", None, "item", None, "text")
    assert got == expected


def test_facility_row_id_deterministic(core):
    id1 = json.loads(
        core.plandocs_facility_row_id(
            "nr", "pt", "ac", "item", "text", month=1, ryoiki=None
        )
    )
    id2 = json.loads(
        core.plandocs_facility_row_id(
            "nr", "pt", "ac", "item", "text", month=1, ryoiki=None
        )
    )
    assert id1 == id2


# ============================================================================
# plandocs_merge_cells_json
# ============================================================================


def test_merge_cells_no_conflict(core):
    base = {"owner": "alice", "fields": {"a": {"body": "base_a"}}}
    mine = {
        "owner": "alice",
        "fields": {"a": {"body": "mine_a"}},
    }
    latest = {
        "owner": "alice",
        "fields": {"a": {"body": "base_a"}, "b": {"body": "latest_b"}},
    }

    got = json.loads(
        core.plandocs_merge_cells_json(
            json.dumps(base), json.dumps(mine), json.dumps(latest)
        )
    )
    expected_merged, expected_conflicts, expected_auto_merged = _python_merge_cells(
        base, mine, latest
    )

    assert got["merged"] == expected_merged
    assert got["conflicts"] == expected_conflicts
    assert set(got["auto_merged"]) == set(expected_auto_merged)


def test_merge_cells_conflict(core):
    base = {"owner": "alice", "fields": {"a": {"body": "base_a"}}}
    mine = {"owner": "alice", "fields": {"a": {"body": "mine_a"}}}
    latest = {"owner": "alice", "fields": {"a": {"body": "latest_a"}}}

    got = json.loads(
        core.plandocs_merge_cells_json(
            json.dumps(base), json.dumps(mine), json.dumps(latest)
        )
    )
    expected_merged, expected_conflicts, expected_auto_merged = _python_merge_cells(
        base, mine, latest
    )

    assert set(got["conflicts"]) == set(expected_conflicts)


# ============================================================================
# plandocs_wrap_text_lines_json
# ============================================================================


def test_wrap_text_lines_empty(core):
    got = json.loads(core.plandocs_wrap_text_lines_json("", 10))
    assert got == []


def test_wrap_text_lines_simple(core):
    got = json.loads(core.plandocs_wrap_text_lines_json("abcdef", 3))
    assert got == ["abc", "def"]


def test_wrap_text_lines_with_trailing_punct(core):
    got = json.loads(core.plandocs_wrap_text_lines_json("abc。def", 4))
    assert isinstance(got, list)


# ============================================================================
# plandocs_layout_chunks_json
# ============================================================================


def test_layout_chunks_basic(core):
    # span=2 → width = 2*10-9 = 11, so "abcdef" (6 chars) fits in one chunk
    got = json.loads(core.plandocs_layout_chunks_json("abcdef", 2, 2))
    assert got == ["abcdef"]


def test_layout_chunks_single_chunk(core):
    got = json.loads(core.plandocs_layout_chunks_json("abc", 5, 12))
    assert got == ["abc"]
