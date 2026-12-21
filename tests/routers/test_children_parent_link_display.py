import unittest
from datetime import date

from fastapi import FastAPI
from fastapi.testclient import TestClient
from sqlalchemy.pool import StaticPool
from sqlmodel import Session, SQLModel, create_engine

import routers.children as children_module
from auth import Role, StaffUser
from child_records.models import ChildRecordSettingVersion
from child_records.settings import default_config
from models import (
    CareNeedReason,
    CareTimeCategory,
    Child,
    ChildCareCertification,
    ChildCareNeedReason,
    ChildStatus,
    Classroom,
    Family,
    ParentAccount,
    ParentAccountStatus,
)
from time_utils import utc_now


class ChildrenParentLinkDisplayTests(unittest.TestCase):
    def setUp(self):
        self.engine = create_engine(
            "sqlite://",
            connect_args={"check_same_thread": False},
            poolclass=StaticPool,
        )
        SQLModel.metadata.create_all(self.engine)

        self.app = FastAPI()
        self.app.include_router(children_module.router)
        self.current_user = StaffUser(
            role=Role.CAN_EDIT,
            name="台帳担当",
            can_manage_child_records=True,
        )

        def override_get_session():
            with Session(self.engine) as session:
                yield session

        def override_get_current_staff_user():
            return self.current_user

        self.app.dependency_overrides[children_module.get_session] = (
            override_get_session
        )
        self.app.dependency_overrides[children_module.get_current_staff_user] = (
            override_get_current_staff_user
        )
        self.client = TestClient(self.app)

        with Session(self.engine) as session:
            classroom = Classroom(name="Class A", display_order=1)
            classroom_b = Classroom(name="Class B", display_order=2)
            session.add(classroom)
            session.add(classroom_b)
            session.flush()
            self.classroom_a_id = classroom.id
            self.classroom_b_id = classroom_b.id

            family = Family(
                family_name="Tanaka Family",
                home_address="Tokyo 1-1-1",
                home_phone="03-1111-1111",
                shared_profile={
                    "guardians": [
                        {
                            "order": 1,
                            "last_name": "Tanaka",
                            "first_name": "Hanako",
                            "relationship": "母",
                        },
                        {
                            "order": 2,
                            "last_name": "Tanaka",
                            "first_name": "Kenichi",
                            "relationship": "父",
                        },
                    ]
                },
            )
            session.add(family)
            session.flush()
            self.family_id = family.id

            child = Child(
                last_name="Tanaka",
                first_name="Sakura",
                last_name_kana="TANAKA",
                first_name_kana="SAKURA",
                birth_date=date(2021, 5, 5),
                enrollment_date=date(2024, 4, 1),
                status=ChildStatus.enrolled,
                classroom_id=classroom.id,
                family_id=family.id,
            )
            sibling = Child(
                last_name="Tanaka",
                first_name="Haru",
                last_name_kana="TANAKA",
                first_name_kana="HARU",
                birth_date=date(2020, 6, 6),
                enrollment_date=date(2023, 4, 1),
                status=ChildStatus.enrolled,
                classroom_id=classroom_b.id,
                family_id=family.id,
            )
            session.add(child)
            session.add(sibling)
            session.flush()
            child.older_sibling_id = sibling.id
            session.add(child)
            session.flush()
            self.child_id = child.id
            self.sibling_id = sibling.id

            parent = ParentAccount(
                display_name="Portal Account Name",
                email="guardian@example.com",
                status=ParentAccountStatus.active,
                family_id=family.id,
                invited_at=utc_now(),
            )
            session.add(parent)
            session.commit()

    def tearDown(self):
        self.client.close()
        self.engine.dispose()

    def test_children_list_shows_guardians_from_family_profile(self):
        response = self.client.get("/children/?fields=family_name&fields=guardians")

        self.assertEqual(response.status_code, 200)
        self.assertIn("Tanaka Family", response.text)
        self.assertIn("Tanaka Hanako", response.text)
        self.assertIn("Tanaka Kenichi", response.text)
        self.assertNotIn("Portal Account Name", response.text)

    def test_children_list_shows_classroom_by_default_and_can_sort(self):
        default_response = self.client.get("/children/")

        self.assertEqual(default_response.status_code, 200)
        self.assertIn("クラス", default_response.text)
        self.assertIn("Class A", default_response.text)
        self.assertIn("Class B", default_response.text)
        self.assertIn(f'href="/children/{self.child_id}"', default_response.text)
        self.assertIn("詳細", default_response.text)
        self.assertIn(f"/children/{self.child_id}/edit", default_response.text)
        self.assertIn("表示項目を変更", default_response.text)
        self.assertIn("sticky right-0", default_response.text)
        self.assertIn("兄弟追加", default_response.text)
        self.assertNotIn('value="last_name_kana" checked', default_response.text)
        self.assertNotIn('value="first_name_kana" checked', default_response.text)
        self.assertNotIn('value="guardians" checked', default_response.text)

        name_desc_response = self.client.get("/children/?sort_by=name&sort_order=desc")
        self.assertEqual(name_desc_response.status_code, 200)
        self.assertLess(
            name_desc_response.text.find(f"/children/{self.child_id}/edit"),
            name_desc_response.text.find(f"/children/{self.sibling_id}/edit"),
        )

    def test_children_list_shows_current_care_category_and_reasons(self):
        with Session(self.engine) as session:
            certification = ChildCareCertification(
                child_id=self.child_id,
                care_time_category=CareTimeCategory.short,
                effective_from=date(2020, 4, 1),
            )
            session.add(certification)
            session.flush()
            session.add(
                ChildCareNeedReason(
                    certification_id=certification.id,
                    guardian_order=1,
                    guardian_name_snapshot="Tanaka Hanako",
                    relationship_snapshot="母",
                    reason=CareNeedReason.employment,
                )
            )
            session.commit()

        response = self.client.get("/children/")

        self.assertEqual(response.status_code, 200)
        self.assertIn("保育必要量", response.text)
        self.assertIn("認定要件", response.text)
        self.assertIn("短時間", response.text)
        self.assertIn("母</span>：就労", response.text)
        self.assertIn("未登録", response.text)

        partial = self.client.get(
            "/children/table?fields=care_time_category&fields=care_need_reasons"
        )
        self.assertEqual(partial.status_code, 200)
        self.assertIn("短時間", partial.text)
        self.assertIn("母</span>：就労", partial.text)

        birth_desc_response = self.client.get(
            "/children/?sort_by=birth_date&sort_order=desc"
        )
        self.assertEqual(birth_desc_response.status_code, 200)
        self.assertLess(
            birth_desc_response.text.find(f"/children/{self.child_id}/edit"),
            birth_desc_response.text.find(f"/children/{self.sibling_id}/edit"),
        )

    def test_new_child_family_dropdown_disambiguates_duplicate_family_names(self):
        with Session(self.engine) as session:
            duplicate_family = Family(
                family_name="Tanaka Family",
                shared_profile={
                    "guardians": [
                        {
                            "order": 1,
                            "last_name": "Tanaka",
                            "first_name": "Aiko",
                            "relationship": "母",
                        }
                    ]
                },
            )
            session.add(duplicate_family)
            session.flush()
            duplicate_child = Child(
                last_name="Tanaka",
                first_name="Taro",
                last_name_kana="TANAKA",
                first_name_kana="TARO",
                birth_date=date(2022, 7, 7),
                enrollment_date=date(2025, 4, 1),
                status=ChildStatus.enrolled,
                classroom_id=self.classroom_a_id,
                family_id=duplicate_family.id,
            )
            session.add(duplicate_child)
            session.commit()
            duplicate_family_id = duplicate_family.id

        response = self.client.get("/children/new")

        self.assertEqual(response.status_code, 200)
        self.assertIn(f"F-{self.family_id:05d}", response.text)
        self.assertIn(f"F-{duplicate_family_id:05d}", response.text)
        self.assertNotIn("園児:", response.text)
        self.assertNotIn("保護者:", response.text)

    def test_view_only_user_sees_detail_link_and_family_overview(self):
        self.current_user = StaffUser(role=Role.VIEW_ONLY, name="閲覧担当")

        response = self.client.get("/children/?fields=family_name&fields=guardians")

        self.assertEqual(response.status_code, 200)
        self.assertIn(f"/children/{self.child_id}", response.text)
        self.assertIn("詳細", response.text)
        self.assertNotIn(f"/children/{self.child_id}/edit", response.text)

        detail_response = self.client.get(f"/children/{self.child_id}")

        self.assertEqual(detail_response.status_code, 200)
        self.assertIn("家族一覧", detail_response.text)
        self.assertIn("Portal Account Name", detail_response.text)
        self.assertIn(f"/children/{self.sibling_id}", detail_response.text)

    def test_non_manager_cannot_open_child_form(self):
        self.current_user = StaffUser(role=Role.CAN_EDIT, name="日常編集担当")

        response = self.client.get("/children/new")

        self.assertEqual(response.status_code, 403)

    def test_non_assigned_staff_sees_progress_record_but_not_observation_link(self):
        self.current_user = StaffUser(
            role=Role.CAN_EDIT,
            name="担当外職員",
        )

        response = self.client.get(f"/children/{self.child_id}")

        self.assertEqual(response.status_code, 200)
        self.assertNotIn(f'/children/{self.child_id}/records"', response.text)
        self.assertIn(
            f'/children/{self.child_id}/progress-records"',
            response.text,
        )

        denied = self.client.get(f"/children/{self.child_id}?child_records_denied=1")
        self.assertEqual(denied.status_code, 200)
        self.assertIn("担当クラスまたは園児台帳管理権限", denied.text)

    def test_all_staff_scope_shows_only_progress_record_link_to_non_assigned_staff(
        self,
    ):
        config = default_config()
        config["access_policy"]["progress_record_view_scope"] = "all_staff"
        with Session(self.engine) as session:
            session.add(
                ChildRecordSettingVersion(
                    version_no=1,
                    status="active",
                    preset_key="standard",
                    effective_from=date(2000, 1, 1),
                    config=config,
                )
            )
            session.commit()
        self.current_user = StaffUser(
            role=Role.CAN_EDIT,
            name="担当外職員",
        )

        response = self.client.get(f"/children/{self.child_id}")

        self.assertEqual(response.status_code, 200)
        self.assertNotIn(f'/children/{self.child_id}/records"', response.text)
        self.assertIn(
            f'/children/{self.child_id}/progress-records"',
            response.text,
        )

    def test_sibling_add_link_opens_new_child_form(self):
        response = self.client.get(f"/children/new?sibling_id={self.child_id}")

        self.assertEqual(response.status_code, 200)
        self.assertIn(f'name="older_sibling_id" value="{self.child_id}"', response.text)
        self.assertIn("Tanaka Family", response.text)

    def test_edit_form_shows_registered_sibling_relationships(self):
        younger_response = self.client.get(f"/children/{self.child_id}/edit")

        self.assertEqual(younger_response.status_code, 200)
        self.assertIn("兄弟関係", younger_response.text)
        self.assertIn("兄姉", younger_response.text)
        self.assertIn("Tanaka Haru", younger_response.text)
        self.assertIn("Class B", younger_response.text)

        older_response = self.client.get(f"/children/{self.sibling_id}/edit")

        self.assertEqual(older_response.status_code, 200)
        self.assertIn("弟妹", older_response.text)
        self.assertIn("Tanaka Sakura", older_response.text)
        self.assertIn("Class A", older_response.text)


if __name__ == "__main__":
    unittest.main()
