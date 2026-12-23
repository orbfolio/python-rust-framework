"""The gateway's own records to the ELK log center (backend failed to start, died, unreachable).

Rust ships everything else, and traces requests to Elastic APM: the gateway does no request
handling, so it has no transactions of its own to report. Same variables as the Rust side:

    ENABLE_LOG_CENTER, ELK_LOG_NODE, ELK_LOG_INDEX_PREFIX, ELK_LOG_USER, ELK_LOG_PASSWORD,
    ELK_LOG_LEVEL (default ERROR), ELK_LOG_VERIFY_SSL

Records at ELK_LOG_LEVEL and above go through a bounded queue to a background thread that
POSTs them to ``<node>/_bulk`` into ``<prefix>-YYYY.MM.DD``. A full queue drops records; a node
that is down is reported on stderr at most once a minute, never through ``logging`` (that
would loop). Stdlib only: no dependency added.
"""
from __future__ import annotations

import base64
import copy
import json
import logging
import logging.handlers
import queue
import socket
import ssl
import sys
import time
import traceback
import urllib.request
from datetime import datetime, timezone
from typing import Any

from .config import Settings

# uvicorn's loggers do not propagate to root; "Exception in ASGI application" is logged there.
_LOGGERS = ("", "uvicorn")
_QUEUE_SIZE = 1_000
_MAX_BATCH = 200
_MAX_FIELD_CHARS = 8_000
_SEND_TIMEOUT = 5.0
_FAILURE_REPORT_INTERVAL = 60.0


def _clip(text: str) -> str:
    """Cut the middle out of an oversized field: its ends say where it started and what failed."""
    if len(text) <= _MAX_FIELD_CHARS:
        return text
    half = _MAX_FIELD_CHARS // 2
    return f"{text[:half]}\n... {len(text) - 2 * half} characters cut ...\n{text[-half:]}"


class ElasticsearchHandler(logging.Handler):
    """Indexes records with the ``_bulk`` API. Runs on the QueueListener thread only."""

    def __init__(self, settings: Settings) -> None:
        super().__init__()
        self.node = settings.elk_log_node.rstrip("/")
        self.index_prefix = settings.elk_log_index_prefix
        self.service = settings.service_name
        self.environment = settings.environment
        self.host = socket.gethostname()
        self._headers = {"Content-Type": "application/x-ndjson"}
        if settings.elk_log_user:
            token = base64.b64encode(f"{settings.elk_log_user}:{settings.elk_log_password}".encode()).decode()
            self._headers["Authorization"] = f"Basic {token}"
        self._ssl = None if settings.elk_log_verify_ssl else ssl._create_unverified_context()  # noqa: S323
        self._last_failure = 0.0

    def document(self, record: logging.LogRecord) -> dict[str, Any]:
        doc: dict[str, Any] = {
            "@timestamp": datetime.fromtimestamp(record.created, timezone.utc).isoformat(),
            "message": record.getMessage().rstrip(),
            "level": record.levelname,
            "severity": record.levelname.lower(),
            "logger": record.name,
            "service": self.service,
            "environment": self.environment,
            "host": self.host,
            "module": record.module,
            "function": record.funcName,
            "line": record.lineno,
            "process": record.process,
            "thread": record.threadName,
        }
        if record.exc_text:
            doc["exception"] = record.exc_text
        return doc

    def handle_batch(self, records: list[logging.LogRecord]) -> None:
        lines = []
        for record in records:
            day = datetime.fromtimestamp(record.created, timezone.utc).strftime("%Y.%m.%d")
            # `create`: also valid when the prefix matches a data stream template.
            lines.append(json.dumps({"create": {"_index": f"{self.index_prefix}-{day}"}}))
            lines.append(json.dumps(self.document(record), default=str))
        body = ("\n".join(lines) + "\n").encode()
        try:
            req = urllib.request.Request(f"{self.node}/_bulk", data=body, headers=self._headers, method="POST")
            with urllib.request.urlopen(req, timeout=_SEND_TIMEOUT, context=self._ssl) as resp:
                reply = json.loads(resp.read(1_048_576) or b"{}")
            if reply.get("errors"):
                raise RuntimeError("some records rejected")
        except Exception as exc:  # noqa: BLE001 - a log sink must never raise
            self._report(exc)

    def emit(self, record: logging.LogRecord) -> None:
        self.handle_batch([record])

    def _report(self, exc: Exception) -> None:
        now = time.monotonic()
        if self._last_failure and now - self._last_failure < _FAILURE_REPORT_INTERVAL:
            return
        self._last_failure = now
        print(f"WARNING: log center ({self.node}) failed: {exc!r}; dropping records, next report in 60s",
              file=sys.stderr)


class _QueueHandler(logging.handlers.QueueHandler):
    """Drops when full instead of blocking; keeps the traceback out of the message."""

    def prepare(self, record: logging.LogRecord) -> logging.LogRecord:
        record = copy.copy(record)
        record.msg = _clip(record.getMessage())
        record.args = None
        if record.exc_info:
            record.exc_text = "".join(traceback.format_exception(*record.exc_info))
            record.exc_info = None
        if record.exc_text:
            record.exc_text = _clip(record.exc_text)
        return record

    def enqueue(self, record: logging.LogRecord) -> None:
        try:
            self.queue.put_nowait(record)
        except queue.Full:
            pass


class _BatchingListener(logging.handlers.QueueListener):
    """Sends what is waiting in the queue in one request; stoppable while the queue is full."""

    def _monitor(self) -> None:
        q = self.queue
        sink: ElasticsearchHandler = self.handlers[0]
        while True:
            record = q.get()
            batch, stop = [], record is self._sentinel
            if not stop:
                batch.append(record)
            while not stop and len(batch) < _MAX_BATCH:
                try:
                    record = q.get_nowait()
                except queue.Empty:
                    break
                if record is self._sentinel:
                    stop = True
                else:
                    batch.append(record)
            batch = [r for r in batch if r.levelno >= sink.level]
            if batch:
                sink.handle_batch(batch)
            if stop:
                return

    def enqueue_sentinel(self) -> None:
        while True:
            try:
                return self.queue.put_nowait(self._sentinel)
            except queue.Full:
                try:
                    self.queue.get_nowait()
                except queue.Empty:
                    pass


_listener: _BatchingListener | None = None
_handler: logging.Handler | None = None


def start_log_center(settings: Settings) -> bool:
    """Attach the handler when switched on. Returns whether it is attached; idempotent."""
    global _listener, _handler
    if _listener is not None or not settings.log_center_enabled:
        return _listener is not None
    if not settings.elk_log_node:
        print("WARNING: ENABLE_LOG_CENTER is set but ELK_LOG_NODE is empty; the log center stays off",
              file=sys.stderr)
        return False
    handler = _QueueHandler(queue.Queue(maxsize=_QUEUE_SIZE))
    handler.setLevel(settings.elk_log_level)
    _listener = _BatchingListener(handler.queue, ElasticsearchHandler(settings))
    _listener.start()
    _handler = handler
    for name in _LOGGERS:
        logging.getLogger(name).addHandler(handler)
    return True


def stop_log_center() -> None:
    """Detach the handler and flush what is queued. Safe to call when not started."""
    global _listener, _handler
    if _handler is not None:
        for name in _LOGGERS:
            logging.getLogger(name).removeHandler(_handler)
    if _listener is not None:
        _listener.stop()
    _listener = _handler = None
