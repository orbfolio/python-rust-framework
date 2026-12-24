"""The gateway's own records (backend failed to start, died, unreachable) to the ELK log center,
with the same variables as the Rust side, which ships everything else. Records go through a
bounded queue (full: dropped) to a thread that POSTs them to ``<node>/_bulk``; failures go to
stderr, never through ``logging`` (that would loop). Stdlib only."""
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
from contextlib import suppress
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
    """Cuts the middle out of an oversized field: its ends say where it started and what failed."""
    half = _MAX_FIELD_CHARS // 2
    return text if len(text) <= _MAX_FIELD_CHARS else f"{text[:half]}\n... {len(text) - 2 * half} characters cut ...\n{text[-half:]}"


class ElasticsearchHandler(logging.Handler):
    """Indexes records with the ``_bulk`` API. Runs on the QueueListener thread only."""

    def __init__(self, settings: Settings) -> None:
        super().__init__()
        self.node, self.index_prefix = settings.elk_log_node.rstrip("/"), settings.elk_log_index_prefix
        self.service, self.environment, self.host = settings.service_name, settings.environment, socket.gethostname()
        self._headers = {"Content-Type": "application/x-ndjson"}
        if settings.elk_log_user:
            token = base64.b64encode(f"{settings.elk_log_user}:{settings.elk_log_password}".encode()).decode()
            self._headers["Authorization"] = f"Basic {token}"
        self._ssl = None if settings.elk_log_verify_ssl else ssl._create_unverified_context()  # noqa: S323
        self._last_failure = 0.0

    def document(self, record: logging.LogRecord) -> dict[str, Any]:
        return {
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
            **({"exception": record.exc_text} if record.exc_text else {}),
        }

    def handle_batch(self, records: list[logging.LogRecord]) -> None:
        lines = []
        for record in records:
            day = datetime.fromtimestamp(record.created, timezone.utc).strftime("%Y.%m.%d")
            # `create`: also valid when the prefix matches a data stream template.
            lines += [json.dumps({"create": {"_index": f"{self.index_prefix}-{day}"}}),
                      json.dumps(self.document(record), default=str)]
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
        if not self._last_failure or now - self._last_failure >= _FAILURE_REPORT_INTERVAL:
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
        with suppress(queue.Full):
            self.queue.put_nowait(record)


class _BatchingListener(logging.handlers.QueueListener):
    """Sends what is waiting in the queue in one request; stoppable while the queue is full."""

    def _monitor(self) -> None:
        sink: ElasticsearchHandler = self.handlers[0]
        stop = False
        while not stop:
            batch, record = [], self.queue.get()
            while not (stop := record is self._sentinel):
                batch.append(record)
                if len(batch) >= _MAX_BATCH:
                    break
                try:
                    record = self.queue.get_nowait()
                except queue.Empty:
                    break
            if batch := [r for r in batch if r.levelno >= sink.level]:
                sink.handle_batch(batch)

    def enqueue_sentinel(self) -> None:
        while True:
            try:
                return self.queue.put_nowait(self._sentinel)
            except queue.Full:
                with suppress(queue.Empty):
                    self.queue.get_nowait()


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
