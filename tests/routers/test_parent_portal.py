import tempfile
import unittest
from datetime import date, timedelta
from pathlib import Path
from unittest.mock import patch

from fastapi import FastAPI
from fastapi.testclient import TestClient
from sqlalchemy.pool import StaticPool
from sqlmodel import Session, SQLModel, create_engine, select

import auth as auth_module
import notice_content
import routers.daily_contacts as daily_contacts_module
import routers.notices as notices_module
import routers.parent_accounts as parent_accounts_module
import routers.parent_auth as parent_auth_module
import routers.parent_portal as parent_portal_module
from auth import Role, StaffUser
from models import (
    AttendanceAlarmHistory,
    AttendanceAlarmState,
    AuthSession,
    Child,
    ChildStatus,
    Classroom,
    DailyContactEntry,
    DailyContactReply,
    DailyContactReplyStatus,
    Family,
    Notice,
    NoticeAttachment,
    NoticePriority,
    NoticeRead,
    NoticeStatus,
    NoticeTarget,
    NoticeTargetType,
    ParentAccount,
    ParentAccountStatus,
    ParentChildLink,
    ParentChildLinkAudit,
    ParentContactType,
    ParentCredentialProvisioningAudit,
    ParentMailDelivery,
    ParentNotification,
    ParentNotificationKind,
    ParentRegistrationRequest,
    PasswordCredential,
    ProfileChangeNotification,
    Survey,
    SurveyAnswer,
    SurveyStatus,
    SurveyTarget,
    SurveyTargetType,
    User,
)
from testing_helpers import configure_test_environment
from time_utils import utc_now


class ParentPortalTests(unittest.TestCase):
    def setUp(self):
        configure_test_environment()
        auth_module.configure_auth_backends_from_environment()
        self.engine = create_engine(
            "sqlite://",
            connect_args={"check_same_thread": False},
            poolclass=StaticPool,
        )
        SQLModel.metadata.create_all(self.engine)

        self.app = FastAPI()
        self.app.include_router(parent_portal_module.router)
        self.app.include_router(parent_portal_module.mock_login_router)
        self.app.include_router(parent_accounts_module.router)
        self.app.include_router(parent_auth_module.router)
        self.app.include_router(notices_module.router)
        self.app.include_router(daily_contacts_module.router)

        def override_get_session():
            with Session(self.engine) as session:
                yield session

        self.app.dependency_overrides[parent_portal_module.get_session] = (
            override_get_session
        )
        self.app.dependency_overrides[parent_accounts_module.get_session] = (
            override_get_session
        )
        self.app.dependency_overrides[parent_auth_module.get_session] = (
            override_get_session
        )
        self.app.dependency_overrides[notices_module.get_session] = override_get_session
        self.app.dependency_overrides[daily_contacts_module.get_session] = (
            override_get_session
        )
        self.app.dependency_overrides[parent_accounts_module.get_current_staff_user] = (
            lambda: StaffUser(
                role=Role.CAN_EDIT,
                name="台帳担当",
                can_manage_child_records=True,
            )
        )
        self.app.dependency_overrides[parent_auth_module.require_local_parent_auth] = (
            lambda: None
        )

        self.client = TestClient(self.app)

        with Session(self.engine) as session:
            classroom_a = Classroom(name="ひよこ組", display_order=1)
            classroom_b = Classroom(name="うさぎ組", display_order=2)
            session.add(classroom_a)
            session.add(classroom_b)
            session.flush()

            family_main = Family(
                family_name="田中家",
                home_address="東京都港区1-1-1",
                home_phone="03-1111-1111",
            )
            family_single = Family(
                family_name="佐藤家",
                home_address="東京都新宿区2-2-2",
                home_phone="03-2222-2222",
            )
            session.add(family_main)
            session.add(family_single)
            session.flush()

            child_main_1 = Child(
                last_name="田中",
                first_name="さくら",
                last_name_kana="タナカ",
                first_name_kana="サクラ",
                birth_date=date(2021, 5, 5),
                enrollment_date=date(2024, 4, 1),
                status=ChildStatus.enrolled,
                classroom_id=classroom_a.id,
                family_id=family_main.id,
            )
            child_main_2 = Child(
                last_name="田中",
                first_name="はると",
                last_name_kana="タナカ",
                first_name_kana="ハルト",
                birth_date=date(2020, 6, 6),
                enrollment_date=date(2023, 4, 1),
                status=ChildStatus.enrolled,
                classroom_id=classroom_b.id,
                family_id=family_main.id,
            )
            child_single = Child(
                last_name="佐藤",
                first_name="みお",
                last_name_kana="サトウ",
                first_name_kana="ミオ",
                birth_date=date(2021, 7, 7),
                enrollment_date=date(2024, 4, 1),
                status=ChildStatus.enrolled,
                classroom_id=classroom_b.id,
                family_id=family_single.id,
            )
            session.add(child_main_1)
            session.add(child_main_2)
            session.add(child_single)
            session.flush()
            self.child_id = child_main_1.id
            self.second_child_id = child_main_2.id
            self.other_child_id = child_single.id
            self.main_family_id = family_main.id

            parent_main = ParentAccount(
                display_name="田中 花",
                email="tanaka@example.com",
                phone="090-0000-0001",
                home_address="東京都港区1-1-1",
                workplace="サンプル会社",
                workplace_address="東京都港区3-3-3",
                status=ParentAccountStatus.active,
                family_id=family_main.id,
                invited_at=utc_now(),
            )
            parent_single = ParentAccount(
                display_name="佐藤 美穂",
                email="sato@example.com",
                phone="090-0000-0002",
                home_address="東京都新宿区2-2-2",
                workplace="グリーン商事",
                workplace_address="東京都新宿区4-4-4",
                status=ParentAccountStatus.active,
                family_id=family_single.id,
                invited_at=utc_now(),
            )
            session.add(parent_main)
            session.add(parent_single)
            session.flush()
            self.parent_account_id = parent_main.id
            self.single_parent_account_id = parent_single.id

            public_notice = Notice(
                title="遠足のお知らせ",
                body="全家庭向けのお知らせです。",
                priority=NoticePriority.normal,
                status=NoticeStatus.published,
                publish_start_at=utc_now() - timedelta(hours=1),
            )
            hidden_notice = Notice(
                title="限定連絡",
                body="対象児童向けのみです。",
                priority=NoticePriority.high,
                status=NoticeStatus.published,
                publish_start_at=utc_now() - timedelta(hours=1),
            )
            session.add(public_notice)
            session.add(hidden_notice)
            session.flush()
            self.public_notice_id = public_notice.id

            session.add(
                NoticeTarget(
                    notice_id=public_notice.id, target_type=NoticeTargetType.all
                )
            )
            session.add(
                NoticeTarget(
                    notice_id=hidden_notice.id,
                    target_type=NoticeTargetType.child,
                    target_value=str(child_single.id),
                )
            )
            session.commit()

    def tearDown(self):
        self.client.close()
        self.engine.dispose()

    def _login_parent(self, account_id: int):
        response = self.client.post(
            "/parent-portal/login",
            data={"parent_account_id": account_id},
            follow_redirects=False,
        )
        self.assertEqual(response.status_code, 303)

    def test_parent_can_log_in_and_see_linked_family_children(self):
        self._login_parent(self.parent_account_id)

        response = self.client.get("/parent-portal/")

        self.assertEqual(response.status_code, 200)
        self.assertIn("田中 さくら", response.text)
        self.assertIn("田中 はると", response.text)
        self.assertIn("遠足のお知らせ", response.text)
        self.assertNotIn("限定連絡", response.text)
        self.assertNotIn('href="/"', response.text)
        self.assertIn('href="/parent-portal/attention"', response.text)

    def test_parent_attention_requires_login_and_handles_no_remaining_items(self):
        response = self.client.get("/parent-portal/attention", follow_redirects=False)
        self.assertEqual(response.status_code, 303)
        self.assertEqual(
            response.headers["location"],
            "/parent-portal/login?redirect=/parent-portal/attention",
        )

        self._login_parent(self.parent_account_id)
        self.client.get(f"/parent-portal/notices/{self.public_notice_id}")
        response = self.client.get("/parent-portal/attention")
        self.assertEqual(response.status_code, 200)
        self.assertEqual(response.context["updates"], [])
        self.assertIn("未読・未回答はありません。", response.text)
        self.assertNotIn('href="/"', response.text)
        self.assertEqual(
            self.client.get("/parent-portal/").context["unread_notice_count"], 0
        )

    def test_parent_attention_matches_count_and_only_lists_accessible_pending_items(
        self,
    ):
        with Session(self.engine) as session:
            session.add(
                NoticeRead(
                    notice_id=self.public_notice_id,
                    parent_account_id=self.parent_account_id,
                )
            )
            for index in range(6):
                session.add(
                    Notice(
                        title=f"未読のテスト連絡{index}",
                        body="確認用の連絡です。",
                        status=NoticeStatus.published,
                        publish_start_at=utc_now() - timedelta(hours=1),
                    )
                )
            notification = ParentNotification(
                parent_account_id=self.parent_account_id,
                child_id=self.child_id,
                kind=ParentNotificationKind.attendance_confirmation_request,
                title="未読の出欠確認",
                body="確認用の通知です。",
                source_type="test-attention",
                source_id="unread",
            )
            session.add(notification)
            session.add(
                ParentNotification(
                    parent_account_id=self.parent_account_id,
                    kind=ParentNotificationKind.attendance_confirmation_request,
                    title="既読の出欠確認",
                    body="既に確認済みです。",
                    is_read=True,
                    source_type="test-attention",
                    source_id="read",
                )
            )
            session.add(
                ParentNotification(
                    parent_account_id=self.single_parent_account_id,
                    kind=ParentNotificationKind.attendance_confirmation_request,
                    title="別家庭の出欠確認",
                    body="別の家庭向けです。",
                    source_type="test-attention",
                    source_id="other-family",
                )
            )
            surveys = [
                Survey(title="未回答のテストアンケート", status=SurveyStatus.published),
                Survey(
                    title="回答済みのテストアンケート", status=SurveyStatus.published
                ),
                Survey(title="別家庭のテストアンケート", status=SurveyStatus.published),
                Survey(title="未公開のテストアンケート", status=SurveyStatus.draft),
            ]
            session.add_all(surveys)
            session.flush()
            for index, survey in enumerate(surveys):
                session.add(
                    SurveyTarget(
                        survey_id=survey.id,
                        target_type=SurveyTargetType.child
                        if index == 2
                        else SurveyTargetType.all,
                        target_value=str(self.other_child_id) if index == 2 else None,
                    )
                )
            session.add(
                SurveyAnswer(survey_id=surveys[1].id, family_id=self.main_family_id)
            )
            session.commit()
            notification_id = notification.id
            unanswered_survey_id = surveys[0].id

        self._login_parent(self.parent_account_id)
        home = self.client.get("/parent-portal/")
        response = self.client.get("/parent-portal/attention")
        self.assertEqual(response.status_code, 200)
        self.assertEqual(home.context["unread_notice_count"], 8)
        self.assertEqual(len(home.context["latest_updates"]), 5)
        self.assertEqual(len(response.context["updates"]), 8)
        for index in range(6):
            self.assertIn(f"未読のテスト連絡{index}", response.text)
        self.assertIn(
            f'href="/parent-portal/notifications/{notification_id}"', response.text
        )
        self.assertIn(
            f'href="/parent-portal/surveys/{unanswered_survey_id}"', response.text
        )
        for excluded_title in (
            "遠足のお知らせ",
            "限定連絡",
            "既読の出欠確認",
            "別家庭の出欠確認",
            "回答済みのテストアンケート",
            "別家庭のテストアンケート",
            "未公開のテストアンケート",
        ):
            self.assertNotIn(excluded_title, response.text)
        with Session(self.engine) as session:
            self.assertEqual(len(session.exec(select(NoticeRead)).all()), 1)
            self.assertFalse(session.get(ParentNotification, notification_id).is_read)

        detail = self.client.get(f"/parent-portal/notifications/{notification_id}")
        self.assertEqual(detail.status_code, 200)
        self.assertNotIn('href="/"', detail.text)
        self.assertNotIn(
            "未読の出欠確認", self.client.get("/parent-portal/attention").text
        )
        self.assertEqual(
            self.client.get("/parent-portal/").context["unread_notice_count"], 7
        )

    def test_parent_can_read_attendance_confirmation_notification(self):
        with Session(self.engine) as session:
            notification = ParentNotification(
                parent_account_id=self.parent_account_id,
                child_id=self.child_id,
                kind=ParentNotificationKind.attendance_confirmation_request,
                title="本日の出欠確認のお願い",
                body="本日の連絡をいただいておりません。出席か欠席かお知らせください。",
                action_url=f"/parent-portal/children/{self.child_id}/contact?date=2026-07-26",
                target_date=date(2026, 7, 26),
                source_type="attendance_verification_history",
                source_id="test-history-1",
                created_by_name="主任",
            )
            session.add(notification)
            session.commit()
            session.refresh(notification)
            notification_id = notification.id

        unauthenticated_response = self.client.get(
            f"/parent-portal/notifications/{notification_id}",
            follow_redirects=False,
        )
        self.assertEqual(unauthenticated_response.status_code, 303)
        self.assertEqual(
            unauthenticated_response.headers["location"],
            f"/parent-portal/login?redirect=/parent-portal/notifications/{notification_id}",
        )

        self._login_parent(self.parent_account_id)
        home_response = self.client.get("/parent-portal/")
        list_response = self.client.get("/parent-portal/notices")
        detail_response = self.client.get(
            f"/parent-portal/notifications/{notification_id}"
        )

        self.assertIn("本日の出欠確認のお願い", home_response.text)
        self.assertIn(
            "本日の連絡をいただいておりません。出席か欠席かお知らせください。",
            home_response.text,
        )
        self.assertIn("出欠確認", list_response.text)
        self.assertIn("出席・欠席を連絡する", detail_response.text)
        with Session(self.engine) as session:
            saved = session.get(ParentNotification, notification_id)
            self.assertTrue(saved.is_read)
            self.assertIsNotNone(saved.read_at)

    def test_parent_can_submit_present_contact_and_staff_can_review_it(self):
        self._login_parent(self.parent_account_id)
        today = date.today().isoformat()

        response = self.client.post(
            f"/parent-portal/children/{self.child_id}/contact",
            data={
                "date": today,
                "contact_type": ParentContactType.present.value,
                "temperature": "36.8",
                "sleep_notes": "21:00-6:15",
                "breakfast_status": "完食",
                "bowel_movement_status": "あり",
                "mood": "良好",
                "cough": "なし",
                "runny_nose": "なし",
                "medication": "なし",
                "condition_note": "少し眠そうです。",
                "contact_note": "本日は16:30に迎えます。",
            },
            follow_redirects=False,
        )
        self.assertEqual(response.status_code, 303)
        self.assertEqual(
            response.headers["location"],
            f"/parent-portal/?date={today}&notice=saved",
        )

        with Session(self.engine) as session:
            entry = session.exec(
                select(DailyContactEntry).where(
                    DailyContactEntry.child_id == self.child_id
                )
            ).first()
        self.assertIsNotNone(entry)
        self.assertEqual(entry.contact_type, ParentContactType.present)
        self.assertEqual(entry.contact_note, "本日は16:30に迎えます。")

        home_response = self.client.get(response.headers["location"])
        self.assertEqual(home_response.status_code, 200)
        self.assertIn("日次連絡を保存しました。", home_response.text)

        history_response = self.client.get("/parent-portal/history")
        self.assertEqual(history_response.status_code, 200)
        self.assertIn("出席", history_response.text)
        self.assertIn("本日は16:30に迎えます。", history_response.text)

        staff_list_response = self.client.get(f"/daily-contacts/?date={today}")
        self.assertEqual(staff_list_response.status_code, 200)
        self.assertIn("提出済み", staff_list_response.text)
        self.assertIn("出席", staff_list_response.text)
        self.assertIn("田中 花", staff_list_response.text)

        detail_response = self.client.get(
            f"/daily-contacts/{self.child_id}?date={today}"
        )
        self.assertEqual(detail_response.status_code, 200)
        self.assertIn("本日は16:30に迎えます。", detail_response.text)

    def test_present_contact_rejects_high_temperature_and_preserves_form(self):
        self._login_parent(self.parent_account_id)
        today = date.today().isoformat()
        for temperature in (
            "37.5",
            "37.50",
            "38",
            "３７．５",
            "３７．５℃",
            "38.2度",
            "37.5 °C",
        ):
            for mode_data in (
                {"contact_type": "present"},
                {"attendance_mode": "present", "contact_type": "absent_sick"},
            ):
                with self.subTest(temperature=temperature, mode_data=mode_data):
                    response = self.client.post(
                        f"/parent-portal/children/{self.child_id}/contact",
                        data={
                            "date": today,
                            **mode_data,
                            "temperature": temperature,
                            "sleep_notes": "21:00-6:30",
                            "contact_note": "入力を保持してください。",
                        },
                        follow_redirects=False,
                    )
                    self.assertEqual(response.status_code, 200)
                    self.assertIn(
                        "体温が37.5℃以上のため、出席として送信できません。",
                        response.text,
                    )
                    self.assertEqual(
                        response.context["form_data"]["temperature"], temperature
                    )
                    self.assertEqual(
                        response.context["form_data"]["attendance_mode"], "present"
                    )
                    self.assertIn('value="21:00-6:30"', response.text)
                    self.assertIn("入力を保持してください。", response.text)
                    with Session(self.engine) as session:
                        self.assertEqual(
                            session.exec(select(DailyContactEntry)).all(), []
                        )
                        self.assertEqual(
                            session.exec(select(AttendanceAlarmState)).all(), []
                        )
                        self.assertEqual(
                            session.exec(select(AttendanceAlarmHistory)).all(), []
                        )

    def test_present_contact_accepts_below_limit_and_optional_temperature(self):
        self._login_parent(self.parent_account_id)
        for temperature in ("37.4", "３７．４℃", "36.8度", ""):
            with self.subTest(temperature=temperature):
                response = self.client.post(
                    f"/parent-portal/children/{self.child_id}/contact",
                    data={
                        "date": date.today().isoformat(),
                        "attendance_mode": "present",
                        "temperature": temperature,
                    },
                    follow_redirects=False,
                )
                self.assertEqual(response.status_code, 303)
                with Session(self.engine) as session:
                    entry = session.exec(select(DailyContactEntry)).one()
                    self.assertEqual(entry.contact_type, ParentContactType.present)
                    self.assertEqual(entry.temperature, temperature or None)

    def test_present_contact_cannot_bypass_limit_with_non_numeric_temperature(self):
        self._login_parent(self.parent_account_id)
        for temperature in ("37,5", "37.5abc", "NaN", "Infinity", "高熱", "3.8e1"):
            with self.subTest(temperature=temperature):
                response = self.client.post(
                    f"/parent-portal/children/{self.child_id}/contact",
                    data={
                        "date": date.today().isoformat(),
                        "attendance_mode": "present",
                        "temperature": temperature,
                    },
                    follow_redirects=False,
                )
                self.assertEqual(response.status_code, 200)
                self.assertIn(
                    "体温は「36.7」のような数値で入力してください。", response.text
                )
                self.assertEqual(
                    response.context["form_data"]["temperature"], temperature
                )
                with Session(self.engine) as session:
                    self.assertEqual(session.exec(select(DailyContactEntry)).all(), [])

    def test_rejected_temperature_does_not_change_existing_contact_or_alarm(self):
        self._login_parent(self.parent_account_id)
        path = f"/parent-portal/children/{self.child_id}/contact"
        day = date.today().isoformat()
        original = self.client.post(
            path,
            data={
                "date": day,
                "contact_type": "absent_sick",
                "absence_temperature": "38.1",
                "absence_symptoms": "発熱",
                "absence_note": "保存済みの連絡",
            },
            follow_redirects=False,
        )
        self.assertEqual(original.status_code, 303)
        with Session(self.engine) as session:
            before_entry = session.exec(select(DailyContactEntry)).one().model_dump()
            before_alarm = session.exec(select(AttendanceAlarmState)).one().model_dump()
            before_history = [
                item.model_dump()
                for item in session.exec(select(AttendanceAlarmHistory)).all()
            ]

        response = self.client.post(
            path,
            data={
                "date": day,
                "attendance_mode": "present",
                "temperature": "37.5",
                "contact_note": "拒否される変更",
            },
            follow_redirects=False,
        )
        self.assertEqual(response.status_code, 200)
        self.assertIn("出席として送信できません", response.text)
        self.assertEqual(
            response.context["form_data"]["contact_note"], "拒否される変更"
        )
        with Session(self.engine) as session:
            self.assertEqual(
                session.exec(select(DailyContactEntry)).one().model_dump(), before_entry
            )
            self.assertEqual(
                session.exec(select(AttendanceAlarmState)).one().model_dump(),
                before_alarm,
            )
            self.assertEqual(
                [
                    item.model_dump()
                    for item in session.exec(select(AttendanceAlarmHistory)).all()
                ],
                before_history,
            )

    def test_sick_absence_accepts_high_temperature_even_with_hidden_present_value(self):
        self._login_parent(self.parent_account_id)
        response = self.client.post(
            f"/parent-portal/children/{self.child_id}/contact",
            data={
                "date": date.today().isoformat(),
                "attendance_mode": "absent",
                "absence_reason": "absent_sick",
                "temperature": "38.2",
                "absence_temperature": "37.5",
                "absence_symptoms": "発熱",
            },
            follow_redirects=False,
        )
        self.assertEqual(response.status_code, 303)
        with Session(self.engine) as session:
            entry = session.exec(select(DailyContactEntry)).one()
            self.assertEqual(entry.contact_type, ParentContactType.absent_sick)
            self.assertEqual(entry.absence_temperature, "37.5")
            self.assertIsNone(entry.temperature)

    def test_staff_can_publish_daily_contact_reply_to_parent(self):
        self._login_parent(self.parent_account_id)
        target = date(2026, 7, 5)

        contact_response = self.client.post(
            f"/parent-portal/children/{self.child_id}/contact",
            data={
                "date": target.isoformat(),
                "attendance_mode": "present",
                "contact_type": ParentContactType.present.value,
                "temperature": "36.8",
                "mood": "良好",
                "breakfast_status": "完食",
            },
            follow_redirects=False,
        )
        self.assertEqual(contact_response.status_code, 303)

        draft_response = self.client.post(
            f"/daily-contacts/{self.child_id}/reply",
            data={
                "date": target.isoformat(),
                "reply_nap_time": "12:30-14:10",
                "action": "draft",
            },
            follow_redirects=False,
        )
        self.assertEqual(draft_response.status_code, 303)
        staff_list_with_draft = self.client.get(
            f"/daily-contacts/?date={target.isoformat()}"
        )
        self.assertEqual(staff_list_with_draft.status_code, 200)
        self.assertIn("未送信", staff_list_with_draft.text)
        self.assertIn("返信者: 台帳担当", staff_list_with_draft.text)
        self.assertNotIn("返信済み", staff_list_with_draft.text)

        parent_home_before_publish = self.client.get(
            f"/parent-portal/?date={target.isoformat()}"
        )
        self.assertEqual(parent_home_before_publish.status_code, 200)
        self.assertNotIn("園からの返信", parent_home_before_publish.text)
        self.assertNotIn("12:30-14:10", parent_home_before_publish.text)

        publish_response = self.client.post(
            f"/daily-contacts/{self.child_id}/reply",
            data={
                "date": target.isoformat(),
                "reply_nap_time": "12:30-14:10",
                "reply_temperature": "36.9",
                "reply_bowel_movement": "あり",
                "reply_appetite": "完食",
                "reply_message": "今日も元気に過ごしました。",
                "action": "publish",
            },
            follow_redirects=False,
        )
        self.assertEqual(publish_response.status_code, 303)

        staff_list_after_publish = self.client.get(
            f"/daily-contacts/?date={target.isoformat()}"
        )
        self.assertEqual(staff_list_after_publish.status_code, 200)
        self.assertIn("返信済み", staff_list_after_publish.text)
        self.assertIn("返信者: 台帳担当", staff_list_after_publish.text)

        staff_detail = self.client.get(
            f"/daily-contacts/{self.child_id}?date={target.isoformat()}"
        )
        self.assertEqual(staff_detail.status_code, 200)
        self.assertIn("公開済み", staff_detail.text)
        self.assertIn("担当: 台帳担当", staff_detail.text)
        self.assertIn("今日も元気に過ごしました。", staff_detail.text)

        parent_home = self.client.get(f"/parent-portal/?date={target.isoformat()}")
        self.assertEqual(parent_home.status_code, 200)
        self.assertIn("園からの返信", parent_home.text)
        self.assertIn("返信者: 台帳担当", parent_home.text)
        self.assertIn("お昼寝時間: 12:30-14:10", parent_home.text)
        self.assertIn("体温: 36.9", parent_home.text)
        self.assertIn("今日も元気に過ごしました。", parent_home.text)

        parent_contact_form = self.client.get(
            f"/parent-portal/children/{self.child_id}/contact?date={target.isoformat()}"
        )
        self.assertEqual(parent_contact_form.status_code, 200)
        self.assertIn("返信者: 台帳担当", parent_contact_form.text)
        self.assertIn("食欲: 完食", parent_contact_form.text)

        history_response = self.client.get("/parent-portal/history")
        self.assertEqual(history_response.status_code, 200)
        self.assertIn("返信者: 台帳担当", history_response.text)
        self.assertIn("排便: あり", history_response.text)

        with Session(self.engine) as session:
            reply = session.exec(
                select(DailyContactReply).where(
                    DailyContactReply.child_id == self.child_id
                )
            ).first()
        self.assertIsNotNone(reply)
        self.assertEqual(reply.status, DailyContactReplyStatus.published)
        self.assertEqual(reply.staff_name, "台帳担当")

    def test_recent_replies_include_other_dates_but_not_drafts_or_other_children(self):
        self._login_parent(self.parent_account_id)
        with Session(self.engine) as session:
            for child_id, day, status, message in (
                (
                    self.child_id,
                    date(2026, 8, 1),
                    DailyContactReplyStatus.published,
                    "過去日の公開返信",
                ),
                (
                    self.child_id,
                    date(2026, 8, 2),
                    DailyContactReplyStatus.draft,
                    "未公開の返信",
                ),
                (
                    self.other_child_id,
                    date(2026, 8, 1),
                    DailyContactReplyStatus.published,
                    "別家庭の返信",
                ),
            ):
                session.add(
                    DailyContactReply(
                        child_id=child_id,
                        target_date=day,
                        status=status,
                        message=message,
                        published_at=utc_now(),
                    )
                )
            session.commit()
        response = self.client.get("/parent-portal/?date=2026-09-16")
        self.assertEqual(len(response.context["recent_replies"]), 1)
        self.assertIn("園からの返信があります", response.text)
        self.assertIn(
            f"/children/{self.child_id}/contact?date=2026-08-01#daily-contact-reply",
            response.text,
        )
        self.assertNotIn("未公開の返信", response.text)
        self.assertNotIn("別家庭の返信", response.text)
        selected_day = self.client.get("/parent-portal/?date=2026-08-01")
        self.assertIn("返信あり</a>", selected_day.text)

    def test_sick_absence_rejects_unfinished_temperature_picker(self):
        self._login_parent(self.parent_account_id)
        response = self.client.post(
            f"/parent-portal/children/{self.child_id}/contact",
            data={
                "date": "2026-09-16",
                "attendance_mode": "absent",
                "absence_reason": "absent_sick",
                "absence_temperature": "38.",
                "absence_symptoms": "発熱",
            },
        )
        self.assertEqual(response.status_code, 200)
        self.assertIn("数値で入力してください", response.text)
        self.assertEqual(response.context["form_data"]["absence_temperature"], "38.")
        with Session(self.engine) as session:
            self.assertEqual(session.exec(select(DailyContactEntry)).all(), [])

    def test_daily_contact_list_can_sort_by_submission_status(self):
        target = date(2026, 7, 5)
        with Session(self.engine) as session:
            session.add(
                DailyContactEntry(
                    child_id=self.second_child_id,
                    parent_account_id=self.parent_account_id,
                    target_date=target,
                    contact_type=ParentContactType.present,
                )
            )
            session.commit()

        submitted_first_response = self.client.get(
            f"/daily-contacts/?date={target.isoformat()}&classroom_id=&sort=submitted_first"
        )
        self.assertEqual(submitted_first_response.status_code, 200)
        submitted_first_html = submitted_first_response.text
        self.assertIn('value="submitted_first" selected', submitted_first_html)
        self.assertIn(
            f"/daily-contacts/{self.second_child_id}?date={target.isoformat()}&amp;sort=submitted_first",
            submitted_first_html,
        )
        self.assertLess(
            submitted_first_html.index("田中 はると"),
            submitted_first_html.index("田中 さくら"),
        )

        detail_response = self.client.get(
            f"/daily-contacts/{self.second_child_id}?date={target.isoformat()}&sort=submitted_first"
        )
        self.assertEqual(detail_response.status_code, 200)
        self.assertIn(
            f'href="/daily-contacts/?date={target.isoformat()}&amp;sort=submitted_first"',
            detail_response.text,
        )

        unsubmitted_first_response = self.client.get(
            f"/daily-contacts/?date={target.isoformat()}&sort=unsubmitted_first"
        )
        self.assertEqual(unsubmitted_first_response.status_code, 200)
        unsubmitted_first_html = unsubmitted_first_response.text
        self.assertIn('value="unsubmitted_first" selected', unsubmitted_first_html)
        self.assertLess(
            unsubmitted_first_html.index("田中 さくら"),
            unsubmitted_first_html.index("田中 はると"),
        )

    def test_parent_can_submit_sick_absence_and_staff_can_review_it(self):
        self._login_parent(self.parent_account_id)
        today = date.today().isoformat()

        response = self.client.post(
            f"/parent-portal/children/{self.child_id}/contact",
            data={
                "date": today,
                "contact_type": ParentContactType.absent_sick.value,
                "absence_temperature": "38.1",
                "absence_symptoms": "発熱と咳",
                "absence_diagnosis": "かぜ",
                "absence_note": "午前中に受診予定です。",
            },
            follow_redirects=False,
        )
        self.assertEqual(response.status_code, 303)

        with Session(self.engine) as session:
            entry = session.exec(
                select(DailyContactEntry).where(
                    DailyContactEntry.child_id == self.child_id
                )
            ).first()
        self.assertIsNotNone(entry)
        self.assertEqual(entry.contact_type, ParentContactType.absent_sick)
        self.assertEqual(entry.absence_temperature, "38.1")
        self.assertEqual(entry.absence_symptoms, "発熱と咳")
        self.assertEqual(entry.absence_diagnosis, "かぜ")
        self.assertIsNone(entry.temperature)

        history_response = self.client.get("/parent-portal/history")
        self.assertEqual(history_response.status_code, 200)
        self.assertIn("欠席(病欠)", history_response.text)
        self.assertIn("かぜ", history_response.text)

        detail_response = self.client.get(
            f"/daily-contacts/{self.child_id}?date={today}"
        )
        self.assertEqual(detail_response.status_code, 200)
        self.assertIn("病欠", detail_response.text)
        self.assertIn("発熱と咳", detail_response.text)

    def test_sick_absence_requires_temperature_and_symptoms(self):
        self._login_parent(self.parent_account_id)
        today = date.today().isoformat()

        response = self.client.post(
            f"/parent-portal/children/{self.child_id}/contact",
            data={
                "date": today,
                "contact_type": ParentContactType.absent_sick.value,
                "absence_symptoms": "発熱",
            },
        )

        self.assertEqual(response.status_code, 200)
        self.assertIn("現在の体温", response.text)

    def test_absence_requires_private_or_sick_reason(self):
        self._login_parent(self.parent_account_id)
        today = date.today().isoformat()

        response = self.client.post(
            f"/parent-portal/children/{self.child_id}/contact",
            data={
                "date": today,
                "attendance_mode": "absent",
                "contact_type": ParentContactType.present.value,
            },
            follow_redirects=False,
        )

        self.assertEqual(response.status_code, 200)
        self.assertIn("欠席の場合は、私用または病欠を選択してください。", response.text)
        with Session(self.engine) as session:
            entry = session.exec(
                select(DailyContactEntry).where(
                    DailyContactEntry.child_id == self.child_id
                )
            ).first()
        self.assertIsNone(entry)

    def test_parent_only_sees_accessible_notices_and_read_is_recorded(self):
        self._login_parent(self.parent_account_id)

        list_response = self.client.get("/parent-portal/notices")
        self.assertEqual(list_response.status_code, 200)
        self.assertIn("遠足のお知らせ", list_response.text)
        self.assertNotIn("限定連絡", list_response.text)

        detail_response = self.client.get(
            f"/parent-portal/notices/{self.public_notice_id}"
        )
        self.assertEqual(detail_response.status_code, 200)
        self.assertIn("全家庭向けのお知らせです。", detail_response.text)

        with Session(self.engine) as session:
            read = session.exec(
                select(NoticeRead).where(
                    NoticeRead.notice_id == self.public_notice_id,
                    NoticeRead.parent_account_id == self.parent_account_id,
                )
            ).first()
        self.assertIsNotNone(read)

    def test_parent_can_view_rich_notice_attachment_but_not_other_family_attachment(
        self,
    ):
        with tempfile.TemporaryDirectory() as directory:
            upload_root = Path(directory) / "notice-attachments"
            upload_root.mkdir(parents=True)
            (upload_root / "public.pdf").write_bytes(b"%PDF-1.7\npublic")
            (upload_root / "hidden.pdf").write_bytes(b"%PDF-1.7\nhidden")
            with Session(self.engine) as session:
                public_notice = session.get(Notice, self.public_notice_id)
                hidden_notice = session.exec(
                    select(Notice).where(Notice.title == "限定連絡")
                ).one()
                public_notice.body_html = (
                    '<h2>持ち物</h2><span style="background-color: #fff3bf">水筒</span>'
                )
                session.add(public_notice)
                public_attachment = NoticeAttachment(
                    notice_id=public_notice.id,
                    original_filename="遠足案内.pdf",
                    storage_path="public.pdf",
                    content_type="application/pdf",
                    file_size=15,
                )
                hidden_attachment = NoticeAttachment(
                    notice_id=hidden_notice.id,
                    original_filename="限定案内.pdf",
                    storage_path="hidden.pdf",
                    content_type="application/pdf",
                    file_size=15,
                )
                session.add(public_attachment)
                session.add(hidden_attachment)
                session.commit()
                session.refresh(public_attachment)
                session.refresh(hidden_attachment)
                public_attachment_id = public_attachment.id
                hidden_attachment_id = hidden_attachment.id

            self._login_parent(self.parent_account_id)
            with patch.object(notice_content, "NOTICE_UPLOAD_ROOT", upload_root):
                detail = self.client.get(
                    f"/parent-portal/notices/{self.public_notice_id}"
                )
                allowed = self.client.get(
                    f"/parent-portal/notices/attachments/{public_attachment_id}"
                )
                denied = self.client.get(
                    f"/parent-portal/notices/attachments/{hidden_attachment_id}"
                )

            self.assertEqual(detail.status_code, 200, detail.text)
            self.assertIn("background-color: #fff3bf", detail.text)
            self.assertIn("遠足案内.pdf", detail.text)
            self.assertEqual(allowed.status_code, 200)
            self.assertEqual(allowed.headers["content-type"], "application/pdf")
            self.assertEqual(denied.status_code, 404)

    def test_staff_can_create_parent_account_for_family(self):
        response = self.client.post(
            "/parent-accounts/",
            data={
                "display_name": "田中 美香",
                "email": "new-parent@example.com",
                "phone": "090-9999-9999",
                "status": "active",
                "family_id": str(self.main_family_id),
            },
            follow_redirects=False,
        )
        self.assertEqual(response.status_code, 303)

        with Session(self.engine) as session:
            account = session.exec(
                select(ParentAccount).where(
                    ParentAccount.email == "new-parent@example.com"
                )
            ).first()

        self.assertIsNotNone(account)
        self.assertEqual(account.family_id, self.main_family_id)

    def test_changing_child_links_preserves_existing_link_attributes(self):
        actor = StaffUser(
            role=Role.CAN_EDIT,
            name="台帳担当",
            can_manage_child_records=True,
        )
        with Session(self.engine) as session:
            account = session.get(ParentAccount, self.parent_account_id)
            session.add(
                ParentChildLink(
                    parent_account_id=account.id,
                    child_id=self.child_id,
                    relationship_label="母",
                    is_primary_contact=True,
                )
            )
            session.commit()

            changed = parent_accounts_module._replace_child_links(
                session,
                account,
                [self.child_id, self.second_child_id],
                actor,
            )
            session.commit()

            self.assertTrue(changed)
            preserved = session.exec(
                select(ParentChildLink).where(
                    ParentChildLink.parent_account_id == account.id,
                    ParentChildLink.child_id == self.child_id,
                )
            ).one()
            self.assertEqual(preserved.relationship_label, "母")
            self.assertTrue(preserved.is_primary_contact)
            audits = session.exec(
                select(ParentChildLinkAudit).where(
                    ParentChildLinkAudit.parent_account_id == account.id
                )
            ).all()
            self.assertEqual(
                [(audit.operation, audit.child_id) for audit in audits],
                [("link", self.second_child_id)],
            )

    def test_parent_list_hides_mock_login_link_in_local_auth_mode(self):
        with patch.object(
            parent_accounts_module, "parent_auth_is_mock", return_value=False
        ):
            response = self.client.get("/parent-accounts/")

        self.assertEqual(response.status_code, 200)
        self.assertNotIn("/parent-portal/mock-login/", response.text)

    def test_parent_auth_admin_uses_staff_layout_and_japanese_status(self):
        with Session(self.engine) as session:
            admin = User(
                email="parent-auth-admin@example.com",
                display_name="認証管理者",
                staff_role="admin",
            )
            session.add(admin)
            session.add(
                ParentRegistrationRequest(
                    parent_account_id=self.parent_account_id,
                    email_normalized_snapshot="tanaka@example.com",
                    status="pending_review",
                    guardian_name_matched=True,
                    child_name_matched=True,
                    child_birth_date_matched=True,
                    matched_child_id=self.child_id,
                )
            )
            session.commit()
            admin_id = admin.id

        self.app.dependency_overrides[parent_auth_module.get_current_staff_user] = (
            lambda: StaffUser(
                role=Role.ADMIN,
                name="認証管理者",
                user_id=admin_id,
            )
        )
        response = self.client.get(
            f"/parent-accounts/{self.parent_account_id}/authentication"
        )

        self.assertEqual(response.status_code, 200)
        self.assertIn("保護者アカウント", response.text)
        self.assertIn('href="/parent-accounts/"', response.text)
        self.assertIn("一覧へ戻る", response.text)
        self.assertIn("確認待ち", response.text)
        self.assertNotIn(">pending_review<", response.text)

    def test_admin_changes_linked_parent_login_id_without_changing_password(self):
        now = utc_now()
        with Session(self.engine) as session:
            admin = User(
                email="login-id-admin@example.com",
                display_name="認証管理者",
                staff_role="admin",
            )
            session.add(admin)
            session.flush()
            credential = PasswordCredential(
                principal_type="parent",
                parent_account_id=self.parent_account_id,
                login_id="tanaka@example.com",
                login_id_normalized="tanaka@example.com",
                password_hash="unchanged-password-hash",
                credential_version=1,
            )
            session.add(credential)
            session.flush()
            session.add(
                AuthSession(
                    token_hash="active-parent-session",
                    principal_type="parent",
                    credential_id=credential.id,
                    parent_account_id=self.parent_account_id,
                    credential_version=1,
                    idle_expires_at=now + timedelta(hours=1),
                    absolute_expires_at=now + timedelta(days=1),
                )
            )
            family = session.get(Family, self.main_family_id)
            family.shared_profile = {
                "guardians": [
                    {
                        "order": 1,
                        "last_name": "田中",
                        "first_name": "花",
                        "relationship": "母",
                        "parent_account_id": self.parent_account_id,
                        "email": "tanaka@example.com",
                    }
                ]
            }
            session.add(family)
            session.commit()
            admin_id = admin.id

        self.app.dependency_overrides[parent_auth_module.get_current_staff_user] = (
            lambda: StaffUser(
                role=Role.ADMIN,
                name="認証管理者",
                user_id=admin_id,
            )
        )
        page = self.client.get(
            f"/parent-accounts/{self.parent_account_id}/authentication",
            params={"proposed_email": "new-login@example.com"},
        )
        self.assertEqual(page.status_code, 200)
        self.assertIn("new-login@example.com", page.text)

        response = self.client.post(
            f"/parent-accounts/{self.parent_account_id}/authentication/login-id",
            data={
                "new_email": "new-login@example.com",
                "reason": "保護者本人へ電話確認済み",
                "confirmed": "yes",
            },
            follow_redirects=False,
        )
        self.assertEqual(response.status_code, 303)

        with Session(self.engine) as session:
            account = session.get(ParentAccount, self.parent_account_id)
            credential = session.exec(
                select(PasswordCredential).where(
                    PasswordCredential.parent_account_id == self.parent_account_id
                )
            ).one()
            auth_session = session.get(AuthSession, "active-parent-session")
            family = session.get(Family, self.main_family_id)
            deliveries = session.exec(
                select(ParentMailDelivery).where(
                    ParentMailDelivery.parent_account_id == self.parent_account_id,
                    ParentMailDelivery.message_type == "login_id_change",
                )
            ).all()
            audit = session.exec(
                select(ParentCredentialProvisioningAudit).where(
                    ParentCredentialProvisioningAudit.parent_account_id
                    == self.parent_account_id,
                    ParentCredentialProvisioningAudit.operation == "login_id_change",
                )
            ).one()

        self.assertEqual(account.email, "new-login@example.com")
        self.assertEqual(credential.login_id, "new-login@example.com")
        self.assertEqual(credential.login_id_normalized, "new-login@example.com")
        self.assertEqual(credential.password_hash, "unchanged-password-hash")
        self.assertEqual(credential.credential_version, 2)
        self.assertEqual(auth_session.revoke_reason, "login_id_changed")
        self.assertEqual(
            family.shared_profile["guardians"][0]["email"],
            "new-login@example.com",
        )
        self.assertEqual(
            {delivery.recipient for delivery in deliveries},
            {"tanaka@example.com", "new-login@example.com"},
        )
        self.assertIn("保護者本人へ電話確認済み", audit.reason)

    def test_profile_update_creates_staff_notification(self):
        self._login_parent(self.parent_account_id)

        response = self.client.post(
            "/parent-portal/profile",
            data={
                "email": "updated-parent@example.com",
                "phone": "090-1234-5678",
                "home_address": "東京都港区3-3-3",
                "workplace": "新しい会社",
                "workplace_address": "東京都港区4-4-4",
                "workplace_phone": "03-3333-3333",
            },
            follow_redirects=False,
        )
        self.assertEqual(response.status_code, 303)

        with Session(self.engine) as session:
            account = session.get(ParentAccount, self.parent_account_id)
            notification = session.exec(select(ProfileChangeNotification)).first()

        self.assertEqual(account.email, "updated-parent@example.com")
        self.assertEqual(account.home_address, "東京都港区3-3-3")
        self.assertIsNotNone(notification)
        self.assertIn("プロフィール", notification.change_summary)

        staff_response = self.client.get("/parent-accounts/")
        self.assertEqual(staff_response.status_code, 200)
        self.assertIn("未確認のプロフィール変更", staff_response.text)
        self.assertIn("東京都港区3-3-3", staff_response.text)

    def test_registered_email_change_keeps_local_login_id(self):
        with Session(self.engine) as session:
            session.add(
                PasswordCredential(
                    principal_type="parent",
                    parent_account_id=self.parent_account_id,
                    login_id="tanaka@example.com",
                    login_id_normalized="tanaka@example.com",
                    password_hash="test-only-hash",
                )
            )
            session.commit()

        self._login_parent(self.parent_account_id)
        page = self.client.get("/parent-portal/profile")
        self.assertEqual(page.status_code, 200)
        self.assertIn("現在のログインID", page.text)
        self.assertIn("tanaka@example.com", page.text)

        response = self.client.post(
            "/parent-portal/profile",
            data={
                "email": "contact-tanaka@example.com",
                "phone": "090-0000-0001",
                "home_address": "東京都港区1-1-1",
                "workplace": "サンプル会社",
                "workplace_address": "東京都港区3-3-3",
                "workplace_phone": "",
            },
            follow_redirects=False,
        )
        self.assertEqual(response.status_code, 303)

        with Session(self.engine) as session:
            account = session.get(ParentAccount, self.parent_account_id)
            credential = session.exec(
                select(PasswordCredential).where(
                    PasswordCredential.parent_account_id == self.parent_account_id
                )
            ).one()
        self.assertEqual(account.email, "contact-tanaka@example.com")
        self.assertEqual(credential.login_id, "tanaka@example.com")

    def test_child_profile_selector_redirects_when_only_one_child(self):
        self._login_parent(self.single_parent_account_id)

        response = self.client.get(
            "/parent-portal/children/profile", follow_redirects=False
        )

        self.assertEqual(response.status_code, 303)
        self.assertEqual(
            response.headers["location"],
            f"/parent-portal/children/{self.other_child_id}/profile",
        )

    def test_child_profile_selector_lists_children_when_multiple_are_linked(self):
        self._login_parent(self.parent_account_id)

        response = self.client.get("/parent-portal/children/profile")

        self.assertEqual(response.status_code, 200)
        self.assertIn(f"/parent-portal/children/{self.child_id}/profile", response.text)
        self.assertIn(
            f"/parent-portal/children/{self.second_child_id}/profile", response.text
        )

    def test_family_order_and_child_meals_are_received_on_staff_screens(self):
        from models import ChildEmergencyOrder
        from routers import children as children_module
        from time_utils import local_today

        self.app.include_router(children_module.router)
        SQLModel.metadata.create_all(self.engine)
        with Session(self.engine) as session:
            other = ParentAccount(
                display_name="もう一人の保護者",
                email="parent2@example.invalid",
                family_id=self.main_family_id,
            )
            # Existing family hidden from the staff directory, with active linked children.
            session.info["family_archive_transition"] = True
            session.get(Family, self.main_family_id).archived_at = utc_now()
            session.add(other)
            session.flush()
            other_id = other.id
            for parent_id in (self.parent_account_id, other_id):
                for child_id in (self.child_id, self.second_child_id):
                    session.add(
                        ParentChildLink(parent_account_id=parent_id, child_id=child_id)
                    )
            session.commit()
        self._login_parent(self.parent_account_id)
        day = local_today().isoformat()
        menu = "/parent-portal/emergency-contacts"
        usual_url = f"/parent-portal/children/{self.child_id}/emergency-contacts"
        self.assertIn(f'href="{menu}"', self.client.get("/parent-portal/").text)
        self.assertIn(f'href="{usual_url}"', self.client.get(menu).text)
        self.assertIn("いつもの連絡順を保存", self.client.get(usual_url).text)
        self.assertEqual(
            self.client.post(
                usual_url,
                data={
                    "base_revision": 0,
                    "emergency_label": "母の職場",
                    "emergency_phone": "000-0000-0101",
                },
                follow_redirects=False,
            ).status_code,
            303,
        )
        daily = f"/parent-portal/children/{self.child_id}/contact"
        self.assertIn("母の職場", self.client.get(daily).text)
        payload = {
            "date": day,
            "contact_type": "present",
            "care_fields_version": "1",
            "meal_fields_version": "1",
            "dinner_appetite": "旺盛",
            "dinner_contents": "焼き魚",
            "breakfast_appetite": "普通",
            "breakfast_contents": "トースト",
            "emergency_mode": "change",
            "emergency_child_id": self.child_id,
            "base_revision": 1,
            "day_revision": 0,
            "emergency_label": ["祖母の携帯", "母の職場"],
            "emergency_phone": ["000-0000-0105", "000-0000-0101"],
        }
        self.assertEqual(
            self.client.post(daily, data=payload, follow_redirects=False).status_code,
            303,
        )
        self._login_parent(other_id)
        sibling = f"/parent-portal/children/{self.second_child_id}/contact"
        self.assertNotIn("000-0000-0105", self.client.get(sibling).text)
        self.assertNotIn(">焼き魚</textarea>", self.client.get(sibling).text)
        self.assertEqual(
            self.client.post(
                sibling,
                data={"date": day, "contact_type": "absent_private"},
                follow_redirects=False,
            ).status_code,
            303,
        )
        for url in (
            "/daily-contacts/?view=content",
            f"/daily-contacts/{self.child_id}",
            "/parent-portal/history",
        ):
            page = self.client.get(url)
            self.assertEqual(page.status_code, 200)
            for expected in ("食欲：旺盛", "焼き魚", "食欲：普通", "トースト"):
                self.assertIn(expected, page.text)
        page = self.client.get(f"/children/{self.child_id}")
        self.assertIn("今日は連絡順が変わっています", page.text)
        self.assertIn("000-0000-0105", page.text)
        self.assertNotIn(
            "000-0000-0105", self.client.get(f"/children/{self.second_child_id}").text
        )
        conflict = self.client.post(
            daily, data={**payload, "dinner_contents": "変更途中"}
        )
        self.assertEqual(conflict.status_code, 409)
        self.assertIn("変更途中", conflict.text)
        self.assertNotIn(
            "変更途中", self.client.get(f"/daily-contacts/{self.child_id}").text
        )
        bad_number = self.client.post(
            daily, data={**payload, "day_revision": 1, "emergency_phone": ["12", "13"]}
        )
        self.assertEqual(bad_number.status_code, 400)
        self.assertIn("祖母の携帯", bad_number.text)
        with Session(self.engine) as session:
            record = session.get(
                ChildEmergencyOrder, (self.child_id, self.main_family_id, day, 1)
            )
            self.assertEqual(record.revision, 1)
            self.assertEqual(record.contacts[0]["phone"], "000-0000-0105")
        self.assertEqual(
            self.client.post(
                usual_url,
                data={
                    "base_revision": 1,
                    "emergency_label": "父の携帯",
                    "emergency_phone": "000-0000-0104",
                },
                follow_redirects=False,
            ).status_code,
            303,
        )
        old_answer = self.client.get(f"/daily-contacts/{self.child_id}").text
        self.assertIn("000-0000-0105", old_answer)
        tomorrow = (local_today() + timedelta(days=1)).isoformat()
        self.assertNotIn(
            "000-0000-0105", self.client.get(f"{sibling}?date={tomorrow}").text
        )
        self.assertEqual(
            self.client.post(
                daily,
                data={
                    **payload,
                    "emergency_mode": "usual",
                    "base_revision": 2,
                    "day_revision": 1,
                },
                follow_redirects=False,
            ).status_code,
            303,
        )
        self.assertIn(
            "今日はいつもどおりです", self.client.get(f"/children/{self.child_id}").text
        )
        with Session(self.engine) as session:
            link = session.exec(
                select(ParentChildLink).where(
                    ParentChildLink.parent_account_id == other_id,
                    ParentChildLink.child_id == self.second_child_id,
                )
            ).one()
            session.delete(link)
            session.commit()
        self.assertEqual(
            self.client.get(menu, follow_redirects=False).headers["location"], usual_url
        )
        self.assertIn("000-0000-0104", self.client.get(usual_url).text)
        forbidden = self.client.get(
            f"/parent-portal/children/{self.second_child_id}/emergency-contacts"
        )
        self.assertIn(forbidden.status_code, (403, 404))
        self._login_parent(self.single_parent_account_id)
        self.assertIn(self.client.get(usual_url).status_code, (403, 404))
        self.assertNotIn("祖母の携帯", self.client.get("/parent-portal/history").text)

    def test_child_emergency_defaults_oral_history_and_legacy_fallback(self):
        from models import FamilyEmergencyOrder
        from routers import children as children_module
        from time_utils import local_today

        self.app.include_router(children_module.router)
        SQLModel.metadata.create_all(self.engine)
        day = local_today().isoformat()
        portal = f"/parent-portal/children/{self.child_id}/emergency-contacts"
        staff = f"/children/{self.child_id}"
        oral = staff + "/emergency-contacts/oral"
        old = [{"label": "以前の連絡先", "phone": "000-0000-0030"}]
        with Session(self.engine) as session:
            family = session.get(Family, self.main_family_id)
            family.shared_profile = {
                "guardians": [
                    {
                        "order": 1,
                        "relationship": "父",
                        "first_name": "たろう",
                        "phone": "090-0000-0002",
                        "workplace_phone": "000-0000-0002",
                    },
                    {
                        "order": 2,
                        "relationship": "母",
                        "first_name": "はなこ",
                        "phone": "080-0000-0001",
                        "workplace_phone": "000-0000-0001",
                    },
                ]
            }
            for child_id in (self.child_id, self.second_child_id):
                session.add(
                    ParentChildLink(
                        parent_account_id=self.parent_account_id, child_id=child_id
                    )
                )
            session.add(
                FamilyEmergencyOrder(
                    family_id=family.id,
                    scope=day,
                    revision=2,
                    mode="change",
                    contacts=old,
                    updated_by="家族",
                )
            )
            session.commit()
        self._login_parent(self.parent_account_id)
        for html in (
            self.client.get(portal).text,
            self.client.get(oral + "?scope=base").text,
        ):
            positions = [
                html.index(f'value="{v}"')
                for v in ("母の職場", "父の職場", "母の携帯", "父の携帯")
            ]
            self.assertEqual(positions, sorted(positions))
        with Session(self.engine) as session:
            family = session.get(Family, self.main_family_id)
            family.shared_profile = {
                "guardians": [
                    {
                        "order": 1,
                        "relationship": "",
                        "first_name": "見本",
                        "phone": "000-0000-0003",
                    }
                ]
            }
            session.commit()
        form = self.client.get(portal).text
        self.assertIn("その他の連絡先（任意）", form)
        self.assertIn('value="見本の電話"', form)
        base = dict(
            scope="base",
            base_revision=0,
            informant="お父さま",
            emergency_label=["保護者の携帯", ""],
            emergency_phone=["000-0000-0001", ""],
        )
        self.assertEqual(
            self.client.post(oral, data=base, follow_redirects=False).status_code, 303
        )
        self.assertIn('value="保護者の携帯"', self.client.get(portal).text)
        self.assertEqual(self.client.post(oral, data=base).status_code, 409)
        self.assertIn("以前の家族登録", self.client.get(staff).text)
        today = dict(
            scope="day",
            day=day,
            informant="お父さま",
            base_revision=1,
            day_revision=-2,
            emergency_label="祖母の携帯",
            emergency_phone="000-0000-0010",
        )
        self.assertEqual(
            self.client.post(oral, data={**today, "informant": ""}).status_code, 400
        )
        self.assertEqual(
            self.client.post(oral, data=today, follow_redirects=False).status_code, 303
        )
        view = self.client.get(staff).text
        for text in (
            "今日は連絡順が変わっています",
            "祖母の携帯",
            "口頭・お父さまから",
            "台帳担当",
            "連絡順の変更履歴",
        ):
            self.assertIn(text, view)
        sibling = self.client.get(f"/children/{self.second_child_id}").text
        self.assertIn("以前の連絡先", sibling)
        self.assertNotIn("祖母の携帯", sibling)
        self.assertIn("園で口頭受付", self.client.get("/parent-portal/history").text)
        self.assertEqual(self.client.post(oral, data=today).status_code, 409)
        with Session(self.engine) as session:
            self.assertEqual(
                session.get(FamilyEmergencyOrder, (self.main_family_id, day)).contacts,
                old,
            )
            self.assertFalse(session.exec(select(DailyContactEntry)).first())
        self.app.dependency_overrides[children_module.get_current_staff_user] = lambda: (
            StaffUser(role=Role.VIEW_ONLY, name="閲覧職員")
        )
        self.assertEqual(self.client.get(oral).status_code, 403)
        self.assertEqual(self.client.post(oral, data=today).status_code, 403)
        self.assertNotIn("口頭の連絡を記録", self.client.get(staff).text)

    def test_pickup_closing_and_meal_validation_preserve_existing_data(self):
        from models import GuardianHoursSetting
        from time_utils import local_today

        self._login_parent(self.parent_account_id)
        day = local_today().isoformat()
        with Session(self.engine) as session:
            session.add(GuardianHoursSetting(id=1, closing_time="18:30"))
            session.commit()
        path = f"/parent-portal/children/{self.child_id}"
        pickup = {
            "date": day,
            "revision": "new",
            "pickup_person": "父",
            "snack_required": "0",
        }
        for invalid in ("18:30", "19:00"):
            self.assertEqual(
                self.client.post(
                    path + "/pickup", data={**pickup, "planned_pickup_time": invalid}
                ).status_code,
                400,
            )
            self.assertEqual(
                self.client.post(
                    path + "/contact",
                    data={
                        **pickup,
                        "contact_type": "present",
                        "pickup_fields_version": "1",
                        "pickup_revision": "new",
                        "planned_pickup_time": invalid,
                    },
                ).status_code,
                400,
            )
        for route in ("/contact", "/pickup"):
            page = self.client.get(path + route).text
            self.assertIn('data-closing-time="18:30"', page)
            self.assertNotIn('data-pickup-hour="19"', page)
        self.assertEqual(
            self.client.post(
                path + "/pickup",
                data={**pickup, "planned_pickup_time": "18:29"},
                follow_redirects=False,
            ).status_code,
            303,
        )
        contact = {"date": day, "contact_type": "present", "breakfast_status": "完食"}
        self.client.post(path + "/contact", data=contact)
        meals = {
            **contact,
            "meal_fields_version": "1",
            "breakfast_appetite": "ない",
            "dinner_contents": "おかゆ",
        }
        self.assertEqual(
            self.client.post(
                path + "/contact", data=meals, follow_redirects=False
            ).status_code,
            303,
        )
        invalid = self.client.post(
            path + "/contact", data={**meals, "dinner_appetite": "たくさん"}
        )
        self.assertIn("四つから選んで", invalid.text)
        page = self.client.get("/parent-portal/history").text
        for label in (
            "以前の記録（朝食・食欲）：完食",
            "食欲：ない",
            "食べたもの：おかゆ",
            "食欲：未入力",
        ):
            self.assertIn(label, page)


if __name__ == "__main__":
    unittest.main()
