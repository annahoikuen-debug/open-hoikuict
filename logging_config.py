"""本番環境向けの構造化ログ設定。

- ``request_id`` コンテキスト変数でリクエスト単位の追跡 ID を保持する。
- ``JsonFormatter`` はログレコードを 1 行 JSON に整形する（本番向け）。
- ``setup_logging()`` は ``HOIKUICT_ENV=production`` のときは JSON 出力、
  それ以外は従来のテキスト出力に切り替える。
"""

from __future__ import annotations

import json
import logging
import os
import sys
from contextvars import ContextVar
from datetime import datetime, timezone

# リクエスト単位の追跡 ID。ミドルウェアが設定し、ログ出力時に参照する。
request_id_var: ContextVar[str | None] = ContextVar("request_id", default=None)


class JsonFormatter(logging.Formatter):
    """ログレコードを 1 行 JSON に整形するフォーマッタ。"""

    def format(self, record: logging.LogRecord) -> str:
        payload: dict[str, object] = {
            "timestamp": datetime.fromtimestamp(
                record.created, tz=timezone.utc
            ).isoformat(),
            "level": record.levelname,
            "logger": record.name,
            "message": record.getMessage(),
        }
        request_id = request_id_var.get()
        if request_id:
            payload["request_id"] = request_id
        if record.exc_info:
            payload["exception"] = self.formatException(record.exc_info)
        if record.stack_info:
            payload["stack"] = self.formatStack(record.stack_info)
        return json.dumps(payload, ensure_ascii=False)


def _is_production() -> bool:
    return (os.getenv("HOIKUICT_ENV") or "production").strip().lower() == "production"


def setup_logging(level: int = logging.INFO) -> None:
    """ルートロガーを初期化する。

    本番では JSON 構造化ログ、開発ではテキストログを stderr に出力する。
    既にハンドラが設定されている場合は再設定しない（二重出力の防止）。
    """
    root = logging.getLogger()
    if root.handlers:
        return

    handler = logging.StreamHandler(sys.stderr)
    if _is_production():
        handler.setFormatter(JsonFormatter())
    else:
        handler.setFormatter(
            logging.Formatter("%(asctime)s %(levelname)s %(name)s: %(message)s")
        )
    root.addHandler(handler)
    root.setLevel(level)
