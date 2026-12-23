"""The gateway's log center against a local stand-in for Elasticsearch (no network needed)."""
from __future__ import annotations

import base64
import json
import logging
import threading
from dataclasses import replace
from http.server import BaseHTTPRequestHandler, HTTPServer

import pytest

from app import observability
from app.config import Settings


class _Capture(BaseHTTPRequestHandler):
    received: list[tuple[str, dict, list[dict]]] = []

    def do_POST(self):  # noqa: N802
        body = self.rfile.read(int(self.headers["Content-Length"])).decode()
        lines = [json.loads(line) for line in body.splitlines() if line]
        type(self).received.append((self.path, dict(self.headers), lines))
        reply = b'{"errors":false,"items":[]}'
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(reply)))
        self.end_headers()
        self.wfile.write(reply)

    def log_message(self, *args):
        pass


@pytest.fixture
def fake_es():
    _Capture.received = []
    server = HTTPServer(("127.0.0.1", 0), _Capture)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    yield f"http://127.0.0.1:{server.server_port}", _Capture.received
    server.shutdown()


@pytest.fixture(autouse=True)
def _stop():
    yield
    observability.stop_log_center()


def test_settings_from_env(monkeypatch):
    monkeypatch.setenv("ENABLE_LOG_CENTER", "True")
    monkeypatch.setenv("ELK_LOG_VERIFY_SSL", "False")
    monkeypatch.setenv("ELK_LOG_LEVEL", "warn")
    monkeypatch.setenv("SERVICE_NAME", "orders")
    monkeypatch.delenv("ELASTIC_APM_SERVICE_NAME", raising=False)
    monkeypatch.delenv("ELK_LOG_INDEX_PREFIX", raising=False)
    monkeypatch.setenv("ELK_LOG_PASSWORD", "hunter2")
    s = Settings()
    assert (s.log_center_enabled, s.elk_log_verify_ssl, s.elk_log_level) == (True, False, "WARNING")
    assert s.elk_log_index_prefix == "logs-orders"
    assert "hunter2" not in repr(s)


def test_off_by_default_and_without_node(monkeypatch):
    monkeypatch.delenv("ENABLE_LOG_CENTER", raising=False)
    assert observability.start_log_center(Settings()) is False
    assert observability.start_log_center(replace(Settings(), log_center_enabled=True, elk_log_node="")) is False


def test_ships_records_at_or_above_level(fake_es):
    url, received = fake_es
    s = replace(Settings(), log_center_enabled=True, elk_log_node=url, elk_log_index_prefix="logs-gw",
                elk_log_user="dev", elk_log_password="pw", elk_log_level="ERROR", service_name="gw-test")
    assert observability.start_log_center(s) is True
    log = logging.getLogger("gateway")
    log.warning("below the level")
    try:
        raise ValueError("boom")
    except ValueError:
        log.exception("backend failed to start")
    observability.stop_log_center()  # flushes

    assert len(received) == 1
    path, headers, lines = received[0]
    assert path == "/_bulk"
    assert headers["Authorization"] == "Basic " + base64.b64encode(b"dev:pw").decode()
    assert len(lines) == 2
    assert lines[0]["create"]["_index"].startswith("logs-gw-")
    doc = lines[1]
    assert (doc["message"], doc["level"], doc["logger"], doc["service"]) == (
        "backend failed to start", "ERROR", "gateway", "gw-test")
    assert "ValueError: boom" in doc["exception"]


def test_unreachable_node_never_raises(capsys):
    s = replace(Settings(), log_center_enabled=True, elk_log_node="http://127.0.0.1:9")
    assert observability.start_log_center(s) is True
    logging.getLogger("gateway").error("nobody listening")
    observability.stop_log_center()
    assert "log center (http://127.0.0.1:9) failed" in capsys.readouterr().err
