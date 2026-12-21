import os
import unittest
from unittest.mock import patch

from fastapi import FastAPI
from fastapi.testclient import TestClient
from sqlalchemy.pool import StaticPool
from sqlmodel import Session, SQLModel, create_engine, select

import routers.parent_portal as parent_portal_module
import routers.parent_push as parent_push_module
from auth import MOCK_PARENT_ACCOUNT_COOKIE
from models import (
    ParentAccount,
    ParentPushPreference,
    ParentPushSubscription,
    ParentPushSubscriptionStatus,
)
from testing_helpers import configure_test_environment


class ParentPushApiTests(unittest.TestCase):
    def setUp(self):
        configure_test_environment()
        self.engine = create_engine(
            "sqlite://",
            connect_args={"check_same_thread": False},
            poolclass=StaticPool,
        )
        SQLModel.metadata.create_all(self.engine)

        app = FastAPI()
        app.include_router(parent_portal_module.router)
        app.include_router(parent_portal_module.mock_login_router)
        app.include_router(parent_push_module.router)
        app.include_router(parent_push_module.settings_router)

        def override_get_session():
            with Session(self.engine) as session:
                yield session

        app.dependency_overrides[parent_portal_module.get_session] = (
            override_get_session
        )
        app.dependency_overrides[parent_push_module.get_session] = override_get_session
        self.client = TestClient(app)

        with Session(self.engine) as session:
            first = ParentAccount(
                display_name="保護者A",
                email="parent-a@example.com",
            )
            second = ParentAccount(
                display_name="保護者B",
                email="parent-b@example.com",
            )
            session.add(first)
            session.add(second)
            session.commit()
            session.refresh(first)
            session.refresh(second)
            self.first_parent_id = first.id
            self.second_parent_id = second.id

        self.endpoint = "https://push.example.test/subscriptions/device-a"

    def _login(self, parent_account_id: int) -> None:
        response = self.client.post(
            "/parent-portal/login",
            data={"parent_account_id": parent_account_id},
            follow_redirects=False,
        )
        self.assertEqual(response.status_code, 303)

    def _subscription_payload(self, **overrides):
        payload = {
            "endpoint": self.endpoint,
            "keys": {"p256dh": "p256dh-key", "auth": "auth-key"},
            "device_label": "保護者スマートフォン",
        }
        payload.update(overrides)
        return payload

    def test_registration_requires_parent_authentication(self):
        response = self.client.post(
            "/parent-portal/push/subscriptions",
            json=self._subscription_payload(),
        )

        self.assertEqual(response.status_code, 401)

    def test_registration_persists_without_returning_endpoint_or_keys(self):
        self._login(self.first_parent_id)

        response = self.client.post(
            "/parent-portal/push/subscriptions",
            json=self._subscription_payload(),
        )

        self.assertEqual(response.status_code, 200)
        body = response.json()
        self.assertEqual(body["status"], "active")
        self.assertEqual(body["device_label"], "保護者スマートフォン")
        self.assertNotIn("endpoint", body)
        self.assertNotIn("p256dh", body)
        self.assertNotIn("auth", body)
        self.assertIn("parent_push_device", self.client.cookies)

        with Session(self.engine) as session:
            subscription = session.exec(select(ParentPushSubscription)).one()
            self.assertEqual(subscription.parent_account_id, self.first_parent_id)
            self.assertEqual(subscription.endpoint, self.endpoint)
            self.assertEqual(subscription.p256dh_key, "p256dh-key")
            self.assertEqual(subscription.auth_key, "auth-key")
            self.assertEqual(subscription.environment, "development")

    def test_reregistering_same_endpoint_is_idempotent(self):
        self._login(self.first_parent_id)
        self.client.post(
            "/parent-portal/push/subscriptions",
            json=self._subscription_payload(),
        )

        response = self.client.post(
            "/parent-portal/push/subscriptions",
            json=self._subscription_payload(
                keys={"p256dh": "new-p256dh", "auth": "new-auth"}
            ),
        )

        self.assertEqual(response.status_code, 200)
        with Session(self.engine) as session:
            subscriptions = session.exec(select(ParentPushSubscription)).all()
            self.assertEqual(len(subscriptions), 1)
            self.assertEqual(subscriptions[0].p256dh_key, "new-p256dh")
            self.assertEqual(subscriptions[0].auth_key, "new-auth")

    def test_development_registration_can_explicitly_mark_test_device(self):
        self._login(self.first_parent_id)

        response = self.client.post(
            "/parent-portal/push/subscriptions",
            json=self._subscription_payload(is_test_device=True),
        )

        self.assertEqual(response.status_code, 200)
        with Session(self.engine) as session:
            subscription = session.exec(select(ParentPushSubscription)).one()
            self.assertTrue(subscription.is_test_device)

    def test_production_registration_is_blocked_when_push_is_disabled(self):
        self._login(self.first_parent_id)
        with patch.dict(os.environ, {"HOIKUICT_ENV": "production"}):
            response = self.client.post(
                "/parent-portal/push/subscriptions",
                json=self._subscription_payload(is_test_device=True),
            )

        self.assertEqual(response.status_code, 503)
        with Session(self.engine) as session:
            self.assertIsNone(session.exec(select(ParentPushSubscription)).first())

    def test_endpoint_cannot_be_claimed_by_another_parent(self):
        self._login(self.first_parent_id)
        self.client.post(
            "/parent-portal/push/subscriptions",
            json=self._subscription_payload(),
        )
        self.client.cookies.clear()
        self._login(self.second_parent_id)

        response = self.client.post(
            "/parent-portal/push/subscriptions",
            json=self._subscription_payload(),
        )

        self.assertEqual(response.status_code, 409)
        with Session(self.engine) as session:
            subscription = session.exec(select(ParentPushSubscription)).one()
            self.assertEqual(subscription.parent_account_id, self.first_parent_id)

    def test_preferences_default_without_creating_row_then_can_be_saved(self):
        self._login(self.first_parent_id)

        response = self.client.get("/parent-portal/push/preferences")

        self.assertEqual(
            response.json(),
            {
                "push_enabled": True,
                "attendance_confirmation_enabled": True,
                "notice_published_enabled": True,
                "survey_published_enabled": True,
                "fever_notification_enabled": True,
                "email_enabled": False,
            },
        )
        with Session(self.engine) as session:
            self.assertEqual(session.exec(select(ParentPushPreference)).all(), [])

        response = self.client.post(
            "/parent-portal/push/preferences",
            json={
                "push_enabled": False,
                "attendance_confirmation_enabled": True,
            },
        )

        self.assertEqual(response.status_code, 200)
        self.assertFalse(response.json()["push_enabled"])
        with Session(self.engine) as session:
            preference = session.exec(select(ParentPushPreference)).one()
            self.assertEqual(preference.parent_account_id, self.first_parent_id)
            self.assertFalse(preference.push_enabled)

    def test_current_subscription_can_be_revoked(self):
        self._login(self.first_parent_id)
        self.client.post(
            "/parent-portal/push/subscriptions",
            json=self._subscription_payload(),
        )

        response = self.client.request(
            "DELETE",
            "/parent-portal/push/subscriptions/current",
            json={"endpoint": self.endpoint},
        )

        self.assertEqual(response.status_code, 200)
        self.assertEqual(response.json(), {"status": "revoked"})
        self.assertNotIn("parent_push_device", self.client.cookies)
        with Session(self.engine) as session:
            subscription = session.exec(select(ParentPushSubscription)).one()
            self.assertEqual(subscription.status, ParentPushSubscriptionStatus.revoked)
            self.assertEqual(subscription.disabled_reason, "parent_unsubscribed")

    def test_endpoint_must_use_https(self):
        self._login(self.first_parent_id)

        response = self.client.post(
            "/parent-portal/push/subscriptions",
            json=self._subscription_payload(endpoint="http://push.example.test/device"),
        )

        self.assertEqual(response.status_code, 422)

    def test_explicit_logout_revokes_only_this_browser_subscription(self):
        self._login(self.first_parent_id)
        registration = self.client.post(
            "/parent-portal/push/subscriptions",
            json=self._subscription_payload(),
        )
        current_subscription_id = registration.json()["id"]
        with Session(self.engine) as session:
            other_device = ParentPushSubscription(
                parent_account_id=self.first_parent_id,
                endpoint="https://push.example.test/subscriptions/device-b",
                endpoint_hash=parent_push_module.endpoint_hash(
                    "https://push.example.test/subscriptions/device-b"
                ),
                p256dh_key="other-p256dh",
                auth_key="other-auth",
                environment="development",
            )
            session.add(other_device)
            session.commit()
            session.refresh(other_device)
            other_subscription_id = other_device.id

        response = self.client.post(
            "/parent-portal/logout",
            follow_redirects=False,
        )

        self.assertEqual(response.status_code, 303)
        self.assertNotIn(MOCK_PARENT_ACCOUNT_COOKIE, self.client.cookies)
        self.assertNotIn("parent_push_device", self.client.cookies)
        with Session(self.engine) as session:
            current = session.get(ParentPushSubscription, current_subscription_id)
            other = session.get(ParentPushSubscription, other_subscription_id)
            self.assertEqual(current.status, ParentPushSubscriptionStatus.revoked)
            self.assertEqual(current.disabled_reason, "explicit_logout")
            self.assertEqual(other.status, ParentPushSubscriptionStatus.active)

    def test_session_expiry_does_not_revoke_subscription(self):
        self._login(self.first_parent_id)
        registration = self.client.post(
            "/parent-portal/push/subscriptions",
            json=self._subscription_payload(),
        )
        subscription_id = registration.json()["id"]

        self.client.cookies.delete(MOCK_PARENT_ACCOUNT_COOKIE)
        response = self.client.get("/parent-portal/push/preferences")

        self.assertEqual(response.status_code, 401)
        with Session(self.engine) as session:
            subscription = session.get(ParentPushSubscription, subscription_id)
            self.assertEqual(subscription.status, ParentPushSubscriptionStatus.active)
            self.assertIsNone(subscription.disabled_at)

    def test_push_settings_requires_authentication(self):
        response = self.client.get("/parent-portal/push-settings")

        self.assertEqual(response.status_code, 401)

    def test_push_settings_does_not_request_permission_on_page_load(self):
        self._login(self.first_parent_id)
        with patch.dict(os.environ, {"HOIKUICT_PUSH_VAPID_PUBLIC_KEY": ""}):
            response = self.client.get("/parent-portal/push-settings")

        self.assertEqual(response.status_code, 200)
        self.assertIn("この端末で通知を受け取る", response.text)
        self.assertIn("園側の通知設定は準備中", response.text)
        self.assertIn("enableButton.addEventListener('click'", response.text)

    def test_push_settings_shows_saved_values_and_registered_device_count(self):
        self._login(self.first_parent_id)
        self.client.post(
            "/parent-portal/push/preferences",
            json={
                "push_enabled": False,
                "attendance_confirmation_enabled": True,
            },
        )
        self.client.post(
            "/parent-portal/push/subscriptions",
            json=self._subscription_payload(device_label="確認用スマートフォン"),
        )

        response = self.client.get("/parent-portal/push-settings")

        self.assertEqual(response.status_code, 200)
        self.assertIn("確認用スマートフォン", response.text)
        self.assertIn('id="registered-device-count">1台</strong>', response.text)
        checkbox_start = response.text.index('id="push-enabled"')
        checkbox_end = response.text.index(">", checkbox_start)
        self.assertNotIn("checked", response.text[checkbox_start:checkbox_end])

    def test_public_key_is_available_only_to_authenticated_parent(self):
        self._login(self.first_parent_id)
        with patch.dict(
            os.environ,
            {"HOIKUICT_PUSH_VAPID_PUBLIC_KEY": "test-public-key"},
        ):
            response = self.client.get("/parent-portal/push/public-key")

        self.assertEqual(
            response.json(),
            {"available": True, "public_key": "test-public-key"},
        )
        self.client.cookies.clear()
        self.assertEqual(
            self.client.get("/parent-portal/push/public-key").status_code,
            401,
        )

    def test_manifest_and_service_worker_are_served_with_expected_scope(self):
        manifest = self.client.get("/parent-portal/manifest.webmanifest")
        worker = self.client.get("/parent-portal/push-service-worker.js")

        self.assertEqual(manifest.status_code, 200)
        self.assertEqual(manifest.json()["scope"], "/parent-portal/")
        self.assertEqual(worker.status_code, 200)
        self.assertEqual(
            worker.headers["service-worker-allowed"],
            "/parent-portal/",
        )
        self.assertIn("safeActionUrl", worker.text)
        self.assertIn("postReceipt(receiptData, 'shown')", worker.text)
        self.assertIn("new URL(actionUrl, self.location.origin).href", worker.text)
        self.assertIn("clients.openWindow(absoluteUrl)", worker.text)
        self.assertIn("self.skipWaiting()", worker.text)

    def test_push_allowed_respects_fever_and_other_preferences(self):
        """発熱通知等の個別ミュート設定が _push_allowed で正しく判定されること。"""
        from models import ParentAccount, ParentNotificationKind, ParentPushPreference
        from parent_push_service import _push_allowed

        with Session(self.engine) as session:
            parent_account = session.get(ParentAccount, self.first_parent_id)

        pref = ParentPushPreference(
            parent_account_id=self.first_parent_id,
            push_enabled=True,
            fever_notification_enabled=False,
            notice_published_enabled=False,
            survey_published_enabled=False,
            attendance_confirmation_enabled=True,
        )

        self.assertFalse(
            _push_allowed(
                parent_account, pref, ParentNotificationKind.fever_notification
            )
        )
        self.assertFalse(
            _push_allowed(parent_account, pref, ParentNotificationKind.notice_published)
        )
        self.assertFalse(
            _push_allowed(parent_account, pref, ParentNotificationKind.survey_published)
        )
        self.assertTrue(
            _push_allowed(
                parent_account,
                pref,
                ParentNotificationKind.attendance_confirmation_request,
            )
        )

        # 設定がTrueの場合は許可されること
        pref_allowed = ParentPushPreference(
            parent_account_id=self.first_parent_id,
            push_enabled=True,
            fever_notification_enabled=True,
            notice_published_enabled=True,
            survey_published_enabled=True,
            attendance_confirmation_enabled=True,
        )
        self.assertTrue(
            _push_allowed(
                parent_account, pref_allowed, ParentNotificationKind.fever_notification
            )
        )
        self.assertTrue(
            _push_allowed(
                parent_account, pref_allowed, ParentNotificationKind.notice_published
            )
        )
        self.assertTrue(
            _push_allowed(
                parent_account, pref_allowed, ParentNotificationKind.survey_published
            )
        )


if __name__ == "__main__":
    unittest.main()
