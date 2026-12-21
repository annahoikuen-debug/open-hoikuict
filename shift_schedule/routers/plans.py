"""シフトプランルーター。

GET/POST /shifts/plans - プラン一覧・作成
GET /shifts/plans/{id} - プラン詳細
POST /shifts/plans/{id}/solve - 求解ジョブ発行
"""

from __future__ import annotations

import logging

from fastapi import APIRouter, Depends, Form, HTTPException, Request
from fastapi.responses import HTMLResponse, RedirectResponse, Response
from sqlmodel import col, select

from auth import require_can_edit

from ..contracts import PlanStatus
from ..db_models import ShiftPlans, ShiftSolveJobs
from ..services.solve_jobs import schedule_solve, solver_available
from ..store import ShiftRepository, ShiftRepositoryDep

router = APIRouter(prefix="/shifts", tags=["shift_schedule"])
logger = logging.getLogger(__name__)


@router.get("/plans", response_class=HTMLResponse)
def plans_list(
    request: Request,
    repo: ShiftRepository = Depends(ShiftRepositoryDep),
) -> HTMLResponse:
    plans = repo.session.exec(
        select(ShiftPlans).order_by(col(ShiftPlans.target_month).desc())
    ).all()
    from template_utils import create_templates

    templates = create_templates()
    return templates.TemplateResponse(
        request,
        "shift_schedule/plans_list.html",
        {
            "request": request,
            "plans": plans,
            "solver_available": solver_available(),
            "cbc_available": solver_available(),
        },
    )


@router.post("/plans", dependencies=[Depends(require_can_edit)])
def plans_create(
    target_month: str = Form(...),
    staffing_standard_key: str = Form("fukuoka_city"),
    repo: ShiftRepository = Depends(ShiftRepositoryDep),
) -> Response:
    existing = repo.get_plan_by_month(target_month)
    if existing is not None:
        return RedirectResponse(url=f"/shifts/plans/{existing.id}", status_code=303)

    plan = ShiftPlans(
        target_month=target_month,
        status=PlanStatus.DRAFT,
        staffing_standard_key=staffing_standard_key,
    )
    repo.create_plan(plan)
    # DBコミット後のIDを取得するため再取得
    created = repo.get_plan_by_month(target_month)
    if created is None:
        raise HTTPException(status_code=500, detail="Created plan could not be loaded")
    return RedirectResponse(url=f"/shifts/plans/{created.id}", status_code=303)


@router.get("/plans/{plan_id}", response_class=HTMLResponse)
def plans_detail(
    plan_id: int,
    request: Request,
    repo: ShiftRepository = Depends(ShiftRepositoryDep),
) -> HTMLResponse:
    plan = repo.get_plan(plan_id)
    if plan is None:
        from fastapi import HTTPException

        raise HTTPException(status_code=404, detail="Plan not found")

    cells = repo.list_plan_cells(plan_id)
    violations = repo.list_violations(plan_id)
    audits = repo.list_audits(plan_id)
    jobs = repo.session.exec(
        select(ShiftSolveJobs)
        .where(ShiftSolveJobs.plan_id == plan_id)
        .order_by(col(ShiftSolveJobs.requested_at).desc())
    ).all()

    # 配置割れギャップ検査（今日以降またはプラン月最初の日のギャップチェック）
    gap_warnings = []
    if cells:
        from ..services.gap_detector import detect_day_gap

        target_dates = sorted({c.target_date for c in cells})
        for td in target_dates:
            try:
                gap_warnings.extend(detect_day_gap(repo.session, plan_id, td))
            except Exception:
                logger.exception("detect_day_gap failed for plan %s on %s", plan_id, td)

    # 微調整③: 不足枠（BLOCKER）に対する「処方箋（ヘルプ提案）」の生成
    prescriptions = []
    shortfall_violations = [
        v for v in violations if v.severity == "BLOCKER" and "SHORTFALL" in v.code
    ]
    if shortfall_violations:
        from models import User

        users = repo.session.exec(select(User).where(User.is_active == True)).all()  # noqa: E712
        seen_targets = set()
        for sv in shortfall_violations:
            key = (sv.target_date, sv.slot_label)
            if key in seen_targets:
                continue
            seen_targets.add(key)
            day_cells = [
                c
                for c in cells
                if c.target_date == sv.target_date
                and c.cell_state in ("WORK", "specified", "pinned")
            ]
            working_user_ids = {str(c.staff_user_id) for c in day_cells}

            candidate_names = []
            for u in users:
                if (
                    str(u.id) not in working_user_ids
                    and u.id.hex not in working_user_ids
                ):
                    candidate_names.append(u.display_name or u.email)
                if len(candidate_names) >= 2:
                    break

            candidate_text = (
                "、".join(candidate_names)
                if candidate_names
                else "常勤の残業延長または応援派遣"
            )
            prescriptions.append(
                {
                    "date": sv.target_date,
                    "slot": sv.slot_label,
                    "code": sv.code,
                    "message": sv.message,
                    "suggested_helpers": candidate_text,
                }
            )
            if len(prescriptions) >= 4:
                break

    # スロット選択肢の動的生成（既存セル + 勤務パターン + 既定）
    from ..db_models import ShiftDutyPatterns

    duty_patterns = repo.session.exec(select(ShiftDutyPatterns)).all()
    dynamic_slots = set()
    for c in cells:
        if c.slot_label and c.slot_label != "OFF":
            dynamic_slots.add(c.slot_label)
    for dp in duty_patterns:
        dynamic_slots.add(f"{dp.start_time}-{dp.end_time}")
        if dp.name:
            dynamic_slots.add(dp.name)
    slot_options = sorted(dynamic_slots)

    # 職員名マッピング (UUID hex/str -> display_name)
    from models import User

    all_users = repo.session.exec(select(User)).all()
    staff_names: dict[str, str] = {}
    for u in all_users:
        name = u.display_name or u.email
        staff_names[str(u.id)] = name
        staff_names[u.id.hex] = name

    # Timefold 思想: 最新提案 (Diff Review) および最新ジョブスコアの取得
    import json

    from ..db_models import ShiftPlanProposals

    latest_proposal = repo.session.exec(
        select(ShiftPlanProposals)
        .where(
            ShiftPlanProposals.plan_id == plan_id,
            ShiftPlanProposals.status == "pending",
        )
        .order_by(col(ShiftPlanProposals.created_at).desc())
    ).first()

    latest_job = jobs[0] if jobs else None
    score_info = None
    if latest_job and latest_job.stats:
        try:
            parsed_stats = json.loads(latest_job.stats)
            score_info = parsed_stats.get("score")
        except Exception:
            pass

    fac_setting = repo.facility_settings()
    facility_id = fac_setting.id if fac_setting else 1

    from ..services.diagnostics_service import get_plan_suggestions_with_state

    suggestion_state = get_plan_suggestions_with_state(repo.session, plan)

    matrix_dates = sorted({c.target_date for c in cells})
    matrix_staff = sorted(
        {c.staff_user_id for c in cells}, key=lambda uid: staff_names.get(uid, uid)
    )
    cell_matrix = {(c.staff_user_id, c.target_date): c for c in cells}

    from template_utils import create_templates

    templates = create_templates()
    return templates.TemplateResponse(
        request,
        "shift_schedule/plan_detail.html",
        {
            "request": request,
            "plan": plan,
            "cells": cells,
            "matrix_dates": matrix_dates,
            "matrix_staff": matrix_staff,
            "cell_matrix": cell_matrix,
            "violations": violations,
            "audits": audits,
            "jobs": jobs,
            "latest_job": latest_job,
            "latest_proposal": latest_proposal,
            "score_info": score_info,
            "facility_id": facility_id,
            "all_users": all_users,
            "gap_warnings": gap_warnings,
            "prescriptions": prescriptions,
            "ai_suggestions": suggestion_state["suggestions"],
            "suggestion_history": suggestion_state["history"],
            "slot_options": slot_options,
            "staff_names": staff_names,
            "solver_available": solver_available(),
            "cbc_available": solver_available(),
        },
    )


@router.post("/plans/{plan_id}/solve", dependencies=[Depends(require_can_edit)])
def plans_solve(
    plan_id: int,
    request: Request,
    time_limit_sec: int = Form(30),
    repo: ShiftRepository = Depends(ShiftRepositoryDep),
) -> Response:
    plan = repo.get_plan(plan_id)
    if plan is None:
        from fastapi import HTTPException

        raise HTTPException(status_code=404, detail="Plan not found")

    # 承認済みプランは再求解不可
    if plan.status == PlanStatus.APPROVED:
        from fastapi import HTTPException

        raise HTTPException(status_code=409, detail="Approved plan cannot be re-solved")

    if not solver_available():
        from fastapi import HTTPException

        raise HTTPException(
            status_code=400,
            detail="シフト最適化ソルバー (HiGHS / CBC) がサーバー上で利用できません。管理者に環境設定を確認してください。",
        )

    # 認証職員情報の解決
    from audit_logger import record_audit_event
    from auth import get_optional_current_staff_user

    staff = get_optional_current_staff_user(request)
    staff_id_str = staff.staff_id if staff else None
    actor_user_id = str(staff.user_id) if staff and staff.user_id else staff_id_str

    numeric_user_id = None
    if staff and staff.user_id:
        try:
            numeric_user_id = int(str(staff.user_id))
        except (ValueError, TypeError):
            numeric_user_id = staff.user_id.int % (2**31 - 1)

    job_id = schedule_solve(
        plan_id=plan_id,
        target_month=plan.target_month,
        staffing_standard_key=plan.staffing_standard_key,
        requested_by_user_id=numeric_user_id,
        time_limit_sec=time_limit_sec,
    )

    # 監査ログを記録
    record_audit_event(
        actor_user_id=actor_user_id or "anonymous",
        actor_role=staff.role.value
        if staff and hasattr(staff.role, "value")
        else (str(staff.role) if staff else None),
        target_resource="shift_plan",
        resource_id=plan_id,
        action="solve_requested",
        ip_address=request.client.host if request.client else None,
        detail={
            "target_month": plan.target_month,
            "job_id": job_id,
            "staffing_standard_key": plan.staffing_standard_key,
            "time_limit_sec": time_limit_sec,
        },
    )

    from fastapi.responses import JSONResponse  # noqa: F401

    if (
        request.headers.get("accept") == "application/json"
        or request.headers.get("x-requested-with") == "XMLHttpRequest"
    ):
        return JSONResponse({"status": "ok", "job_id": job_id})

    return RedirectResponse(
        url=f"/shifts/plans/{plan_id}?job_id={job_id}", status_code=303
    )


@router.get("/plans/{plan_id}/status")
def plans_status(
    plan_id: int,
    repo: ShiftRepository = Depends(ShiftRepositoryDep),
):
    plan = repo.get_plan(plan_id)
    if plan is None:
        from fastapi import HTTPException

        raise HTTPException(status_code=404, detail="Plan not found")

    latest_job = repo.session.exec(
        select(ShiftSolveJobs)
        .where(ShiftSolveJobs.plan_id == plan_id)
        .order_by(col(ShiftSolveJobs.requested_at).desc())
    ).first()

    return {
        "plan_id": plan_id,
        "status": plan.status,
        "job_status": latest_job.status if latest_job else None,
        "error_message": latest_job.error_message if latest_job else None,
        "finished_at": latest_job.finished_at.isoformat()
        if latest_job and latest_job.finished_at
        else None,
    }


@router.post("/plans/{plan_id}/approve", dependencies=[Depends(require_can_edit)])
def plans_approve(
    plan_id: int,
    repo: ShiftRepository = Depends(ShiftRepositoryDep),
) -> Response:
    plan = repo.get_plan(plan_id)
    if plan is None:
        from fastapi import HTTPException

        raise HTTPException(status_code=404, detail="Plan not found")

    violations = repo.list_violations(plan_id)
    blockers = [v for v in violations if v.severity == "BLOCKER"]
    if blockers:
        from fastapi import HTTPException

        raise HTTPException(
            status_code=409,
            detail=f"BLOCKER 違反が {len(blockers)} 件残っているため承認できません。労基法・配置基準違反を解消してください。",
        )

    plan.status = PlanStatus.APPROVED
    repo.save_plan(plan)
    return RedirectResponse(url=f"/shifts/plans/{plan_id}", status_code=303)


@router.post("/plans/{plan_id}/reopen", dependencies=[Depends(require_can_edit)])
def plans_reopen(
    plan_id: int,
    repo: ShiftRepository = Depends(ShiftRepositoryDep),
) -> Response:
    """確定済みシフトを改訂モード（AI作成済み）に戻し、突発欠勤等の差し替えを可能にする。"""
    plan = repo.get_plan(plan_id)
    if plan is None:
        from fastapi import HTTPException

        raise HTTPException(status_code=404, detail="Plan not found")

    if plan.status == PlanStatus.APPROVED:
        cells = repo.list_plan_cells(plan_id)
        plan.status = PlanStatus.GENERATED if cells else PlanStatus.DRAFT
        repo.save_plan(plan)
    return RedirectResponse(
        url=f"/shifts/plans/{plan_id}?msg=改訂モードに切り替えました。修正後に再度「シフト確定」を押してください。",
        status_code=303,
    )


# ---------------------------------------------------------------------------
# Timefold 思想に基づくリアルタイムジョブ制御 & 差分レビュー API
# ---------------------------------------------------------------------------


@router.get("/solve-jobs/{job_id}/progress")
def get_solve_job_progress(job_id: int):
    """ジョブの求解進捗（フェーズ、進捗率%、暫定スコア）を取得する。"""
    from ..services.solver_manager import solver_manager

    return solver_manager.get_progress(job_id)


@router.post("/solve-jobs/{job_id}/cancel", dependencies=[Depends(require_can_edit)])
def cancel_solve_job(job_id: int):
    """実行中または待機中の求解ジョブを協調的に中断する。"""
    from ..services.solver_manager import solver_manager

    success = solver_manager.cancel_job(job_id)
    return {"job_id": job_id, "cancelled": success}


@router.get("/plans/{plan_id}/proposals/latest")
def get_latest_plan_proposal(
    plan_id: int,
    repo: ShiftRepository = Depends(ShiftRepositoryDep),
):
    """直近の求解提案と現行シフトの差分（Diff）を取得する。"""
    import json

    from ..db_models import ShiftPlanProposals

    proposal = repo.session.exec(
        select(ShiftPlanProposals)
        .where(ShiftPlanProposals.plan_id == plan_id)
        .order_by(col(ShiftPlanProposals.created_at).desc())
    ).first()

    if not proposal:
        return {"proposal": None}

    diff_data = {}
    if proposal.diff_summary:
        try:
            diff_data = json.loads(proposal.diff_summary)
        except Exception:
            pass

    return {
        "proposal_id": proposal.id,
        "job_id": proposal.job_id,
        "status": proposal.status,
        "hard_score": proposal.hard_score,
        "soft_score": proposal.soft_score,
        "diff": diff_data,
        "created_at": proposal.created_at.isoformat() if proposal.created_at else None,
    }


@router.post(
    "/plans/{plan_id}/proposals/{proposal_id}/apply",
    dependencies=[Depends(require_can_edit)],
)
def apply_plan_proposal(
    plan_id: int,
    proposal_id: int,
    repo: ShiftRepository = Depends(ShiftRepositoryDep),
):
    """提案されたシフト差分を承認し、本番セルへコミット反映する。"""
    from ..services.diff_review import apply_proposal

    try:
        applied_count = apply_proposal(repo.session, proposal_id)
        return {"success": True, "applied_count": applied_count}
    except Exception as e:
        from fastapi import HTTPException

        raise HTTPException(status_code=400, detail=str(e))


@router.post(
    "/plans/{plan_id}/proposals/{proposal_id}/reject",
    dependencies=[Depends(require_can_edit)],
)
def reject_plan_proposal(
    plan_id: int,
    proposal_id: int,
    repo: ShiftRepository = Depends(ShiftRepositoryDep),
):
    """提案されたシフトを破棄する。"""
    from ..services.diff_review import reject_proposal

    try:
        reject_proposal(repo.session, proposal_id)
        return {"success": True, "rejected": True}
    except Exception as e:
        from fastapi import HTTPException

        raise HTTPException(status_code=400, detail=str(e))


from pydantic import BaseModel


class RealtimeReplanBody(BaseModel):
    target_dates: list[str]
    absent_staff_user_ids: list[str] = []
    time_limit_sec: int = 5
    direct_apply: bool = False
    fast_heuristic: bool = True


@router.post(
    "/plans/{plan_id}/realtime-replan", dependencies=[Depends(require_can_edit)]
)
@router.post(
    "/plans/{plan_id}/replan-instant", dependencies=[Depends(require_can_edit)]
)
def realtime_replan(
    plan_id: int,
    body: RealtimeReplanBody,
    request: Request,
    repo: ShiftRepository = Depends(ShiftRepositoryDep),
):
    """突発欠勤に対応する部分再計画を高速（1秒未満〜3秒）に実行し、提案を生成する。"""
    from datetime import datetime as dtt

    from ..services.replan import execute_realtime_replan

    t_dates = [dtt.strptime(ds, "%Y-%m-%d").date() for ds in body.target_dates]
    try:
        res = execute_realtime_replan(
            session=repo.session,
            plan_id=plan_id,
            target_dates=t_dates,
            absent_staff_user_ids=body.absent_staff_user_ids,
            time_limit_sec=body.time_limit_sec,
            direct_apply=body.direct_apply,
            fast_heuristic=body.fast_heuristic,
        )
        return res
    except Exception as e:
        from fastapi import HTTPException

        raise HTTPException(status_code=400, detail=str(e))


@router.get("/plans/{plan_id}/diagnostics")
def get_plan_diagnostics_endpoint(
    plan_id: int,
    repo: ShiftRepository = Depends(ShiftRepositoryDep),
):
    """プランの過剰制約診断レポートおよびAIサジェストを取得する。"""
    from ..services.diagnostics_service import get_plan_diagnostics

    return get_plan_diagnostics(repo.session, plan_id)


def _handle_suggestion_action(
    plan_id: int,
    suggestion_id: str,
    action: str,
    request: Request,
    repo: ShiftRepository,
    reason_code: str | None = None,
    reason_note: str | None = None,
):
    from fastapi import HTTPException
    from fastapi.responses import JSONResponse  # noqa: F401

    from audit_logger import record_audit_event
    from auth import get_current_staff_user

    from ..services.diagnostics_service import (
        SuggestionActionError,
        record_suggestion_action,
    )

    plan = repo.get_plan(plan_id)
    if plan is None:
        raise HTTPException(status_code=404, detail="Plan not found")

    staff_user = get_current_staff_user(request)
    actor_user_id = str(staff_user.user_id) if staff_user.user_id else None
    actor_name = staff_user.name

    try:
        row = record_suggestion_action(
            session=repo.session,
            plan=plan,
            suggestion_id=suggestion_id,
            action=action,
            actor_user_id=actor_user_id,
            actor_name=actor_name,
            reason_code=reason_code,
            reason_note=reason_note,
        )
    except SuggestionActionError as exc:
        raise HTTPException(status_code=exc.status_code, detail=exc.message)

    record_audit_event(
        actor_user_id=actor_user_id,
        actor_role=str(
            staff_user.role.value
            if hasattr(staff_user.role, "value")
            else staff_user.role
        ),
        target_resource="shift_suggestion",
        resource_id=f"{plan_id}:{suggestion_id}",
        action=f"suggestion_{action}",
        detail={
            "plan_id": plan_id,
            "suggestion_id": suggestion_id,
            "reason_code": reason_code,
            "reason_note": reason_note,
            "notified_staff_ids": row.notified_staff_ids,
        },
    )

    accept_header = request.headers.get("accept", "")
    if (
        "application/json" in accept_header
        or request.headers.get("x-requested-with") == "fetch"
    ):
        return JSONResponse(
            {
                "ok": True,
                "id": row.id,
                "suggestion_id": row.suggestion_id,
                "action": row.action,
                "notified_staff_ids": row.notified_staff_ids,
            }
        )
    return RedirectResponse(
        url=f"/shifts/plans/{plan_id}#suggestion-panel", status_code=303
    )


@router.post(
    "/plans/{plan_id}/suggestions/{suggestion_id}/adopt",
    dependencies=[Depends(require_can_edit)],
)
def adopt_plan_suggestion(
    plan_id: int,
    suggestion_id: str,
    request: Request,
    reason_note: str | None = Form(default=None),
    repo: ShiftRepository = Depends(ShiftRepositoryDep),
):
    """過剰制約サジェストを採用し、対象職員へ打診通知を送信する。"""
    return _handle_suggestion_action(
        plan_id=plan_id,
        suggestion_id=suggestion_id,
        action="adopted",
        request=request,
        repo=repo,
        reason_note=reason_note,
    )


@router.post(
    "/plans/{plan_id}/suggestions/{suggestion_id}/hold",
    dependencies=[Depends(require_can_edit)],
)
def hold_plan_suggestion(
    plan_id: int,
    suggestion_id: str,
    request: Request,
    reason_note: str | None = Form(default=None),
    repo: ShiftRepository = Depends(ShiftRepositoryDep),
):
    """過剰制約サジェストを保留にする。"""
    return _handle_suggestion_action(
        plan_id=plan_id,
        suggestion_id=suggestion_id,
        action="hold",
        request=request,
        repo=repo,
        reason_note=reason_note,
    )


@router.post(
    "/plans/{plan_id}/suggestions/{suggestion_id}/reject",
    dependencies=[Depends(require_can_edit)],
)
def reject_plan_suggestion(
    plan_id: int,
    suggestion_id: str,
    request: Request,
    reason_code: str = Form(...),
    reason_note: str | None = Form(default=None),
    repo: ShiftRepository = Depends(ShiftRepositoryDep),
):
    """過剰制約サジェストを却下理由付きで却下する。"""
    return _handle_suggestion_action(
        plan_id=plan_id,
        suggestion_id=suggestion_id,
        action="rejected",
        request=request,
        repo=repo,
        reason_code=reason_code,
        reason_note=reason_note,
    )
