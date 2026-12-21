import base64
import os
import unittest
from unittest.mock import patch
from uuid import UUID

from fastapi import FastAPI
from fastapi.testclient import TestClient
from sqlalchemy.pool import StaticPool
from sqlmodel import Session, SQLModel, create_engine, select
from starlette.websockets import WebSocketDisconnect

import auth as auth_module
import routers.meeting_notes as meeting_notes_module
from auth import Role, StaffUser
from models import MeetingNote
from testing_helpers import authenticate_mock_staff


class MeetingNoteRouterTests(unittest.TestCase):
    def setUp(self):
        self.engine = create_engine(
            "sqlite://",
            connect_args={"check_same_thread": False},
            poolclass=StaticPool,
        )
        SQLModel.metadata.create_all(self.engine)

        self.app = FastAPI()
        self.app.include_router(meeting_notes_module.router)

        def override_get_session():
            with Session(self.engine) as session:
                yield session

        self.current_user = StaffUser(role=Role.CAN_EDIT, name="テスト担当")

        def override_get_current_staff_user():
            return self.current_user

        self.app.dependency_overrides[meeting_notes_module.get_session] = (
            override_get_session
        )
        self.app.dependency_overrides[meeting_notes_module.get_current_staff_user] = (
            override_get_current_staff_user
        )
        self.client = TestClient(self.app)
        authenticate_mock_staff(self.client)
        auth_module.configure_auth_backends_from_environment()

    def tearDown(self):
        self.client.close()
        self.engine.dispose()

    def test_staff_can_create_and_save_meeting_note(self):
        create_response = self.client.post("/meeting-notes/", follow_redirects=False)
        self.assertEqual(create_response.status_code, 303)
        self.assertRegex(create_response.headers["location"], r"^/meeting-notes/\d+$")

        with Session(self.engine) as session:
            note = session.exec(select(MeetingNote)).first()

        self.assertIsNotNone(note)
        self.assertEqual(note.title, "無題の議事録")
        self.assertEqual(note.created_by, "テスト担当")

        sample_state = bytes([1, 2, 3, 4, 5])
        save_response = self.client.post(
            f"/meeting-notes/api/{note.id}/save",
            json={
                "editor_version": 2,
                "title": "朝会メモ",
                "content_base64": base64.b64encode(sample_state).decode("utf-8"),
                "plain_text": "今日の連絡事項を確認しました。",
            },
        )
        self.assertEqual(save_response.status_code, 200)
        self.assertEqual(save_response.json()["status"], "ok")
        self.assertTrue(save_response.json()["revision"])

        with Session(self.engine) as session:
            saved_note = session.get(MeetingNote, note.id)

        self.assertEqual(saved_note.title, "朝会メモ")
        self.assertEqual(saved_note.content, sample_state)
        self.assertEqual(saved_note.search_text, "今日の連絡事項を確認しました。")
        self.assertEqual(saved_note.updated_by, "テスト担当")

        content_response = self.client.get(f"/meeting-notes/api/{note.id}/content")
        self.assertEqual(content_response.status_code, 200)
        self.assertEqual(
            content_response.json()["content_base64"],
            base64.b64encode(sample_state).decode("utf-8"),
        )

    def test_stale_autosave_cannot_overwrite_newer_saved_content(self):
        created = self.client.post("/meeting-notes/", follow_redirects=False)
        note_id = int(created.headers["location"].rsplit("/", 1)[1])
        revision = self.client.get(f"/meeting-notes/api/{note_id}/content").json()[
            "revision"
        ]
        first = self.client.post(
            f"/meeting-notes/api/{note_id}/save",
            json={
                "editor_version": 2,
                "title": "先に保存",
                "content_base64": "AQID",
                "plain_text": "新しい本文",
                "base_revision": revision,
            },
        )
        self.assertEqual(first.status_code, 200)
        stale = self.client.post(
            f"/meeting-notes/api/{note_id}/save",
            json={
                "editor_version": 2,
                "title": "古い画面",
                "content_base64": "BAUG",
                "plain_text": "古い本文",
                "base_revision": revision,
            },
        )
        self.assertEqual(stale.status_code, 409)
        self.assertEqual(stale.json()["content_base64"], "AQID")
        self.assertEqual(stale.json()["revision"], first.json()["revision"])
        with Session(self.engine) as session:
            note = session.get(MeetingNote, note_id)
            self.assertEqual(note.title, "先に保存")
            self.assertEqual(note.search_text, "新しい本文")
        retried = self.client.post(
            f"/meeting-notes/api/{note_id}/save",
            json={
                "editor_version": 2,
                "title": "統合して保存",
                "content_base64": "BwgJ",
                "base_revision": stale.json()["revision"],
            },
        )
        self.assertEqual(retried.status_code, 200)
        self.assertEqual(
            self.client.get(f"/meeting-notes/api/{note_id}/content").json()[
                "content_base64"
            ],
            "BwgJ",
        )

    def test_view_only_user_cannot_create_or_save_meeting_note(self):
        self.current_user = StaffUser(role=Role.VIEW_ONLY, name="閲覧担当")

        create_response = self.client.post("/meeting-notes/", follow_redirects=False)
        self.assertEqual(create_response.status_code, 403)

        with Session(self.engine) as session:
            note = MeetingNote(title="共有メモ")
            session.add(note)
            session.commit()
            session.refresh(note)
            note_id = note.id

        save_response = self.client.post(
            f"/meeting-notes/api/{note_id}/save",
            json={"title": "更新不可", "content_base64": ""},
        )
        self.assertEqual(save_response.status_code, 403)

        detail_response = self.client.get(f"/meeting-notes/{note_id}")
        self.assertEqual(detail_response.status_code, 200)
        self.assertIn("閲覧専用", detail_response.text)
        self.assertIn("positionFloatingToolbar", detail_response.text)
        self.assertIn("書式オプション", detail_response.text)
        self.assertIn("pointerup", detail_response.text)

    def test_viewer_can_export_current_content_without_changing_saved_note(self):
        self.current_user = StaffUser(role=Role.VIEW_ONLY, name="閲覧担当")
        with Session(self.engine) as session:
            note = MeetingNote(title="保存済みの議事録", search_text="保存済み本文")
            session.add(note)
            session.commit()
            note_id = note.id
        response = self.client.post(
            f"/meeting-notes/{note_id}/export/docx",
            json={"title": "表示中のタイトル", "ops": [{"insert": "出力本文\n"}]},
        )
        self.assertEqual(response.status_code, 200)
        self.assertIn("wordprocessingml", response.headers["content-type"])
        self.assertEqual(response.headers["cache-control"], "no-store")
        with Session(self.engine) as session:
            note = session.get(MeetingNote, note_id)
            self.assertEqual(note.title, "保存済みの議事録")
            self.assertEqual(note.search_text, "保存済み本文")
        missing = self.client.post(
            "/meeting-notes/999999/export/md", json={"title": "存在しない", "ops": []}
        )
        self.assertEqual(missing.status_code, 404)

    def test_editable_note_has_persistent_image_size_controls(self):
        with Session(self.engine) as session:
            note = MeetingNote(title="写真付き議事録")
            session.add(note)
            session.commit()
            session.refresh(note)
            note_id = note.id

        response = self.client.get(f"/meeting-notes/{note_id}")

        self.assertEqual(response.status_code, 200)
        self.assertIn('id="meeting-image-size-toolbar"', response.text)
        self.assertIn('data-image-width="25%"', response.text)
        self.assertIn('data-image-width="50%"', response.text)
        self.assertIn('data-image-width="75%"', response.text)
        self.assertIn('data-image-width="100%"', response.text)
        self.assertIn("const DEFAULT_IMAGE_WIDTH = '50%'", response.text)
        self.assertIn("editor.formatText(selectedImageIndex, 1, 'width'", response.text)
        self.assertIn("Quill.sources.USER", response.text)

    def test_list_can_search_title_body_author_and_id(self):
        with Session(self.engine) as session:
            safety_note = MeetingNote(
                title="防災会議",
                search_text="避難経路と備蓄品を確認",
                created_by="園長",
                updated_by="主任",
            )
            lunch_note = MeetingNote(
                title="給食会議",
                search_text="来月の献立を検討",
                created_by="栄養士",
                updated_by="栄養士",
            )
            session.add(safety_note)
            session.add(lunch_note)
            session.commit()
            session.refresh(safety_note)

        title_response = self.client.get("/meeting-notes/?q=防災")
        body_response = self.client.get("/meeting-notes/?q=備蓄品")
        author_response = self.client.get("/meeting-notes/?q=栄養士")
        id_response = self.client.get(f"/meeting-notes/?q={safety_note.id}")
        missing_response = self.client.get("/meeting-notes/?q=該当なし")

        self.assertIn("防災会議", title_response.text)
        self.assertNotIn("給食会議", title_response.text)
        self.assertIn("防災会議", body_response.text)
        self.assertIn("給食会議", author_response.text)
        self.assertIn("防災会議", id_response.text)
        self.assertIn("検索結果: <span", title_response.text)
        self.assertIn("一致する議事録がありません", missing_response.text)

    def test_websocket_broadcasts_updates_to_other_editors(self):
        with Session(self.engine) as session:
            note = MeetingNote(title="共同編集テスト")
            session.add(note)
            session.commit()
            session.refresh(note)
            note_id = note.id

        with TestClient(self.app) as second_browser:
            authenticate_mock_staff(
                second_browser,
                user_id=UUID("00000000-0000-0000-0000-000000000002"),
                name="別ブラウザー職員",
            )
            with self.client.websocket_connect(
                f"/meeting-notes/ws/{note_id}?editor_version=2"
            ) as ws_one:
                with second_browser.websocket_connect(
                    f"/meeting-notes/ws/{note_id}?editor_version=2"
                ) as ws_two:
                    payload = b"\x00\x01\x02sync"
                    ws_one.send_bytes(payload)
                    self.assertEqual(ws_two.receive_bytes(), payload)

    def test_websocket_rejects_unauthenticated_and_foreign_origin(self):
        with Session(self.engine) as session:
            note = MeetingNote(title="認証確認")
            session.add(note)
            session.commit()
            session.refresh(note)
            note_id = note.id

        self.client.cookies.clear()
        with self.assertRaises(WebSocketDisconnect):
            with self.client.websocket_connect(f"/meeting-notes/ws/{note_id}"):
                pass

        authenticate_mock_staff(self.client)
        with patch.dict(
            os.environ, {"HOIKUICT_ALLOWED_ORIGINS": "https://allowed.example"}
        ):
            with self.assertRaises(WebSocketDisconnect):
                with self.client.websocket_connect(
                    f"/meeting-notes/ws/{note_id}",
                    headers={"origin": "https://evil.example"},
                ):
                    pass


if __name__ == "__main__":
    unittest.main()
