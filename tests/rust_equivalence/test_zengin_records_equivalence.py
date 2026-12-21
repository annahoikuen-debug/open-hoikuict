"""zengin.rs のレコード構築・検証関数 と Python 側ロジックの等価テスト。

zengin_service.py の build_header_record / build_data_record /
build_trailer_record / build_end_record / validate_profile_for_zengin /
estimate_reopen_delta / validate_result_trailer の純粋ロジックと
Rust 側 zengin_*_json 関数を比較する。
"""

from __future__ import annotations

import json
from datetime import date

import pytest

from rust_equivalence.conftest import skip_if_unavailable


def _to_rust_header(settings: dict, withdrawal_date: date) -> dict:
    return {
        "file_encoding": settings.get("file_encoding", "cp932"),
        "code_type": settings.get("code_type", "0"),
        "collector_code": settings.get("collector_code", ""),
        "collector_name_kana": settings.get("collector_name_kana", ""),
        "withdrawal_date": withdrawal_date.strftime("%m%d"),
        "withdrawal_bank_code": settings.get("withdrawal_bank_code", ""),
        "withdrawal_bank_name_kana": settings.get("withdrawal_bank_name_kana", ""),
        "withdrawal_branch_code": settings.get("withdrawal_branch_code", ""),
        "withdrawal_branch_name_kana": settings.get("withdrawal_branch_name_kana", ""),
        "collector_account_type": settings.get("collector_account_type", ""),
        "collector_account_number": settings.get("collector_account_number", ""),
    }


def _py_build_header_record(settings: dict, withdrawal_date: date) -> str:
    """zengin_service.build_header_record の純粋再現（DB非依存）。"""
    encoding = settings.get("file_encoding", "cp932") or "cp932"
    code_type = settings.get("code_type") or "0"
    collector_code = settings.get("collector_code", "")
    collector_name_kana = settings.get("collector_name_kana", "")
    withdrawal_bank_code = settings.get("withdrawal_bank_code", "")
    withdrawal_bank_name_kana = settings.get("withdrawal_bank_name_kana", "") or ""
    withdrawal_branch_code = settings.get("withdrawal_branch_code", "")
    withdrawal_branch_name_kana = settings.get("withdrawal_branch_name_kana", "") or ""
    collector_account_type = settings.get("collector_account_type", "")
    collector_account_number = settings.get("collector_account_number", "")

    def format_n(raw: str, length: int) -> str:
        raw = "" if raw is None else str(raw)
        if not raw.isdigit():
            raise ValueError("N項目には数字のみ指定できます")
        if len(raw) > length:
            raise ValueError("N項目の桁数を超過しています")
        return raw.zfill(length)

    def format_c(value: str, length: int) -> str:
        raw = "" if value is None else value
        encoded = raw.encode(encoding, errors="strict")
        if len(encoded) > length:
            raise ValueError("C項目のバイト数を超過しています")
        formatted = raw + " " * (length - len(encoded))
        if len(formatted.encode(encoding, errors="strict")) != length:
            raise ValueError("C項目の整形後バイト数が不正です")
        return formatted

    record = (
        "1"
        + format_n("91", 2)
        + format_n(code_type, 1)
        + format_n(collector_code, 10)
        + format_c(collector_name_kana, 40)
        + withdrawal_date.strftime("%m%d")
        + format_n(withdrawal_bank_code, 4)
        + format_c(withdrawal_bank_name_kana, 15)
        + format_n(withdrawal_branch_code, 3)
        + format_c(withdrawal_branch_name_kana, 15)
        + format_n(collector_account_type, 1)
        + format_n(collector_account_number, 7)
        + format_c("", 17)
    )
    if len(record.encode(encoding, errors="strict")) != 120:
        raise ValueError("レコード長が120バイトではありません")
    return record


def _to_rust_data(snapshot: dict, amount: int) -> dict:
    return {
        "bank_code": snapshot.get("bank_code", ""),
        "bank_name_kana": snapshot.get("bank_name_kana", ""),
        "branch_code": snapshot.get("branch_code", ""),
        "branch_name_kana": snapshot.get("branch_name_kana", ""),
        "account_type": snapshot.get("account_type", ""),
        "account_number": snapshot.get("account_number", ""),
        "account_holder_kana": snapshot.get("account_holder_kana", ""),
        "amount": amount,
        "new_code": snapshot.get("new_code", ""),
        "customer_number": snapshot.get("customer_number", ""),
    }


def _py_build_data_record(snapshot: dict, amount: int, encoding: str = "cp932") -> str:
    """zengin_service.build_data_record の純粋再現（DB非依存）。"""

    def format_n(raw: str | int, length: int) -> str:
        raw = "" if raw is None else str(raw)
        if not raw.isdigit():
            raise ValueError("N項目には数字のみ指定できます")
        if len(raw) > length:
            raise ValueError("N項目の桁数を超過しています")
        return raw.zfill(length)

    def format_c(value: str | None, length: int) -> str:
        raw = "" if value is None else value
        encoded = raw.encode(encoding, errors="strict")
        if len(encoded) > length:
            raise ValueError("C項目のバイト数を超過しています")
        formatted = raw + " " * (length - len(encoded))
        if len(formatted.encode(encoding, errors="strict")) != length:
            raise ValueError("C項目の整形後バイト数が不正です")
        return formatted

    record = (
        "2"
        + format_n(snapshot.get("bank_code"), 4)
        + format_c(snapshot.get("bank_name_kana"), 15)
        + format_n(snapshot.get("branch_code"), 3)
        + format_c(snapshot.get("branch_name_kana"), 15)
        + format_c("", 4)
        + format_n(snapshot.get("account_type"), 1)
        + format_n(snapshot.get("account_number"), 7)
        + format_c(snapshot.get("account_holder_kana"), 30)
        + format_n(amount, 10)
        + format_n(snapshot.get("new_code"), 1)
        + format_n(snapshot.get("customer_number"), 20)
        + format_n("0", 1)
        + format_c("", 8)
    )
    if len(record.encode(encoding, errors="strict")) != 120:
        raise ValueError("レコード長が120バイトではありません")
    return record


def _to_rust_trailer(
    total_count: int,
    total_amount: int,
    paid_count: int,
    paid_amount: int,
    failed_count: int,
    failed_amount: int,
) -> dict:
    return {
        "total_count": total_count,
        "total_amount": total_amount,
        "paid_count": paid_count,
        "paid_amount": paid_amount,
        "failed_count": failed_count,
        "failed_amount": failed_amount,
    }


def _py_build_trailer(
    total_count: int,
    total_amount: int,
    paid_count: int,
    paid_amount: int,
    failed_count: int,
    failed_amount: int,
    encoding: str = "cp932",
) -> str:
    """zengin_service.build_trailer_record の純粋再現（result_recordsなし版）。"""

    def format_n(value: int, length: int) -> str:
        raw = str(value)
        if not raw.isdigit():
            raise ValueError("N項目には数字のみ指定できます")
        if len(raw) > length:
            raise ValueError("N項目の桁数を超過しています")
        return raw.zfill(length)

    def format_c(value: str, length: int) -> str:
        raw = value
        encoded = raw.encode(encoding, errors="strict")
        if len(encoded) > length:
            raise ValueError("C項目のバイト数を超過しています")
        formatted = raw + " " * (length - len(encoded))
        if len(formatted.encode(encoding, errors="strict")) != length:
            raise ValueError("C項目の整形後バイト数が不正です")
        return formatted

    record = (
        "8"
        + format_n(total_count, 6)
        + format_n(total_amount, 12)
        + format_n(paid_count, 6)
        + format_n(paid_amount, 12)
        + format_n(failed_count, 6)
        + format_n(failed_amount, 12)
        + format_c("", 65)
    )
    if len(record.encode(encoding, errors="strict")) != 120:
        raise ValueError("レコード長が120バイトではありません")
    return record


def _py_build_end_record(encoding: str = "cp932") -> str:
    """zengin_service.build_end_record の純粋再現。"""
    raw = ""
    encoded = raw.encode(encoding, errors="strict")
    formatted = raw + " " * (119 - len(encoded))
    record = "9" + formatted
    if len(record.encode(encoding, errors="strict")) != 120:
        raise ValueError("レコード長が120バイトではありません")
    return record


def _to_rust_profile() -> dict:
    return {
        "payment_method": "direct_debit",
        "direct_debit_status": "active",
        "bank_code": "0001",
        "branch_code": "001",
        "account_type": "1",
        "account_number": "0012345",
        "account_holder_kana": "TANAKA TARO",
        "customer_number": "00010000000000000010",
        "new_code": "0",
    }


def _py_validate_profile_for_zengin(profile: dict) -> list[str]:
    """zengin_service.validate_profile_for_zengin の純粋再現（DB非依存・例外をリスト化）。"""
    errors: list[str] = []
    if profile.get("payment_method") != "direct_debit":
        errors.append("支払方法が口座振替ではありません")
    if profile.get("direct_debit_status") != "active":
        errors.append("口座振替状態がactiveではありません")
    bank_code = profile.get("bank_code", "")
    if not bank_code.isdigit() or len(bank_code) != 4:
        errors.append("銀行コード: N項目には数字のみ指定できます")
    branch_code = profile.get("branch_code", "")
    if not branch_code.isdigit() or len(branch_code) != 3:
        errors.append("支店コード: N項目には数字のみ指定できます")
    account_type = profile.get("account_type", "")
    if account_type not in {"1", "2", "3", "9"}:
        errors.append("保護者側の預金種目が不正です")
    account_number = profile.get("account_number", "")
    if not account_number.isdigit() or len(account_number) != 7:
        errors.append("口座番号: N項目には数字のみ指定できます")
    account_holder_kana = profile.get("account_holder_kana", "")
    try:
        encoded = account_holder_kana.encode("cp932", errors="strict")
        if len(encoded) > 30:
            errors.append("口座名義カナ: C項目のバイト数を超過しています")
    except UnicodeEncodeError:
        errors.append("口座名義カナ: CP932エンコードできない文字が含まれています")
    customer_number = profile.get("customer_number", "")
    if not customer_number.isdigit() or len(customer_number) != 20:
        errors.append("顧客番号: N項目には数字のみ指定できます")
    new_code = profile.get("new_code", "")
    if new_code not in {"0", "1", "2"}:
        errors.append("新規コードが不正です")
    return errors


def _to_rust_reopen_delta() -> dict:
    return {
        "current_count": 3,
        "current_amount": 123450,
        "estimated_count": 3,
        "estimated_amount": 123450,
        "changed_claims": 0,
    }


def _py_compute_reopen_delta(
    current_count: int,
    current_amount: int,
    estimated_count: int,
    estimated_amount: int,
    changed_claims: int,
) -> dict:
    """zengin_service.estimate_reopen_delta の level 判定部分を再現。"""
    delta_amount = estimated_amount - current_amount
    delta_count = estimated_count - current_count
    level = (
        "L0"
        if (delta_amount == 0 and delta_count == 0 and changed_claims == 0)
        else "L1"
    )
    return {
        "level": level,
        "current_amount": current_amount,
        "current_count": current_count,
        "estimated_amount": estimated_amount,
        "estimated_count": estimated_count,
        "delta_amount": delta_amount,
        "delta_count": delta_count,
        "changed_claims": changed_claims,
    }


def _to_rust_result_trailer() -> dict:
    return {
        "trailer_total_count": 3,
        "trailer_total_amount": 123450,
        "trailer_paid_count": 2,
        "trailer_paid_amount": 82300,
        "trailer_failed_count": 1,
        "trailer_failed_amount": 41150,
        "export_total_count": 3,
        "export_total_amount": 123450,
        "records": [
            {
                "customer_number": "00010000000000000010",
                "amount": 50000,
                "result_code": "0",
            },
            {
                "customer_number": "00010000000000000020",
                "amount": 32300,
                "result_code": "0",
            },
            {
                "customer_number": "00010000000000000030",
                "amount": 41150,
                "result_code": "1",
            },
        ],
    }


def _py_validate_result_trailer(
    records: list[dict],
    trailer: dict,
    export_total_count: int,
    export_total_amount: int,
) -> list[str]:
    """zengin_service.validate_result_trailer の純粋再現。"""
    errors: list[str] = []
    paid = [r for r in records if r["result_code"] == "0"]
    failed = [r for r in records if r["result_code"] != "0"]

    checks = {
        "total_count": len(records),
        "total_amount": sum(r["amount"] for r in records),
        "paid_count": len(paid),
        "paid_amount": sum(r["amount"] for r in paid),
        "failed_count": len(failed),
        "failed_amount": sum(r["amount"] for r in failed),
    }
    for key, expected in checks.items():
        if trailer[key] != expected:
            errors.append(f"トレーラー{key}がデータレコード集計と一致しません")
    if export_total_count != checks["total_count"]:
        errors.append("結果ファイルのデータ件数が出力明細件数と一致しません")
    if export_total_amount != checks["total_amount"]:
        errors.append("結果ファイルの合計金額が出力合計金額と一致しません")
    return errors


@pytest.fixture(scope="module")
def core(rust_core):
    skip_if_unavailable(rust_core)
    return rust_core


# ============================================================================
# build_header_record
# ============================================================================


def test_build_header_record_matches_python(core):
    settings = {
        "file_encoding": "cp932",
        "code_type": "0",
        "collector_code": "0001234567",
        "collector_name_kana": "HOIKUEN",
        "withdrawal_bank_code": "0001",
        "withdrawal_bank_name_kana": "GINKO",
        "withdrawal_branch_code": "001",
        "withdrawal_branch_name_kana": "SHITEITEN",
        "collector_account_type": "1",
        "collector_account_number": "0012345",
    }
    withdrawal_date = date(2026, 3, 15)

    rust_payload = json.dumps(
        _to_rust_header(settings, withdrawal_date), ensure_ascii=False
    )
    rust_result = core.zengin_build_header_record_json(rust_payload)
    py_result = _py_build_header_record(settings, withdrawal_date)

    assert rust_result == py_result
    assert len(rust_result) == 120
    assert rust_result[0] == "1"


# ============================================================================
# build_data_record
# ============================================================================


def test_build_data_record_matches_python(core):
    snapshot = {
        "bank_code": "0001",
        "bank_name_kana": "GINKO",
        "branch_code": "001",
        "branch_name_kana": "SHITEITEN",
        "account_type": "1",
        "account_number": "0012345",
        "account_holder_kana": "TANAKA TARO",
        "new_code": "0",
        "customer_number": "0001000000000000001",
    }
    amount = 12345

    rust_payload = json.dumps(_to_rust_data(snapshot, amount), ensure_ascii=False)
    rust_result = core.zengin_build_data_record_json(rust_payload)
    py_result = _py_build_data_record(snapshot, amount)

    assert rust_result == py_result
    assert len(rust_result) == 120
    assert rust_result[0] == "2"


# ============================================================================
# build_trailer
# ============================================================================


def test_build_trailer_matches_python(core):
    total_count = 3
    total_amount = 123450
    paid_count = 2
    paid_amount = 82300
    failed_count = 1
    failed_amount = 41150

    rust_payload = json.dumps(
        _to_rust_trailer(
            total_count,
            total_amount,
            paid_count,
            paid_amount,
            failed_count,
            failed_amount,
        ),
        ensure_ascii=False,
    )
    rust_result = core.zengin_build_trailer_json(rust_payload)
    py_result = _py_build_trailer(
        total_count, total_amount, paid_count, paid_amount, failed_count, failed_amount
    )

    assert rust_result == py_result
    assert len(rust_result) == 120
    assert rust_result[0] == "8"


# ============================================================================
# build_end
# ============================================================================


def test_build_end_matches_python(core):
    rust_result = core.zengin_build_end_json(json.dumps({}, ensure_ascii=False))
    py_result = _py_build_end_record()

    assert rust_result == py_result
    assert len(rust_result) == 120
    assert rust_result[0] == "9"


# ============================================================================
# validate_profile_for_zengin
# ============================================================================


def test_validate_profile_for_zengin_valid_matches_python(core):
    rust_payload = json.dumps(_to_rust_profile(), ensure_ascii=False)
    rust_errors = json.loads(core.zengin_validate_profile_for_zengin_json(rust_payload))
    py_profile = {
        "payment_method": "direct_debit",
        "direct_debit_status": "active",
        "bank_code": "0001",
        "branch_code": "001",
        "account_type": "1",
        "account_number": "0012345",
        "account_holder_kana": "TANAKA TARO",
        "customer_number": "00010000000000000010",
        "new_code": "0",
    }
    py_errors = _py_validate_profile_for_zengin(py_profile)

    assert rust_errors == py_errors
    assert rust_errors == []


def test_validate_profile_for_zengin_invalid_matches_python(core):
    rust_payload = _to_rust_profile()
    rust_payload["payment_method"] = "cash"
    rust_payload["account_type"] = "5"
    rust_payload["new_code"] = "9"
    rust_payload = json.dumps(rust_payload, ensure_ascii=False)

    rust_errors = json.loads(core.zengin_validate_profile_for_zengin_json(rust_payload))
    py_profile = {
        "payment_method": "cash",
        "direct_debit_status": "active",
        "bank_code": "0001",
        "branch_code": "001",
        "account_type": "5",
        "account_number": "0012345",
        "account_holder_kana": "TANAKA TARO",
        "customer_number": "00010000000000000010",
        "new_code": "9",
    }
    py_errors = _py_validate_profile_for_zengin(py_profile)

    assert rust_errors == py_errors
    assert len(rust_errors) > 0


# ============================================================================
# compute_reopen_delta
# ============================================================================


def test_compute_reopen_delta_l0_matches_python(core):
    rust_payload = json.dumps(_to_rust_reopen_delta(), ensure_ascii=False)
    rust_result = json.loads(core.zengin_compute_reopen_delta_json(rust_payload))
    py_result = _py_compute_reopen_delta(3, 123450, 3, 123450, 0)

    assert rust_result == py_result
    assert rust_result["level"] == "L0"


def test_compute_reopen_delta_l1_matches_python(core):
    rust_payload = {
        "current_count": 3,
        "current_amount": 100000,
        "estimated_count": 3,
        "estimated_amount": 150000,
        "changed_claims": 0,
    }
    rust_result = json.loads(
        core.zengin_compute_reopen_delta_json(
            json.dumps(rust_payload, ensure_ascii=False)
        )
    )
    py_result = _py_compute_reopen_delta(3, 100000, 3, 150000, 0)

    assert rust_result == py_result
    assert rust_result["level"] == "L1"
    assert rust_result["delta_amount"] == 50000


# ============================================================================
# validate_result_trailer
# ============================================================================


def test_validate_result_trailer_match_matches_python(core):
    rust_payload = json.dumps(_to_rust_result_trailer(), ensure_ascii=False)
    rust_errors = json.loads(core.zengin_validate_result_trailer_json(rust_payload))

    rust_obj = _to_rust_result_trailer()
    records = rust_obj["records"]
    trailer = {
        "total_count": rust_obj["trailer_total_count"],
        "total_amount": rust_obj["trailer_total_amount"],
        "paid_count": rust_obj["trailer_paid_count"],
        "paid_amount": rust_obj["trailer_paid_amount"],
        "failed_count": rust_obj["trailer_failed_count"],
        "failed_amount": rust_obj["trailer_failed_amount"],
    }
    py_errors = _py_validate_result_trailer(
        records,
        trailer,
        rust_obj["export_total_count"],
        rust_obj["export_total_amount"],
    )

    assert rust_errors == py_errors
    assert rust_errors == []


def test_validate_result_trailer_mismatch_matches_python(core):
    rust_payload = _to_rust_result_trailer()
    rust_payload["trailer_total_count"] = 5  # 実際は3件
    rust_payload = json.dumps(rust_payload, ensure_ascii=False)

    rust_errors = json.loads(core.zengin_validate_result_trailer_json(rust_payload))

    rust_obj = _to_rust_result_trailer()
    records = rust_obj["records"]
    trailer = {
        "total_count": 5,
        "total_amount": rust_obj["trailer_total_amount"],
        "paid_count": rust_obj["trailer_paid_count"],
        "paid_amount": rust_obj["trailer_paid_amount"],
        "failed_count": rust_obj["trailer_failed_count"],
        "failed_amount": rust_obj["trailer_failed_amount"],
    }
    py_errors = _py_validate_result_trailer(
        records,
        trailer,
        rust_obj["export_total_count"],
        rust_obj["export_total_amount"],
    )

    assert rust_errors == py_errors
    assert len(rust_errors) > 0
