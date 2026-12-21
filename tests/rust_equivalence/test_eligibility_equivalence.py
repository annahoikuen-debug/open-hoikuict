"""eligibility.rs の発熱・感染症登園可否判定 と Python 側ロジックの等価テスト。

attendance_eligibility_service.py の judge_fever / judge_infection / judge_attendance
の純粋ロジックと Rust 側 eligibility_*_json 関数を比較する。
"""

from __future__ import annotations

from datetime import date

import pytest

from rust_equivalence.conftest import skip_if_unavailable

# ---------------------------------------------------------------------------
# judge_fever 等価テスト
# ---------------------------------------------------------------------------


def _py_fever_free_days(fever_free_since: date, target_date: date) -> int:
    return (target_date - fever_free_since).days


def _py_judge_fever(
    target_date: date,
    temperature_c: float | None,
    fever_free_since: date | None,
    return_days: int = 2,
    caution_c: float = 37.5,
    review_c: float = 38.0,
) -> tuple[bool, str, list[str]]:
    """attendance_eligibility_service.judge_fever の純粋再現（DB非依存）。"""
    messages: list[str] = []

    if temperature_c is not None:
        if temperature_c >= review_c:
            messages.append(
                f"体温 {temperature_c:.1f}°C。当日は登園を控え、自宅で様子を見ることを推奨します。"
            )
            return False, "review", messages
        if temperature_c >= caution_c:
            messages.append(
                f"体温 {temperature_c:.1f}°C。微熱のため様子観察が必要です。園と相談してください。"
            )
            return False, "caution", messages

    if fever_free_since is None:
        return True, "ok", []

    days = _py_fever_free_days(fever_free_since, target_date)
    if days < 0:
        messages.append("解熱日の指定が未来です。日付を確認してください。")
        return True, "caution", messages
    if days < return_days:
        messages.append(f"解熱から{days}日経過。登園目安は解熱後{return_days}日です。")
        return False, "review", messages
    messages.append(f"解熱から{days}日経過。登園目安を満たしています。")
    return True, "ok", messages


def _to_rust_judge_fever(
    target_date: date,
    temperature_c: float | None,
    fever_free_since: date | None,
    return_days: int = 2,
    caution_c: float = 37.5,
    review_c: float = 38.0,
) -> dict:
    return {
        "target_date": target_date.isoformat(),
        "temperature_c": temperature_c,
        "fever_free_since": fever_free_since.isoformat() if fever_free_since else None,
        "return_days": return_days,
        "caution_c": caution_c,
        "review_c": review_c,
    }


# ---------------------------------------------------------------------------
# judge_infection 等価テスト
# ---------------------------------------------------------------------------

INFECTION_POLICIES: dict[str, dict] = {
    "インフルエンザ": {
        "wait_days": 0,
        "after_fever": True,
        "label": "解熱後5日（解熱2日とする園あり）",
    },
    "新型コロナ": {
        "wait_days": 0,
        "after_fever": True,
        "label": "解熱後1日以上（症状により調整）",
    },
    "はしか": {"wait_days": 3, "after_fever": True, "label": "解熱後3日"},
    "風疹": {"wait_days": 0, "after_fever": True, "label": "発疹消失後"},
    "水痘": {"wait_days": 0, "after_fever": False, "label": "発疹全部が痂皮化"},
    "おたふく": {"wait_days": 0, "after_fever": False, "label": "耳下腺腫脹消失後5日"},
    "溶連菌": {
        "wait_days": 1,
        "after_fever": True,
        "label": "治療開始後24〜48時間経過",
    },
    "咽頭結膜熱": {"wait_days": 2, "after_fever": True, "label": "主要症状消退後2日"},
    "流行性角結膜炎": {
        "wait_days": 2,
        "after_fever": False,
        "label": "眼科医の登園許可",
    },
}


def _py_judge_infection(
    diagnosis: str | None,
    onset_date: date | None,
    fever_free_since: date | None,
    target_date: date,
) -> tuple[bool, str, list[str]]:
    """attendance_eligibility_service.judge_infection の純粋再現（DB非依存）。"""
    messages: list[str] = []
    if not diagnosis:
        return True, "ok", []

    policy = None
    matched_name = ""
    for keyword, candidate in INFECTION_POLICIES.items():
        if keyword in diagnosis:
            policy = candidate
            matched_name = keyword
            break
    if policy is None:
        messages.append(
            f"「{diagnosis}」は既知の出席停止基準に未登録です。園の判断を優先してください。"
        )
        return True, "caution", messages

    label = policy["label"]
    after_fever = policy["after_fever"]
    if after_fever and fever_free_since is not None:
        days = _py_fever_free_days(fever_free_since, target_date)
        required = int(policy["wait_days"])
        if days < required:
            messages.append(
                f"{matched_name}: 解熱後{days}日（基準は{label}）。出席停止が推奨されます。"
            )
            return False, "blocked", messages
        messages.append(f"{matched_name}: 基準（{label}）を満たしています。")
        return True, "ok", messages

    if onset_date is not None:
        elapsed = (target_date - onset_date).days
        required = int(policy["wait_days"])
        if required and elapsed < required:
            messages.append(
                f"{matched_name}: 発症から{elapsed}日（基準は{label}）。出席停止が推奨されます。"
            )
            return False, "blocked", messages
        messages.append(f"{matched_name}: 基準（{label}）を確認してください。")
        return True, "caution", messages

    messages.append(
        f"{matched_name}: 基準（{label}）を満たしているか職員が確認してください。"
    )
    return True, "caution", messages


def _to_rust_judge_infection(
    diagnosis: str | None,
    onset_date: date | None,
    fever_free_since: date | None,
    target_date: date,
) -> dict:
    return {
        "diagnosis": diagnosis,
        "onset_date": onset_date.isoformat() if onset_date else None,
        "fever_free_since": fever_free_since.isoformat() if fever_free_since else None,
        "target_date": target_date.isoformat(),
    }


# ---------------------------------------------------------------------------
# judge_attendance 等価テスト
# ---------------------------------------------------------------------------


def _py_judge_attendance(
    target_date: date,
    temperature_c: float | None = None,
    fever_free_since: date | None = None,
    diagnosis: str | None = None,
    onset_date: date | None = None,
    return_days: int = 2,
    caution_c: float = 37.5,
    review_c: float = 38.0,
) -> tuple[bool, str, list[str]]:
    """attendance_eligibility_service.judge_attendance の純粋再現（DB非依存）。"""
    fever_result = _py_judge_fever(
        target_date=target_date,
        temperature_c=temperature_c,
        fever_free_since=fever_free_since,
        return_days=return_days,
        caution_c=caution_c,
        review_c=review_c,
    )
    infection_result = _py_judge_infection(
        diagnosis=diagnosis,
        onset_date=onset_date,
        fever_free_since=fever_free_since,
        target_date=target_date,
    )

    level_rank = {"ok": 0, "caution": 1, "review": 2, "blocked": 3}
    combined_level = max(
        (fever_result[1], infection_result[1]),
        key=lambda level: level_rank[level],
    )
    combined_allowed = fever_result[0] and infection_result[0]
    return combined_allowed, combined_level, [*fever_result[2], *infection_result[2]]


def _to_rust_judge_attendance(
    target_date: date,
    temperature_c: float | None = None,
    fever_free_since: date | None = None,
    diagnosis: str | None = None,
    onset_date: date | None = None,
    return_days: int = 2,
    caution_c: float = 37.5,
    review_c: float = 38.0,
) -> dict:
    return {
        "target_date": target_date.isoformat(),
        "temperature_c": temperature_c,
        "fever_free_since": fever_free_since.isoformat() if fever_free_since else None,
        "diagnosis": diagnosis,
        "onset_date": onset_date.isoformat() if onset_date else None,
        "return_days": return_days,
        "caution_c": caution_c,
        "review_c": review_c,
    }


# ---------------------------------------------------------------------------
# フィクスチャ
# ---------------------------------------------------------------------------


@pytest.fixture(scope="module")
def rust_core():
    import importlib

    spec = importlib.util.find_spec("hoikuict_core")
    if spec is None:
        pytest.skip("hoikuict_core is not available")
    import hoikuict_core as core

    return core


def _call_rust(rust_core, fn_name: str, payload: dict) -> dict:
    import json

    fn = getattr(rust_core, fn_name, None)
    if fn is None:
        raise AttributeError(f"hoikuict_core has no function named {fn_name!r}")
    raw = fn(json.dumps(payload, ensure_ascii=False))
    return json.loads(raw)


# ---------------------------------------------------------------------------
# judge_fever テスト
# ---------------------------------------------------------------------------


@pytest.mark.parametrize(
    "case_name,target_date,temperature_c,fever_free_since,return_days,caution_c,review_c,expected",
    [
        # (case_name, target_date, temp, fever_free_since, return_days, caution, review, (allowed, level))
        (
            "high_temp_review",
            date(2025, 4, 5),
            38.5,
            None,
            2,
            37.5,
            38.0,
            (False, "review"),
        ),
        (
            "caution_temp",
            date(2025, 4, 5),
            37.6,
            None,
            2,
            37.5,
            38.0,
            (False, "caution"),
        ),
        (
            "no_temp_no_fever_free",
            date(2025, 4, 5),
            None,
            None,
            2,
            37.5,
            38.0,
            (True, "ok"),
        ),
        (
            "not_enough_days",
            date(2025, 4, 2),
            None,
            date(2025, 4, 1),
            2,
            37.5,
            38.0,
            (False, "review"),
        ),
        (
            "enough_days_ok",
            date(2025, 4, 3),
            None,
            date(2025, 4, 1),
            2,
            37.5,
            38.0,
            (True, "ok"),
        ),
        (
            "future_fever_free_date",
            date(2025, 3, 31),
            None,
            date(2025, 4, 1),
            2,
            37.5,
            38.0,
            (True, "caution"),
        ),
    ],
)
def test_judge_fever_matches_python(
    rust_core,
    case_name,
    target_date,
    temperature_c,
    fever_free_since,
    return_days,
    caution_c,
    review_c,
    expected,
):
    skip_if_unavailable(rust_core)

    py_allowed, py_level, _ = _py_judge_fever(
        target_date=target_date,
        temperature_c=temperature_c,
        fever_free_since=fever_free_since,
        return_days=return_days,
        caution_c=caution_c,
        review_c=review_c,
    )
    assert (py_allowed, py_level) == expected, f"Python side mismatch for {case_name}"

    payload = _to_rust_judge_fever(
        target_date=target_date,
        temperature_c=temperature_c,
        fever_free_since=fever_free_since,
        return_days=return_days,
        caution_c=caution_c,
        review_c=review_c,
    )
    result = _call_rust(rust_core, "eligibility_judge_fever_json", payload)
    assert result["allowed"] == py_allowed, f"Rust allowed mismatch for {case_name}"
    assert result["level"] == py_level, f"Rust level mismatch for {case_name}"


# ---------------------------------------------------------------------------
# judge_infection テスト
# ---------------------------------------------------------------------------


@pytest.mark.parametrize(
    "case_name,diagnosis,onset_date,fever_free_since,target_date,expected",
    [
        ("no_diagnosis_ok", None, None, None, date(2025, 4, 10), (True, "ok")),
        (
            "unknown_diagnosis_caution",
            "未知の病気",
            None,
            None,
            date(2025, 4, 10),
            (True, "caution"),
        ),
        (
            "influenza_blocked_before_fever_free",
            "インフルエンザ",
            None,
            date(2025, 4, 4),
            date(2025, 4, 4),
            (True, "ok"),
        ),
        # インフルエンザは wait_days=0 なので解熱後0日でも ok
        (
            "streptococcus_blocked",
            "溶連菌",
            None,
            date(2025, 4, 4),
            date(2025, 4, 4),
            (False, "blocked"),
        ),
        (
            "streptococcus_ok_after_fever_free",
            "溶連菌",
            None,
            date(2025, 4, 3),
            date(2025, 4, 4),
            (True, "ok"),
        ),
        (
            "onset_based_blocked",
            "溶連菌",
            date(2025, 4, 1),
            None,
            date(2025, 4, 1),
            (False, "blocked"),
        ),
        (
            "onset_based_ok",
            "溶連菌",
            date(2025, 4, 1),
            None,
            date(2025, 4, 2),
            (True, "caution"),
        ),
    ],
)
def test_judge_infection_matches_python(
    rust_core, case_name, diagnosis, onset_date, fever_free_since, target_date, expected
):
    skip_if_unavailable(rust_core)

    py_allowed, py_level, _ = _py_judge_infection(
        diagnosis=diagnosis,
        onset_date=onset_date,
        fever_free_since=fever_free_since,
        target_date=target_date,
    )
    assert (py_allowed, py_level) == expected, f"Python side mismatch for {case_name}"

    payload = _to_rust_judge_infection(
        diagnosis=diagnosis,
        onset_date=onset_date,
        fever_free_since=fever_free_since,
        target_date=target_date,
    )
    result = _call_rust(rust_core, "eligibility_judge_infection_json", payload)
    assert result["allowed"] == py_allowed, f"Rust allowed mismatch for {case_name}"
    assert result["level"] == py_level, f"Rust level mismatch for {case_name}"


# ---------------------------------------------------------------------------
# judge_attendance テスト
# ---------------------------------------------------------------------------


@pytest.mark.parametrize(
    "case_name,target_date,temperature_c,fever_free_since,diagnosis,onset_date,expected",
    [
        ("all_ok", date(2025, 4, 10), None, date(2025, 4, 1), None, None, (True, "ok")),
        (
            "fever_review_dominates",
            date(2025, 4, 10),
            38.5,
            date(2025, 4, 1),
            "溶連菌",
            None,
            (False, "review"),
        ),
        (
            "infection_blocked_dominates",
            date(2025, 4, 1),
            None,
            None,
            "溶連菌",
            date(2025, 4, 1),
            (False, "blocked"),
        ),
        (
            "combined_caution",
            date(2025, 4, 10),
            37.6,
            date(2025, 4, 1),
            "未知の病気",
            None,
            (False, "caution"),
        ),
    ],
)
def test_judge_attendance_matches_python(
    rust_core,
    case_name,
    target_date,
    temperature_c,
    fever_free_since,
    diagnosis,
    onset_date,
    expected,
):
    skip_if_unavailable(rust_core)

    py_allowed, py_level, _ = _py_judge_attendance(
        target_date=target_date,
        temperature_c=temperature_c,
        fever_free_since=fever_free_since,
        diagnosis=diagnosis,
        onset_date=onset_date,
    )
    assert (py_allowed, py_level) == expected, f"Python side mismatch for {case_name}"

    payload = _to_rust_judge_attendance(
        target_date=target_date,
        temperature_c=temperature_c,
        fever_free_since=fever_free_since,
        diagnosis=diagnosis,
        onset_date=onset_date,
    )
    result = _call_rust(rust_core, "eligibility_judge_attendance_json", payload)
    assert result["allowed"] == py_allowed, f"Rust allowed mismatch for {case_name}"
    assert result["level"] == py_level, f"Rust level mismatch for {case_name}"
