import unittest
from uuid import uuid4

from fastapi import FastAPI
from fastapi.testclient import TestClient
from sqlalchemy.pool import StaticPool
from sqlmodel import SQLModel, Session, create_engine

import child_records.models  # noqa: F401
from auth import Role
from models import User
from plan_docs.auth_adapter import DEFAULT_NURSERY_REF
from plan_docs.db_models import PlanReviewNotificationRow
import routers.staff_portal as portal_module
from testing_helpers import authenticate_mock_staff, configure_test_environment
from time_utils import utc_now


class PortalTileBadgesTests(unittest.TestCase):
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

    def test_badge_element_not_shown_when_zero(self):
        with Session(self.engine) as session:
            self._login_admin(session)
        response = self.client.get("/")
        self.assertEqual(response.status_code, 200)
        html = response.text
        # 未読件数が0のとき、バッジの rose-600 要素が出ない
        self.assertNotIn("bg-rose-600", html)
        self.assertNotIn('aria-label="未読', html)

    def test_badge_element_shown_for_notices(self):
        with Session(self.engine) as session:
            user = self._login_admin(session)
            notification = PlanReviewNotificationRow(
                document_id=str(uuid4()),
                review_revision_id=str(uuid4()),
                document_title="テスト文書",
                notification_kind="review_outcome",
                decision_status=None,
                recipient_user_id=user.id,
                read_at=None,
                created_at=utc_now(),
                nursery_ref=DEFAULT_NURSERY_REF,
                requested_by_ref=str(uuid4()),
                requested_by_name="テスト申請者",
            )
            session.add(notification)
            session.commit()
        response = self.client.get("/")
        self.assertEqual(response.status_code, 200)
        html = response.text
        self.assertIn('aria-label="未読', html)
        self.assertIn("bg-rose-600", html)
