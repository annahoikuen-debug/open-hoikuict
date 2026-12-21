"""シフトプランセル編集ルーター。

POST /shifts/plans/{id}/cells - セルのピン留め・手動修正。
"""

from __future__ import annotations

from datetime import date
from typing import Optional

from fastapi import APIRouter, Depends, Form, HTTPException, Request
from fastapi.responses import JSONResponse, RedirectResponse

from ..contracts import PlanStatus
from ..db_models import ShiftPlanCells
from ..store import ShiftRepository, ShiftRepositoryDep

router = APIRouter(prefix="/shifts", tags=["shift_schedule"])


@router.post("/plans/{plan_id}/cells")
def plans_edit_cell(
    request: Request,
    plan_id: int,
    staff_user_id: str = Form(...),
    target_date: str = Form(...),
    slot_label: str = Form(...),
    cell_state: str = Form("specified"),
    is_pinned: bool = Form(False),
    lock_version: Optional[int] = Form(None),
    repo: ShiftRepository = Depends(ShiftRepositoryDep),
):
    from sqlmodel import col, select

    from time_utils import utc_now

    from ..contracts import SolveJobStatus
    from ..db_models import ShiftDutyPatterns, ShiftSolveJobs
    from ..services.solve_inputs import resolve_slot_to_time_window

    plan = repo.get_plan(plan_id)
    if plan is None:
        raise HTTPException(status_code=404, detail="Plan not found")

    if plan.status == PlanStatus.APPROVED:
        raise HTTPException(status_code=409, detail="Approved plan cannot be edited")

    # 楽観的ロック（Optimistic Lock）検証: 他者による同時更新の検知
    if lock_version is not None and lock_version != plan.lock_version:
        raise HTTPException(
            status_code=409,
            detail="他のユーザーによってシフト計画が更新されました。画面を再読み込みしてください。",
        )

    # 求解中のセル編集競合を防止
    session = repo.session
    active_job = session.exec(
        select(ShiftSolveJobs).where(
            ShiftSolveJobs.plan_id == plan_id,
            col(ShiftSolveJobs.status).in_(
                [SolveJobStatus.QUEUED, SolveJobStatus.RUNNING]
            ),
        )
    ).first()
    if active_job is not None:
        raise HTTPException(
            status_code=409, detail="求解ジョブ実行中はセルを編集できません"
        )

    # スロットラベル検証（ステップ12）: 勤務パターンまたはスロット形式、OFFのいずれかに解決可能か
    cleaned_label = (slot_label or "").strip()
    upper_label = cleaned_label.upper()
    is_off = upper_label in ("OFF", "休", "公休", "休暇") or cell_state == "OFF"
    if not is_off:
        duty_patterns = session.exec(select(ShiftDutyPatterns)).all()
        fs = repo.facility_settings()
        windows = resolve_slot_to_time_window(
            cleaned_label, settings=fs, duty_patterns=duty_patterns
        )
        # 形式チェック: "HH:MM-HH:MM" 形式か、あるいは既知パターン
        valid = False
        if windows and any("-" in w and ":" in w for w in windows):
            valid = True
        if not valid:
            raise HTTPException(
                status_code=400,
                detail=f"無効なスロットラベルです: {slot_label}。有効な時間帯（HH:MM-HH:MM）または登録された勤務パターンを指定してください。",
            )

    parsed_date = date.fromisoformat(target_date)
    existing_cell = repo.get_plan_cell(plan_id, staff_user_id, parsed_date)

    # cell_state='pinned' で送られてきた場合の互換性
    pinned_flag = is_pinned or (cell_state == "pinned")

    if existing_cell is not None:
        existing_cell.slot_label = slot_label
        existing_cell.cell_state = cell_state
        existing_cell.is_pinned = pinned_flag
        repo.save_plan_cell(existing_cell)
    else:
        new_cell = ShiftPlanCells(
            plan_id=plan_id,
            staff_user_id=staff_user_id,
            target_date=parsed_date,
            slot_label=slot_label,
            cell_state=cell_state,
            is_pinned=pinned_flag,
        )
        repo.create_plan_cell(new_cell)

    plan.updated_at = utc_now()
    repo.save_plan(plan)

    if "application/json" in request.headers.get("accept", ""):
        return JSONResponse(
            {
                "status": "ok",
                "staff_user_id": staff_user_id,
                "target_date": target_date,
                "slot_label": slot_label,
                "cell_state": cell_state,
                "is_pinned": pinned_flag,
                "lock_version": plan.lock_version,
            }
        )
    return RedirectResponse(url=f"/shifts/plans/{plan_id}", status_code=303)
