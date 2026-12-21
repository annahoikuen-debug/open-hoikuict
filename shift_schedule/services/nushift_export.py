"""NuShift 形式 CSV エクスポートサービス。

NuShift (shiftai.data_loader) の列定義に完全準拠した CSV データを生成する:
1. children_csv_rows (園児登降園計画)
2. staff_csv_rows (職員マスタ)
3. preferences_csv_rows (希望休・有給)
"""

from __future__ import annotations

import csv
import io
import json
from datetime import date

from sqlmodel import Session, col, select

from common.csv_utils import sanitize_csv_cell
from models import (
    AttendanceRecord,
    AttendanceVerification,
    Child,
    ChildCareCertification,
    ChildStatus,
    StaffPaidLeaveRequest,
    User,
)
from rust_core_bridge import get_core as _get_rust_core
from shift_schedule.bridge import active_children, build_child_plan
from shift_schedule.db_models import (
    ChildPlannedArrivalDefaults,
    StaffContracts,
    StaffQualifications,
    StaffShiftUnavailability,
)

CHILDREN_HEADERS: list[str] = [
    "園児ID",
    "氏名",
    "年齢",
    "登園日",
    "登園時刻",
    "降園時刻",
    "短時間保育",
    "欠席",
    "欠席理由",
    "早朝保育",
    "延長保育",
    "備考",
]

STAFF_HEADERS: list[str] = [
    "職員ID",
    "氏名",
    "資格（主）",
    "資格（副）",
    "雇用形態",
    "週契約時間",
    "1日契約時間",
    "月間最小時間",
    "月間最大時間",
    "週最大出勤日数",
    "最大連続勤務日数",
    "最早始業",
    "最遅終業",
    "能力タグ",
    "36協定",
    "変形労働制",
    "備考",
]

PREFERENCES_HEADERS: list[str] = [
    "職員ID",
    "種別",
    "日付",
    "開始",
    "終了",
    "理由",
]


def _rust_csv_line(rust_fn_name: str, payload: dict) -> str | None:
    """Rust の CSV 行組み立て関数を呼び出し、BOM なしの行文字列を返す（失敗時 None）。

    戻り値は csv.writer へ渡さず ``output.write()`` で生テキストとして書き込む
    （Rust 側で Python csv.writer 互換のクオート済み）。
    """
    core = _get_rust_core()
    if core is None or not hasattr(core, rust_fn_name):
        return None
    try:
        raw = getattr(core, rust_fn_name)(json.dumps(payload, ensure_ascii=False))
        csv_str = json.loads(raw).get("csv", "")
        # BOM 付きヘッダ + 改行 + 行 の形式で返るため先頭ヘッダ行だけを除く（セル内改行を保持）
        if "\n" not in csv_str:
            return None
        _, body = csv_str.split("\n", 1)
        return body + "\r\n" if body else None
    except Exception:  # noqa: BLE001 - 失敗時は Python 実装へフォールバック
        return None


def _rust_children_row(
    child_id: str,
    name: str,
    age_years: int,
    day: str,
    arrive: str,
    depart: str,
    is_short_time: bool,
    absent: bool,
    absent_reason: str,
) -> str | None:
    return _rust_csv_line(
        "shift_ops_children_csv_json",
        {
            "rows": [
                {
                    "child_id": child_id,
                    "name": name,
                    "age_years": age_years,
                    "day": day,
                    "arrive": arrive,
                    "depart": depart,
                    "is_short_time": is_short_time,
                    "absent": absent,
                    "absent_reason": absent_reason,
                }
            ]
        },
    )


def _rust_staff_row(
    staff_user_id: str,
    display_name: str,
    main_role: str,
    sub_role: str,
    employment_type: str,
    weekly_h: str,
    daily_h: str,
    min_m_h: str,
    max_m_h: str,
    max_w_d: str,
    max_c_d: str,
    earliest: str,
    latest: str,
    has_36: str,
    variable: str,
) -> str | None:
    return _rust_csv_line(
        "shift_ops_staff_csv_json",
        {
            "rows": [
                {
                    "staff_user_id": staff_user_id,
                    "display_name": display_name,
                    "main_role": main_role,
                    "sub_role": sub_role,
                    "employment_type": employment_type,
                    "weekly_hours": weekly_h,
                    "daily_hours": daily_h,
                    "min_monthly_hours": min_m_h,
                    "max_monthly_hours": max_m_h,
                    "max_weekly_days": max_w_d,
                    "max_consecutive_days": max_c_d,
                    "earliest_start": earliest,
                    "latest_end": latest,
                    "has_36_agreement": has_36 == "true"
                    if has_36 in ("true", "false")
                    else None,
                    "variable_working_hours": variable == "true",
                }
            ]
        },
    )


def _rust_preferences_row(
    staff_user_id: str,
    kind: str,
    target_date: str,
    start: str,
    end: str,
    reason: str,
) -> str | None:
    return _rust_csv_line(
        "shift_ops_preferences_csv_json",
        {
            "rows": [
                {
                    "staff_user_id": staff_user_id,
                    "kind": kind,
                    "target_date": target_date,
                    "start_time": start or None,
                    "end_time": end or None,
                    "reason": reason,
                }
            ]
        },
    )


def children_csv_string(session: Session, start_date: date, end_date: date) -> str:
    """園児登降園計画 CSV 文字列（BOM付き UTF-8）を生成。"""
    output = io.StringIO()
    writer = csv.writer(output)
    writer.writerow(CHILDREN_HEADERS)

    # 期間内の全日付を生成
    from datetime import timedelta

    current = start_date
    all_days: list[date] = []
    while current <= end_date:
        all_days.append(current)
        current += timedelta(days=1)

    if not all_days:
        return "\ufeff" + output.getvalue()

    # 対象期間に在籍し得る園児と関連レコードを一括プリフェッチ（N+1クエリ回避）
    enrolled_children = list(
        session.exec(
            select(Child).where(
                Child.status == ChildStatus.enrolled,
                Child.enrollment_date <= end_date,
                (col(Child.withdrawal_date).is_(None))
                | (col(Child.withdrawal_date) > start_date),
            )
        ).all()
    )
    child_ids = [c.id for c in enrolled_children if c.id is not None]
    if not child_ids:
        return "\ufeff" + output.getvalue()

    att_records = session.exec(
        select(AttendanceRecord).where(
            col(AttendanceRecord.child_id).in_(child_ids),
            AttendanceRecord.attendance_date >= start_date,
            AttendanceRecord.attendance_date <= end_date,
        )
    ).all()
    att_map = {(r.child_id, r.attendance_date): r for r in att_records}

    p_defaults_by_child: dict[int, list[ChildPlannedArrivalDefaults]] = {}
    for p_def_item in session.exec(
        select(ChildPlannedArrivalDefaults).where(
            col(ChildPlannedArrivalDefaults.child_id).in_(child_ids),
            ChildPlannedArrivalDefaults.effective_from <= end_date,
            (col(ChildPlannedArrivalDefaults.effective_to).is_(None))
            | (col(ChildPlannedArrivalDefaults.effective_to) >= start_date),
        )
    ).all():
        p_defaults_by_child.setdefault(p_def_item.child_id, []).append(p_def_item)

    certs_by_child: dict[int, list[ChildCareCertification]] = {}
    for cert_item in session.exec(
        select(ChildCareCertification).where(
            col(ChildCareCertification.child_id).in_(child_ids),
            ChildCareCertification.is_active == True,  # noqa: E712
            ChildCareCertification.effective_from <= end_date,
            (col(ChildCareCertification.effective_to).is_(None))
            | (col(ChildCareCertification.effective_to) >= start_date),
        )
    ).all():
        certs_by_child.setdefault(cert_item.child_id, []).append(cert_item)

    verifs = session.exec(
        select(AttendanceVerification).where(
            col(AttendanceVerification.child_id).in_(child_ids),
            AttendanceVerification.target_date >= start_date,
            AttendanceVerification.target_date <= end_date,
        )
    ).all()
    verif_map = {(v.child_id, v.target_date): v for v in verifs}

    for day in all_days:
        kids = active_children(session, day)
        kids = [
            c
            for c in enrolled_children
            if c.enrollment_date <= day
            and (c.withdrawal_date is None or c.withdrawal_date > day)
        ]
        for child in kids:
            if child.id is None:
                continue
            rec = session.exec(
                select(AttendanceRecord).where(
                    AttendanceRecord.child_id == child.id,
                    AttendanceRecord.attendance_date == day,
                )
            ).first()
            p_def = session.exec(
                select(ChildPlannedArrivalDefaults).where(
                    ChildPlannedArrivalDefaults.child_id == child.id,
                    (col(ChildPlannedArrivalDefaults.effective_to).is_(None))
                    | (col(ChildPlannedArrivalDefaults.effective_to) >= day),
                    ChildPlannedArrivalDefaults.effective_from <= day,
                )
            ).first()
            cert = session.exec(
                select(ChildCareCertification).where(
                    ChildCareCertification.child_id == child.id,
                    ChildCareCertification.is_active == True,  # noqa: E712
                    ChildCareCertification.effective_from <= day,
                    (col(ChildCareCertification.effective_to).is_(None))
                    | (col(ChildCareCertification.effective_to) >= day),
                )
            ).first()
            verif = session.exec(
                select(AttendanceVerification).where(
                    AttendanceVerification.child_id == child.id,
                    AttendanceVerification.target_date == day,
                )
            ).first()
            rec = att_map.get((child.id, day))
            p_def = next(
                (
                    d
                    for d in p_defaults_by_child.get(child.id, ())
                    if d.effective_from <= day
                    and (d.effective_to is None or d.effective_to >= day)
                ),
                None,
            )
            cert = next(
                (
                    c_item
                    for c_item in certs_by_child.get(child.id, ())
                    if c_item.effective_from <= day
                    and (c_item.effective_to is None or c_item.effective_to >= day)
                ),
                None,
            )
            verif = verif_map.get((child.id, day))

            cp = build_child_plan(
                session,
                child,
                day,
                attendance_record=rec,
                planned_arrival_default=p_def,
                certification=cert,
                verification=verif,
            )
            if cp is None:
                continue

            # 年齢数値
            age_years = (day - child.birth_date).days // 365

            _fields = (
                cp.child_id,
                cp.name,
                str(age_years),
                day.isoformat(),
                cp.arrive.strftime("%H:%M") if cp.arrive else "08:00",
                cp.depart.strftime("%H:%M") if cp.depart else "18:00",
                "true" if cp.is_short_time else "false",
                "true" if cp.absent else "false",
                getattr(verif, "status", "") or "",
                "false",
                "false",
                "",
            )
            _rust = _rust_children_row(
                child_id=str(cp.child_id),
                name=str(cp.name),
                age_years=age_years,
                day=day.isoformat(),
                arrive=_fields[4],
                depart=_fields[5],
                is_short_time=cp.is_short_time,
                absent=cp.absent,
                absent_reason=_fields[8],
            )
            if _rust is not None:
                output.write(_rust)
            else:
                writer.writerow([sanitize_csv_cell(v) for v in _fields])

    return "\ufeff" + output.getvalue()


def staff_csv_string(session: Session) -> str:
    """職員マスタ CSV 文字列（BOM付き UTF-8）を生成。"""
    output = io.StringIO()
    writer = csv.writer(output)
    writer.writerow(STAFF_HEADERS)

    today = date.today()
    users = session.exec(
        select(User)
        .where(User.is_active == True)
        .order_by(col(User.staff_sort_order), col(User.display_name))  # noqa: E712
    ).all()

    for u in users:
        u_hex = u.id.hex if hasattr(u.id, "hex") else str(u.id)
        u_str = str(u.id)
        uids = [u_hex, u_str]

        quals = session.exec(
            select(StaffQualifications).where(
                col(StaffQualifications.staff_user_id).in_(uids),
                (col(StaffQualifications.effective_to).is_(None))
                | (col(StaffQualifications.effective_to) >= today),
            )
        ).all()
        contract = session.exec(
            select(StaffContracts)
            .where(
                col(StaffContracts.staff_user_id).in_(uids),
                (col(StaffContracts.effective_to).is_(None))
                | (col(StaffContracts.effective_to) >= today),
            )
            .order_by(
                col(StaffContracts.effective_from).desc(), col(StaffContracts.id).desc()
            )
        ).first()

        if quals and quals[0].role:
            main_role = quals[0].role
        elif getattr(u, "staff_role", None) in ("admin", "principal", "head"):
            main_role = "園長・主任（配置対象外）"
        else:
            main_role = "保育士"
        sub_role = quals[1].role if len(quals) > 1 else ""

        emp_type = contract.employment_type if contract else "正職員"
        weekly_h = (
            str(contract.weekly_hours) if contract and contract.weekly_hours else "40.0"
        )
        daily_h = (
            str(contract.daily_hours) if contract and contract.daily_hours else "8.0"
        )
        min_m_h = (
            str(contract.min_monthly_hours)
            if contract and contract.min_monthly_hours
            else ""
        )
        max_m_h = (
            str(contract.max_monthly_hours)
            if contract and contract.max_monthly_hours
            else ""
        )
        max_w_d = (
            str(contract.max_weekly_days)
            if contract and contract.max_weekly_days
            else ""
        )
        max_c_d = (
            str(contract.max_consecutive_days)
            if contract and contract.max_consecutive_days
            else ""
        )
        earliest = (
            contract.earliest_start if contract and contract.earliest_start else "07:00"
        )
        latest = contract.latest_end if contract and contract.latest_end else "19:00"
        has_36 = "true" if (contract is None or contract.has_36_agreement) else "false"
        variable = "true" if (contract and contract.variable_working_hours) else "false"

        _rust = _rust_staff_row(
            staff_user_id=u_hex,
            display_name=str(u.display_name or u.email),
            main_role=main_role,
            sub_role=sub_role,
            employment_type=emp_type,
            weekly_h=weekly_h,
            daily_h=daily_h,
            min_m_h=min_m_h,
            max_m_h=max_m_h,
            max_w_d=max_w_d,
            max_c_d=max_c_d,
            earliest=earliest,
            latest=latest,
            has_36=has_36,
            variable=variable,
        )
        if _rust is not None:
            output.write(_rust)
        else:
            writer.writerow(
                [
                    sanitize_csv_cell(v)
                    for v in (
                        u_hex,
                        u.display_name or u.email,
                        main_role,
                        sub_role,
                        emp_type,
                        weekly_h,
                        daily_h,
                        min_m_h,
                        max_m_h,
                        max_w_d,
                        max_c_d,
                        earliest,
                        latest,
                        "",
                        has_36,
                        variable,
                        "",
                    )
                ]
            )

    return "\ufeff" + output.getvalue()


def preferences_csv_string(session: Session, start_date: date, end_date: date) -> str:
    """希望休・有給 CSV 文字列（BOM付き UTF-8）を生成。"""
    output = io.StringIO()
    writer = csv.writer(output)
    writer.writerow(PREFERENCES_HEADERS)

    # 1. 承認済み希望休
    unavails = session.exec(
        select(StaffShiftUnavailability).where(
            StaffShiftUnavailability.target_date >= start_date,
            StaffShiftUnavailability.target_date <= end_date,
            StaffShiftUnavailability.status == "approved",
        )
    ).all()
    for un in unavails:
        _kind = "出勤不可" if (not un.start_time and not un.end_time) else "希望休"
        _rust = _rust_preferences_row(
            staff_user_id=str(un.staff_user_id),
            kind=_kind,
            target_date=un.target_date.isoformat(),
            start=un.start_time or "",
            end=un.end_time or "",
            reason=un.reason or "",
        )
        if _rust is not None:
            output.write(_rust)
        else:
            writer.writerow(
                [
                    sanitize_csv_cell(v)
                    for v in (
                        un.staff_user_id,
                        _kind,
                        un.target_date.isoformat(),
                        un.start_time or "",
                        un.end_time or "",
                        un.reason or "",
                    )
                ]
            )

    # 2. 承認済み有給
    paid_leaves = session.exec(
        select(StaffPaidLeaveRequest).where(
            StaffPaidLeaveRequest.target_date >= start_date,
            StaffPaidLeaveRequest.target_date <= end_date,
            StaffPaidLeaveRequest.status == "APPROVED",
        )
    ).all()
    for pl in paid_leaves:
        uid_hex = (
            pl.staff_user_id.hex
            if hasattr(pl.staff_user_id, "hex")
            else str(pl.staff_user_id)
        )
        _reason = pl.reason or "有給休暇"
        _rust = _rust_preferences_row(
            staff_user_id=uid_hex,
            kind="出勤不可",
            target_date=pl.target_date.isoformat(),
            start="",
            end="",
            reason=_reason,
        )
        if _rust is not None:
            output.write(_rust)
        else:
            writer.writerow(
                [
                    sanitize_csv_cell(v)
                    for v in (
                        uid_hex,
                        "出勤不可",
                        pl.target_date.isoformat(),
                        "",
                        "",
                        _reason,
                    )
                ]
            )

    return "\ufeff" + output.getvalue()
