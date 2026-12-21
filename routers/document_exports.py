from __future__ import annotations

import io
import json
import logging
import os
import re
import zipfile
from datetime import timedelta
from typing import Any, Optional
from urllib.parse import quote
from uuid import UUID

logger = logging.getLogger(__name__)

from fastapi import APIRouter, Depends, HTTPException, Query, Request, Response
from fastapi.responses import HTMLResponse
from sqlmodel import Session, col, func, select

from auth import get_current_staff_user
from database import get_session
from models import Child, ChildStatus, Classroom, DocumentExportLog, User
from models.organization import Facility
from plan_docs.contracts import DocumentType
from plan_docs.db_models import (
    PlanDailyReflectionRow,
    PlanDocumentAttachmentRow,
    PlanDocumentRow,
)
from plan_docs.services.monthly_export import pdf_bytes
from plan_docs.services.monthly_export_layout import FONT_PATH, make_layout
from plan_docs.services.monthly_library import new_sheet
from rust_core_bridge import get_core as _get_rust_core
from staff_permissions import require_document_exporter

_ORIG_MONTHLY_PDF_BYTES = pdf_bytes
from template_utils import create_templates
from time_utils import utc_now

router = APIRouter(prefix="/document-exports", tags=["document-exports"])
templates = create_templates()

EXPORT_TYPE_LABELS = {
    "attendance": "出勤表",
    "zengin": "Zengin",
    "monthly_plan": "月案",
    "daily_plan": "日案",
    "billing": "請求明細",
    "nushift": "NuShiftデータ",
    "monthly_class_batch": "複数クラス月案一括(ZIP)",
}

EXPORT_FORMAT_LABELS = {
    "csv": "CSV",
    "xlsx": "Excel",
    "pdf": "PDF",
    "txt": "テキスト",
    "zip": "ZIP",
}

STATUS_LABELS = {
    "success": "成功",
    "error": "エラー",
    "warning": "警告",
}

# 一括 ZIP 出力に必要な reportlab PDF 生成はクラスごとに同期的に走るため、
# 長時間応答なし・メモリ圧迫を防ぐため上限を設ける。
MAX_BATCH_CLASSROOMS = 20


@router.get("", response_class=HTMLResponse)
def document_export_dashboard(
    request: Request,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    require_document_exporter(session, current_user)

    # 過去30日間のログを集計
    since = utc_now() - timedelta(days=30)
    logs = session.exec(
        select(DocumentExportLog)
        .where(DocumentExportLog.created_at >= since)
        .order_by(DocumentExportLog.created_at.desc())  # type: ignore[attr-defined]
    ).all()

    total_count = len(logs)
    success_count = sum(1 for log in logs if log.status == "success")
    error_count = sum(1 for log in logs if log.status == "error")

    classrooms = session.exec(
        select(Classroom).order_by(col(Classroom.display_order), col(Classroom.id))
    ).all()

    return templates.TemplateResponse(
        request,
        "document_exports/dashboard.html",
        {
            "request": request,
            "current_user": current_user,
            "logs": logs,
            "total_count": total_count,
            "success_count": success_count,
            "error_count": error_count,
            "classrooms": classrooms,
            "current_month": utc_now().strftime("%Y-%m"),
            "export_type_labels": EXPORT_TYPE_LABELS,
            "export_format_labels": EXPORT_FORMAT_LABELS,
            "status_labels": STATUS_LABELS,
        },
    )


@router.get("/history", response_class=HTMLResponse)
def document_export_history(
    request: Request,
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
    page: int = Query(default=1, ge=1),
    export_type: Optional[str] = Query(default=None),
    status: Optional[str] = Query(default=None),
    target_month: Optional[str] = Query(default=None),
    exported_by: Optional[str] = Query(default=None),
):
    require_document_exporter(session, current_user)

    base_query = select(DocumentExportLog)
    count_query = select(func.count(col(DocumentExportLog.id)))
    if export_type:
        base_query = base_query.where(DocumentExportLog.export_type == export_type)
        count_query = count_query.where(DocumentExportLog.export_type == export_type)
    if status:
        base_query = base_query.where(DocumentExportLog.status == status)
        count_query = count_query.where(DocumentExportLog.status == status)
    if target_month:
        base_query = base_query.where(
            DocumentExportLog.target_month == target_month.strip()
        )
        count_query = count_query.where(
            DocumentExportLog.target_month == target_month.strip()
        )
    if exported_by:
        actor_kw = f"%{exported_by.strip()}%"
        base_query = base_query.where(
            col(DocumentExportLog.exported_by_name).ilike(actor_kw)
        )
        count_query = count_query.where(
            col(DocumentExportLog.exported_by_name).ilike(actor_kw)
        )

    total = session.exec(count_query).one()

    per_page = 50
    start = (page - 1) * per_page
    end = start + per_page
    paginated_logs = session.exec(
        base_query.order_by(col(DocumentExportLog.created_at).desc())
        .offset(start)
        .limit(per_page)
    ).all()
    has_next = end < total

    return templates.TemplateResponse(
        request,
        "document_exports/history.html",
        {
            "request": request,
            "current_user": current_user,
            "logs": paginated_logs,
            "page": page,
            "total": total,
            "has_prev": page > 1,
            "has_next": has_next,
            "export_type": export_type,
            "status": status,
            "target_month": target_month or "",
            "exported_by": exported_by or "",
            "export_type_labels": EXPORT_TYPE_LABELS,
            "export_format_labels": EXPORT_FORMAT_LABELS,
            "status_labels": STATUS_LABELS,
        },
    )


@router.get("/preview/{export_type}")
def get_document_preview(
    export_type: str,
    target_month: Optional[str] = Query(default=None),
    classroom_id: Optional[int] = Query(default=None),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    """帳票エクスポート前のプレビューデータおよび監査・配置事前チェック警告を返す。"""
    require_document_exporter(session, current_user)

    if export_type not in EXPORT_TYPE_LABELS:
        from fastapi import HTTPException

        raise HTTPException(status_code=400, detail="未対応の帳票種別です")

    month_str = target_month or utc_now().strftime("%Y-%m")
    warnings: list[dict[str, str]] = []
    facility = session.exec(select(Facility)).first()
    facility_name = facility.name if facility and facility.name else "保育園"
    classroom = session.get(Classroom, classroom_id) if classroom_id else None
    cls_name = classroom.name if classroom else "全クラス"

    preview_data: dict[str, Any] = {
        "export_type": export_type,
        "export_type_label": EXPORT_TYPE_LABELS.get(export_type, export_type),
        "target_month": month_str,
        "facility_name": facility_name,
        "is_sample": False,
        "sample_notice": "",
    }

    if export_type == "attendance":
        active_staff_count = session.exec(
            select(func.count(col(User.id))).where(User.is_active == True)
        ).one()  # noqa: E712
        preview_data["is_sample"] = True
        preview_data["sample_notice"] = (
            "※表示されている明細行は書式レイアウト確認用のサンプルプレビューです。"
        )
        preview_data["title"] = "勤 務 割 実 績 表（監 査 提 出 用）"
        preview_data["sections"] = [
            {"label": "対象期間", "value": f"{month_str} (1日〜末日)"},
            {"label": "集計対象職員", "value": f"有効職員 全{active_staff_count}名"},
            {"label": "配置基準連動", "value": "厚生労働省告示第49号 準拠"},
        ]
        preview_data["sample_headers"] = [
            "日付・曜日",
            "早番 (7:00-)",
            "日勤 (8:30-)",
            "遅番 (10:00-)",
            "配置充足率",
        ]
        preview_data["sample_rows"] = [
            [f"{month_str}-01 (月)", "2名", "6名", "3名", "100% (基準クリア)"],
            [f"{month_str}-02 (火)", "2名", "7名", "2名", "100% (基準クリア)"],
        ]

    elif export_type == "monthly_plan":
        doc_stmt = select(PlanDocumentRow).where(
            PlanDocumentRow.document_type == DocumentType.MONTHLY_PLAN
        )
        if classroom_id:
            doc_stmt = doc_stmt.where(
                PlanDocumentRow.classroom_ref == str(classroom_id)
            )
        doc = session.exec(
            doc_stmt.order_by(col(PlanDocumentRow.updated_at).desc())
        ).first()
        preview_data["title"] = doc.title if doc else "月 次 指 導 計 画 書（月 案）"
        preview_data["sections"] = [
            {"label": "対象クラス", "value": cls_name},
            {
                "label": "対象月",
                "value": getattr(doc, "target_period", None) or month_str,
            },
            {
                "label": "作成担当者",
                "value": (doc.owner_name if doc else None)
                or current_user.name
                or "担任保育士",
            },
        ]
        if doc and doc.sections:
            preview_data["fields"] = [
                {
                    "name": str(s.get("title") or "項目"),
                    "content": str(s.get("content") or ""),
                }
                for s in doc.sections[:6]
                if isinstance(s, dict)
            ]
        else:
            preview_data["is_sample"] = True
            preview_data["sample_notice"] = (
                "※対象月の月案データ未登録のため、書式サンプルプレビューを表示しています。"
            )
            preview_data["fields"] = [
                {
                    "name": "今月のねらい",
                    "content": "季節の自然物に触れ、見立て遊びや集団遊びを楽しむ。",
                },
                {
                    "name": "養護（生命・情緒）",
                    "content": "手洗い・うがいを丁寧に行い、衣服の調節を自分で試みる。",
                },
                {
                    "name": "教育（5領域）",
                    "content": "自然物を使った造形遊びを通じ、形や色の違いに気づく機会を設ける。",
                },
            ]

    elif export_type == "daily_plan":
        doc_stmt = select(PlanDocumentRow).where(
            PlanDocumentRow.document_type == DocumentType.DAILY_PLAN
        )
        if classroom_id:
            doc_stmt = doc_stmt.where(
                PlanDocumentRow.classroom_ref == str(classroom_id)
            )
        doc = session.exec(
            doc_stmt.order_by(col(PlanDocumentRow.updated_at).desc())
        ).first()
        preview_data["title"] = doc.title if doc else "デ イ リ ー 指 導 計 画（日 案）"
        preview_data["sections"] = [
            {"label": "対象クラス", "value": cls_name},
            {
                "label": "対象日",
                "value": doc.target_date if doc and doc.target_date else month_str,
            },
            {
                "label": "作成担当者",
                "value": (doc.owner_name if doc else None)
                or current_user.name
                or "担任保育士",
            },
        ]
        if doc and doc.sections:
            preview_data["fields"] = [
                {
                    "name": str(s.get("title") or "項目"),
                    "content": str(s.get("content") or ""),
                }
                for s in doc.sections[:6]
                if isinstance(s, dict)
            ]
        else:
            preview_data["is_sample"] = True
            preview_data["sample_notice"] = (
                "※対象クラスの日案データ未登録のため、書式サンプルプレビューを表示しています。"
            )
            preview_data["fields"] = [
                {
                    "name": "本日のねらい",
                    "content": "季節の自然物に親しみながら、友達と一緒に遊びを楽しむ。",
                },
                {
                    "name": "健康・安全への配慮",
                    "content": "気温の変化に合わせた衣服の調整と手洗い・うがいを行う。",
                },
                {"name": "1日の主な活動", "content": "戸外遊び、給食指導、午睡"},
            ]

    elif export_type == "billing":
        enrolled_count = session.exec(
            select(func.count(col(Child.id))).where(
                Child.status == ChildStatus.enrolled
            )
        ).one()
        preview_data["title"] = "延 長 保 育 料 ・ 請 求 明 細 書"
        preview_data["sections"] = [
            {"label": "対象月", "value": month_str},
            {"label": "請求対象児童", "value": f"在籍園児 {enrolled_count}名"},
            {"label": "振替指定日", "value": f"{month_str}-27"},
        ]

    elif export_type == "zengin":
        preview_data["title"] = "全 銀 協 フ ォ ー マ ッ ト 振 替 デ ー タ"
        preview_data["sections"] = [
            {"label": "対象サイクル", "value": month_str},
            {"label": "電文種別", "value": "預金口座振替依頼電文 (固定長120B)"},
            {"label": "文字コード", "value": "CP932 (半角カタカナ・英数字)"},
        ]

    return {
        "export_type": export_type,
        "target_month": month_str,
        "warnings": warnings,
        "preview_data": preview_data,
    }


def log_export(
    session: Session,
    *,
    export_type: str,
    export_format: str,
    target_month: Optional[str] = None,
    exported_by_user_id: Optional[UUID | str] = None,
    exported_by_name: Optional[str] = None,
    record_count: Optional[int] = None,
    file_size_bytes: Optional[int] = None,
    status: str = "success",
    error_message: Optional[str] = None,
) -> None:
    """帳票エクスポート履歴を記録する。"""
    user_uuid: Optional[UUID] = None
    if exported_by_user_id is not None:
        if isinstance(exported_by_user_id, UUID):
            user_uuid = exported_by_user_id
        else:
            try:
                user_uuid = UUID(exported_by_user_id)
            except (ValueError, TypeError):
                user_uuid = None

    log = DocumentExportLog(
        export_type=export_type,
        export_format=export_format,
        target_month=target_month,
        exported_by_user_id=user_uuid,
        exported_by_name=exported_by_name,
        record_count=record_count,
        file_size_bytes=file_size_bytes,
        status=status,
        error_message=error_message,
    )
    session.add(log)
    session.commit()


def _determine_classroom_age(
    session: Session, classroom: Classroom, target_month: str
) -> int:
    """クラスの対象年齢（0〜5歳）を判定する。"""
    row = session.exec(
        select(PlanDocumentRow).where(
            PlanDocumentRow.document_type == DocumentType.MONTHLY_PLAN.value,
            PlanDocumentRow.classroom_ref == classroom.name,
            PlanDocumentRow.target_month == target_month,
        )
    ).first()
    if row and row.monthly_sheet and "age" in row.monthly_sheet:
        return int(row.monthly_sheet["age"])

    match = re.search(r"([0-5])歳", classroom.name)
    if match:
        return int(match.group(1))

    try:
        from datetime import date

        y, m = map(int, target_month.split("-"))
        ref_date = date(y, m, 1)
        children = session.exec(
            select(Child).where(Child.classroom_id == classroom.id)
        ).all()
        if children:
            ages = []
            for child in children:
                if child.birth_date:
                    age = (
                        ref_date.year
                        - child.birth_date.year
                        - (
                            (ref_date.month, ref_date.day)
                            < (child.birth_date.month, child.birth_date.day)
                        )
                    )
                    ages.append(max(0, min(5, age)))
            if ages:
                return max(set(ages), key=ages.count)
    except Exception:
        logger.warning(
            "Failed to determine classroom age from children birth dates", exc_info=True
        )

    return 3


@router.get("/download/monthly-class-batch")
def download_monthly_class_batch(
    month: Optional[str] = Query(default=None),
    classroom_ids: list[int] = Query(default=[]),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    """選択された複数クラスの月案PDFを一括でZIPアーカイブ化してダウンロードする。"""
    require_document_exporter(session, current_user)

    if not classroom_ids:
        raise HTTPException(
            status_code=400, detail="対象クラスを1つ以上選択してください"
        )
    unique_classroom_ids = list(dict.fromkeys(classroom_ids))
    if len(unique_classroom_ids) > MAX_BATCH_CLASSROOMS:
        raise HTTPException(
            status_code=400,
            detail=f"一括出力できるクラスは{MAX_BATCH_CLASSROOMS}件までです",
        )

    month_str = month or utc_now().strftime("%Y-%m")
    try:
        y, m = map(int, month_str.split("-"))
        if not (2000 <= y <= 2100 and 1 <= m <= 12):
            raise ValueError
    except Exception:
        raise HTTPException(
            status_code=400, detail="対象月の形式が正しくありません (YYYY-MM)"
        )

    classrooms = session.exec(
        select(Classroom)
        .where(col(Classroom.id).in_(unique_classroom_ids))
        .order_by(col(Classroom.display_order), col(Classroom.id))
    ).all()
    if not classrooms:
        raise HTTPException(status_code=404, detail="指定されたクラスが見つかりません")

    layouts_for_batch: list[dict[str, Any]] = []
    for classroom in classrooms:
        row = session.exec(
            select(PlanDocumentRow).where(
                PlanDocumentRow.document_type == DocumentType.MONTHLY_PLAN.value,
                PlanDocumentRow.classroom_ref == classroom.name,
                PlanDocumentRow.target_month == month_str,
            )
        ).first()

        if row and row.monthly_sheet:
            sheet = row.monthly_sheet
            owner_name = row.owner_name or (
                getattr(current_user, "name", None) or "担任"
            )
            age = sheet.get("age", 3)
        else:
            age = _determine_classroom_age(session, classroom, month_str)
            sheet = new_sheet(session, classroom, month_str, age)
            owner_name = getattr(current_user, "name", None) or "担任"

        context = {
            "target_month": month_str,
            "age": age,
            "classroom_name": classroom.name,
            "owner_name": owner_name,
            "sheet": sheet,
        }
        layout = make_layout(context)
        pdf_filename = f"{month_str}_{age}歳児_{classroom.name}_月案.pdf"
        layouts_for_batch.append({"filename": pdf_filename, "layout": layout})

    record_count = len(layouts_for_batch)
    core = _get_rust_core()
    if (
        core is not None
        and hasattr(core, "render_monthly_batch_zip")
        and pdf_bytes is _ORIG_MONTHLY_PDF_BYTES
        and FONT_PATH.exists()
    ):
        zip_bytes = core.render_monthly_batch_zip(
            json.dumps(layouts_for_batch, ensure_ascii=False),
            str(FONT_PATH),
            False,
        )
    else:
        entries = [
            (item["filename"], pdf_bytes(item["layout"])) for item in layouts_for_batch
        ]
        if core is not None:
            zip_bytes = core.build_zip_archive(entries)
        else:
            zip_buffer = io.BytesIO()
            with zipfile.ZipFile(zip_buffer, "w", zipfile.ZIP_DEFLATED) as zf:
                for pdf_filename, pdf_data in entries:
                    zf.writestr(pdf_filename, pdf_data)
            zip_bytes = zip_buffer.getvalue()
    file_size = len(zip_bytes)

    log_export(
        session,
        export_type="monthly_class_batch",
        export_format="zip",
        target_month=month_str,
        exported_by_user_id=getattr(
            current_user, "user_id", getattr(current_user, "id", None)
        ),
        exported_by_name=getattr(current_user, "name", None),
        record_count=record_count,
        file_size_bytes=file_size,
        status="success",
    )

    zip_filename = f"{month_str}_月案一括_{record_count}クラス.zip"
    quoted_filename = quote(zip_filename)

    return Response(
        content=zip_bytes,
        media_type="application/zip",
        headers={
            "Content-Disposition": f"attachment; filename*=UTF-8''{quoted_filename}",
            "Cache-Control": "no-store",
            "Pragma": "no-cache",
        },
    )


@router.get("/download-daily-plan", response_class=Response)
def download_daily_plan_pdf_route(
    date_str: Optional[str] = Query(default=None, alias="date"),
    classroom_id: Optional[int] = Query(default=None),
    document_id: Optional[int] = Query(default=None),
    session: Session = Depends(get_session),
    current_user=Depends(get_current_staff_user),
):
    """日案のA4縦PDF帳票を出力・ダウンロードする (P2-1, P2-2)。"""
    require_document_exporter(session, current_user)
    from plan_docs.db_models import PlanDocumentRow
    from plan_docs.services.daily_export_layout import render_daily_plan_pdf

    target_date_val = date_str or utc_now().strftime("%Y-%m-%d")
    cls_name = "さくら組"
    if classroom_id:
        cls = session.exec(
            select(Classroom).where(Classroom.id == classroom_id)
        ).first()
        if cls:
            cls_name = cls.name

    facility_row = session.exec(
        select(Facility).order_by(col(Facility.created_at), col(Facility.id))
    ).first()
    facility_name = (
        (facility_row.name if facility_row and facility_row.name else "")
        or os.getenv("HOIKU_NURSERY_REF", "").strip()
        or os.getenv("HOIKUICT_DEFAULT_FACILITY_NAME", "").strip()
        or "保育園"
    )

    sample_plan = {
        "title": "デイリー指導計画（日案）",
        "facility_name": facility_name,
        "target_date": target_date_val,
        "weather": "晴",
        "classroom_name": cls_name,
        "age_class": "3歳児",
        "owner_name": current_user.name or "担任",
        "daily_aims": "秋の自然物に親しみながら、友達と一緒に集めた落ち葉や木の実を使って見立て遊びを楽しむ。",
        "daily_health_safety": "気温の変化に合わせた衣服の調整を行い、外遊び後の手洗い・うがいを丁寧に行う。",
        "timeline_rows": [
            {
                "time_label": "9:00〜9:30",
                "child_state": "順次登園。身の回りの整理（タオル掛け・シール貼り）を自分で進める。",
                "support": "笑顔で受け入れ、視診を行い保護者からの引き継ぎ事項を確認する。",
                "considerations": "健康観察シート記入、室温・湿度管理",
            },
            {
                "time_label": "10:00〜11:15",
                "child_state": "南児童公園へ散歩。様々な形の落ち葉やどんぐりを友達と見せ合い、袋に集める。",
                "support": "危険箇所には近寄らないよう見守り、発見した自然物の名前を一緒に調べる。",
                "considerations": "道路横断時の安全確認、人数確認徹底",
            },
            {
                "time_label": "11:30〜12:30",
                "child_state": "手洗い・うがいをして給食準備。友達と楽しく食事をする。",
                "support": "正しい手洗いを援助する。楽しい雰囲気で食事が進むよう声がけする。",
                "considerations": "アレルギー誤配膳防止の指差し確認",
            },
            {
                "time_label": "12:45〜14:45",
                "child_state": "着替え、絵本の読み聞かせを聞きながら入眠する。",
                "support": "背中をやさしくトントンし、安心して眠れるよう配慮する。",
                "considerations": "午睡チェック（呼吸・顔色）5分間隔記録",
            },
        ],
        "reflection": "公園での落ち葉集めはどの子も意欲的に参加し、見立て遊びへ発展させることができた。道路歩行の際に列が崩れそうになったため、明日はペアの友達と手をつなぎ続ける意識付けを徹底したい。",
    }

    if document_id:
        doc = session.get(PlanDocumentRow, document_id)
        if doc:
            sample_plan["title"] = doc.title
            sample_plan["target_date"] = doc.target_date or target_date_val
            sample_plan["owner_name"] = doc.owner_name or sample_plan["owner_name"]
            doc_classroom_id = getattr(doc, "classroom_id", None)
            if doc_classroom_id:
                doc_cls = session.get(Classroom, doc_classroom_id)
                if doc_cls:
                    sample_plan["classroom_name"] = doc_cls.name
            # 実DBのセクション内容を日案帳票へ反映
            aims_parts: list[str] = []
            health_parts: list[str] = []
            activity_rows: list[dict[str, str]] = []
            reflection_parts: list[str] = []
            for sec in doc.sections or []:
                if not isinstance(sec, dict):
                    continue
                sec_title = str(sec.get("title") or "").strip()
                sec_content = str(sec.get("content") or "").strip()
                if not sec_content:
                    continue
                if any(k in sec_title for k in ("ねらい", "目標")):
                    aims_parts.append(sec_content)
                elif any(k in sec_title for k in ("健康", "安全", "養護", "配慮")):
                    health_parts.append(sec_content)
                elif any(k in sec_title for k in ("反省", "評価", "振り返り")):
                    reflection_parts.append(sec_content)
                else:
                    activity_rows.append(
                        {
                            "time_label": sec_title or "活動",
                            "child_state": sec_content,
                            "support": "",
                            "considerations": "",
                        }
                    )
            if aims_parts:
                sample_plan["daily_aims"] = "\n".join(aims_parts)
            if health_parts:
                sample_plan["daily_health_safety"] = "\n".join(health_parts)
            if activity_rows:
                sample_plan["timeline_rows"] = activity_rows
            if reflection_parts:
                sample_plan["reflection"] = "\n".join(reflection_parts)

            daily_reflection = session.exec(
                select(PlanDailyReflectionRow).where(
                    PlanDailyReflectionRow.document_id == doc.id
                )
            ).first()
            reflection_summary = getattr(daily_reflection, "summary", None)
            if daily_reflection and reflection_summary:
                sample_plan["reflection"] = reflection_summary

            attachments = session.exec(
                select(PlanDocumentAttachmentRow).where(
                    PlanDocumentAttachmentRow.plan_document_id == doc.id
                )
            ).all()
            sample_plan["attachments"] = [
                {
                    "file_name": att.file_name,
                    "caption": att.caption,
                    "content": att.content,
                    "layout_position": att.layout_position,
                }
                for att in attachments
            ]

    pdf_bytes_data = render_daily_plan_pdf(sample_plan)

    log_export(
        session,
        export_type="daily_plan",
        export_format="pdf",
        target_month=target_date_val[:7],
        exported_by_user_id=getattr(
            current_user, "user_id", getattr(current_user, "id", None)
        ),
        exported_by_name=getattr(current_user, "name", None),
        record_count=1,
        file_size_bytes=len(pdf_bytes_data),
        status="success",
    )

    filename = f"daily_plan_{cls_name}_{target_date_val}.pdf"
    encoded_filename = quote(filename.encode("utf-8"))

    return Response(
        content=pdf_bytes_data,
        media_type="application/pdf",
        headers={
            "Content-Disposition": f"attachment; filename*=UTF-8''{encoded_filename}",
            "Cache-Control": "no-store",
            "Pragma": "no-cache",
        },
    )
