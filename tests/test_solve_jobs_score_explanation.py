"""ShiftSolveJobs の Timefold 互換スコアおよびスコア説明永続化テスト (改善案 1)."""

from __future__ import annotations

import json
from datetime import date
from uuid import uuid4

import pytest
from sqlmodel import Session, select

from database import engine
from models import User
from shift_schedule.contracts import PlanStatus, SolveJobStatus
from shift_schedule.db_models import (
    ShiftFacilitySettings,
    ShiftPlans,
    ShiftSolveJobs,
    StaffContracts,
    StaffQualifications,
)
from shift_schedule.services.solve_jobs import _run_solve_sync


def test_求解完了ジョブのstatsにShiftScoreとスコア説明がJSON永続化されること():
    """求解が完了したジョブの stats カラムに Hard/Soft スコアと ConstraintMatch が含まれることを検証する。"""
    with Session(engine) as session:
        if session.get(ShiftFacilitySettings, 1) is None:
            session.add(
                ShiftFacilitySettings(
                    id=1,
                    min_two_staff_rule=False,
                    enforce_min_two=False,
                )
            )
            session.commit()
        # 求解には職員が1名以上必要（0名だと Stage 1 が実行不能になる）
        for _ in range(2):
            uid = uuid4()
            session.add(
                User(
                    id=uid,
                    email=f"score_explain_{uid.hex[:6]}@example.com",
                    display_name="スコア説明職員",
                    role="staff",
                    is_active=True,
                )
            )
            session.add(
                StaffQualifications(
                    staff_user_id=uid.hex,
                    role="保育士",
                    effective_from=date(2026, 4, 1),
                )
            )
            session.add(
                StaffContracts(
                    staff_user_id=uid.hex,
                    employment_type="正職員",
                    weekly_hours=40.0,
                    daily_hours=8.0,
                    effective_from=date(2026, 4, 1),
                )
            )
        session.commit()
        # テスト用プランを作成
        plan = ShiftPlans(
            target_month="2026-11",
            status=PlanStatus.DRAFT,
            staffing_standard_key="福岡市",
        )
        session.add(plan)
        session.commit()
        session.refresh(plan)

        job = ShiftSolveJobs(
            plan_id=plan.id,
            status=SolveJobStatus.QUEUED,
            time_limit_sec=15,
        )
        session.add(job)
        session.commit()
        session.refresh(job)

        # ワーカー同期実行
        _run_solve_sync(
            job_id=job.id,
            plan_id=plan.id,
            target_month="2026-11",
            staffing_standard_key="福岡市",
            time_limit_sec=15,
        )

        session.refresh(job)
        if job.status != SolveJobStatus.SUCCEEDED:
            print("JOB FAILED WITH ERROR:", job.error_message)
        assert job.status == SolveJobStatus.SUCCEEDED
        assert job.stats is not None

        stats_data = json.loads(job.stats)
        assert "score" in stats_data
        score = stats_data["score"]
        assert "hard_score" in score
        assert "soft_score" in score
        assert "is_feasible" in score
        assert "matches" in score

        # ハードスコアは数値（適法なら0、違反あれば負数）
        assert isinstance(score["hard_score"], int)
        assert isinstance(score["soft_score"], (int, float))
