from __future__ import annotations

import pytest
from fastapi import Depends, FastAPI
from fastapi.testclient import TestClient
from sqlalchemy.pool import StaticPool
from sqlmodel import Session, SQLModel, create_engine, select

import database
from auth import (
    Role,
    StaffUser,
    configure_auth_backends_from_environment,
    get_current_staff_user,
    reset_auth_backends,
)
from csrf import CsrfTokenMiddleware, verify_csrf
from models import Classroom, FacilitySettings, GuardianHoursSetting, User
from routers.settings import router as settings_router
from shift_schedule.db_models import ShiftFacilitySettings


@pytest.fixture
def wizard_app(monkeypatch):
    for name, value in {
        "HOIKUICT_ENV": "test",
        "HOIKUICT_STAFF_AUTH_MODE": "local_password",
        "HOIKUICT_PARENT_AUTH_MODE": "local_password",
        "HOIKUICT_COOKIE_SECURE": "0",
        "HOIKUICT_ENABLE_MOCK_AUTH": "0",
        "HOIKUICT_CSRF_ENFORCE": "0",
        "HOIKUICT_LOGIN_THROTTLE_HMAC_KEY": "w" * 40,
    }.items():
        monkeypatch.setenv(name, value)
    configure_auth_backends_from_environment()
    engine = create_engine(
        "sqlite://",
        connect_args={"check_same_thread": False},
        poolclass=StaticPool,
    )
    SQLModel.metadata.create_all(engine)
    monkeypatch.setattr(database, "engine", engine)

    with Session(engine) as session:
        admin = User(email="admin@example.com", display_name="園長", staff_role="admin")
        staff = User(
            email="staff@example.com", display_name="保育士", staff_role="can_edit"
        )
        session.add(admin)
        session.add(staff)
        session.commit()
        session.refresh(admin)
        session.refresh(staff)

        state = {
            "principal": StaffUser(
                role=Role.ADMIN, name=admin.display_name, user_id=admin.id
            ),
        }
        app = FastAPI(dependencies=[Depends(verify_csrf)])
        app.add_middleware(CsrfTokenMiddleware)
        app.include_router(settings_router)

        def db_session():
            yield session

        app.dependency_overrides[database.get_session] = db_session
        app.dependency_overrides[get_current_staff_user] = lambda: state["principal"]

        with TestClient(app) as client:
            yield client, session, state, admin, staff

    engine.dispose()
    reset_auth_backends()


def test_setup_wizard_renders_prebuilt_tailwind_and_slim_nav(wizard_app):
    client, _, state, _, staff = wizard_app

    for step in (1, 2, 3, 4):
        resp = client.get(f"/settings/setup-wizard?step={step}")
        assert resp.status_code == 200
        assert "/static/css/tailwind.built.css" in resp.text
        assert "/static/js/tailwindcss.js" not in resp.text
        assert "初期セットアップウィザード" in resp.text
        assert "行事・連絡・その他" in resp.text
        assert "/settings/setup-wizard" in resp.text

    # 非管理者はアクセス不可、かつ管理者専用メニューも非表示
    state["principal"] = StaffUser(
        role=Role.CAN_EDIT, name=staff.display_name, user_id=staff.id
    )
    forbidden = client.get("/settings/setup-wizard?step=1")
    assert forbidden.status_code == 403


def test_setup_wizard_end_to_end_steps(wizard_app):
    client, session, _, _, _ = wizard_app

    # Step 1: 施設基本設定・閉園時刻・シフト設定を一括更新
    r1 = client.post(
        "/settings/setup-wizard/facility",
        data={
            "capacity": "90",
            "day_open": "07:00",
            "day_close": "20:00",
            "final_pickup_time": "18:30",
            "supplementary_meal_time": "18:30",
            "staffing_standard_key": "tokyo",
        },
        follow_redirects=False,
    )
    assert r1.status_code == 303
    assert "step=2" in r1.headers["location"]

    fs = session.exec(select(FacilitySettings).where(FacilitySettings.id == 1)).first()
    gs = session.exec(
        select(GuardianHoursSetting).where(GuardianHoursSetting.id == 1)
    ).first()
    sf = session.exec(select(ShiftFacilitySettings)).first()
    assert fs is not None and fs.final_pickup_time == "18:30"
    assert gs is not None and str(gs.closing_time).startswith("20:00")
    assert sf is not None
    assert sf.capacity == 90
    assert sf.staffing_standard_key == "tokyo"

    # Step 2: 標準6クラス一括作成（べき等）
    r2 = client.post(
        "/settings/setup-wizard/classrooms",
        data={"action": "preset"},
        follow_redirects=False,
    )
    assert r2.status_code == 303
    assert len(session.exec(select(Classroom)).all()) == 6

    r2_again = client.post(
        "/settings/setup-wizard/classrooms",
        data={"action": "preset"},
        follow_redirects=False,
    )
    assert r2_again.status_code == 303
    assert len(session.exec(select(Classroom)).all()) == 6

    # Step 3: 職員最小登録
    r3 = client.post(
        "/settings/setup-wizard/staff",
        data={
            "display_name": "新規 保育士",
            "email": "new-hoikushi@example.com",
            "staff_role": "can_edit",
        },
        follow_redirects=False,
    )
    assert r3.status_code == 303
    created_user = session.exec(
        select(User).where(User.email == "new-hoikushi@example.com")
    ).first()
    assert created_user is not None
    assert created_user.display_name == "新規 保育士"
    assert created_user.staff_role == "can_edit"
