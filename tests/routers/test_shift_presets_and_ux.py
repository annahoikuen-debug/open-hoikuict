from __future__ import annotations

import pytest
from fastapi import FastAPI
from fastapi.testclient import TestClient
from shiftai.local_rules import get_standard
from sqlalchemy.pool import StaticPool
from sqlmodel import Session, SQLModel, create_engine

import database
from auth import Role, StaffUser, get_current_staff_user
from shift_schedule.contracts import PlanStatus, StaffingStandardKey
from shift_schedule.db_models import ShiftPlans
from shift_schedule.routers.plans_edit import router as plans_edit_router
from shift_schedule.store import ShiftRepositoryDep, SqlModelShiftRepository


@pytest.mark.parametrize(
    "key,expected_name",
    [
        (StaffingStandardKey.NATIONAL_MIN, "全国基準（厚労省）"),
        (StaffingStandardKey.KODOMO_EN, "認定こども園（幼保連携型）"),
        (StaffingStandardKey.SMALL_SCALE, "小規模保育事業（A型・B型）"),
        (StaffingStandardKey.ENTERPRISE_LED, "企業主導型保育事業（単独枠）"),
        (StaffingStandardKey.UNLICENSED, "認可外保育施設（指導監督基準）"),
    ],
)
def test_extended_staffing_standard_presets_resolve(key, expected_name):
    std = get_standard(str(key))
    assert std.name == expected_name


def test_plans_edit_cell_json_quick_paint(monkeypatch):
    engine = create_engine(
        "sqlite://",
        connect_args={"check_same_thread": False},
        poolclass=StaticPool,
    )
    SQLModel.metadata.create_all(engine)
    monkeypatch.setattr(database, "engine", engine)

    with Session(engine) as session:
        plan = ShiftPlans(
            target_month="2026-12",
            staffing_standard_key=StaffingStandardKey.KODOMO_EN,
            status=PlanStatus.GENERATED,
            lock_version=1,
        )
        session.add(plan)
        session.commit()
        session.refresh(plan)

        app = FastAPI()
        app.include_router(plans_edit_router)
        app.dependency_overrides[ShiftRepositoryDep] = lambda: SqlModelShiftRepository(
            session
        )
        app.dependency_overrides[get_current_staff_user] = lambda: StaffUser(
            role=Role.ADMIN,
            name="園長",
        )

        with TestClient(app) as client:
            resp = client.post(
                f"/shifts/plans/{plan.id}/cells",
                data={
                    "staff_user_id": "staff-1",
                    "target_date": "2026-12-01",
                    "slot_label": "OFF",
                    "cell_state": "OFF",
                    "is_pinned": "true",
                    "lock_version": "1",
                },
                headers={"Accept": "application/json"},
            )
            assert resp.status_code == 200
            payload = resp.json()
            assert payload["status"] == "ok"
            assert payload["slot_label"] == "OFF"
            assert payload["is_pinned"] is True
            assert payload["lock_version"] >= 2

    engine.dispose()
