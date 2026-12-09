import unittest

from fastapi import FastAPI
from fastapi.testclient import TestClient
from sqlalchemy.pool import StaticPool
from sqlmodel import SQLModel, Session, create_engine

import child_records.models  # noqa: F401
from auth import Role
from models import User
import routers.staff_portal as portal_module
from testing_helpers import authenticate_mock_staff, configure_test_environment


class PortalTilePinsTests(unittest.TestCase):
    def setUp(self):
        configure_test_environment()
        self.engine = create_engine(
            "sqlite://",
            connect_args={"check_same_thread": False},
            poolclass=StaticPool,
        )
        SQLModel.metadata.create_all(self.engine)
        self.app = FastAPI()
        self.app.include_router(portal_module.router)

        def override_get_session():
            with Session(self.engine) as session:
                yield session

        self.app.dependency_overrides[portal_module.get_session] = override_get_session
        self.client = TestClient(self.app)

    def tearDown(self):
        self.client.close()
        self.engine.dispose()

    def _login_admin(self, session):
        user = User(
            email="admin@example.com",
            staff_role="admin",
            display_name="園長",
            timezone="Asia/Tokyo",
            locale="ja-JP",
            is_active=True,
        )
        session.add(user)
        session.commit()
        session.refresh(user)
        authenticate_mock_staff(
            self.client,
            role=Role.ADMIN,
            user_id=user.id,
            name="園長",
        )
        return user

    def test_each_tile_has_pin_button(self):
        with Session(self.engine) as session:
            self._login_admin(session)
        response = self.client.get("/")
        self.assertEqual(response.status_code, 200)
        html = response.text
        # 各ダッシュボードタイルにピンボタン（data-pin-toggle）が存在する
        self.assertIn('data-pin-toggle="true"', html)
        self.assertIn('aria-label="出欠確認をピン留め"', html)
        self.assertIn('aria-label="登降園管理をピン留め"', html)
        # ピンボタンが複数存在する（15タイル分）
        self.assertGreaterEqual(html.count('data-pin-toggle="true"'), 10)


if __name__ == "__main__":
    unittest.main()
