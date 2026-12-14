"""End to end: uvicorn app.main:app -> the real Rust binary (example-api).

    cargo build -p example-api && pytest tests
"""
from __future__ import annotations

import gzip
import os
import signal
import socket
import subprocess
import sys
import time
from pathlib import Path

import httpx
import pytest

ROOT = Path(__file__).resolve().parents[1]
BINARY = Path(os.getenv("RUST_BACKEND_BIN", ROOT / "target" / "debug" / "example-api"))

pytestmark = pytest.mark.skipif(not BINARY.exists(), reason=f"build it first: cargo build -p example-api ({BINARY})")


def _free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def _start(**env: str):
    port = _free_port()
    proc = subprocess.Popen(
        [sys.executable, "-m", "uvicorn", "app.main:app", "--host", "127.0.0.1", "--port", str(port)],
        env={**os.environ, "RUST_BACKEND_BIN": str(BINARY), "LOG_LEVEL": "warn", **env},
        cwd=ROOT)
    base = f"http://127.0.0.1:{port}"
    deadline = time.time() + 30
    while time.time() < deadline:
        try:
            if httpx.get(f"{base}/healthz").status_code == 200:
                return proc, base
        except httpx.TransportError:
            time.sleep(0.1)
    proc.kill()
    raise RuntimeError("gateway did not come up")


def _stop(proc) -> int:
    proc.send_signal(signal.SIGTERM)
    return proc.wait(timeout=30)


@pytest.fixture(scope="module", params=["uds", "tcp"])
def gateway(request):
    proc, base = _start(RUST_BACKEND_TRANSPORT=request.param)
    with httpx.Client(base_url=base, timeout=10) as client:
        yield client
    assert _stop(proc) in (0, -signal.SIGTERM)  # newer uvicorn re-raises the signal


def test_crud_through_gateway(gateway):
    created = gateway.post("/api/v1/todos", json={"title": f"via gateway {time.time()}"})
    assert created.status_code == 201, created.text
    todo = created.json()
    assert gateway.get(f"/api/v1/todos/{todo['id']}").json() == todo
    assert gateway.patch(f"/api/v1/todos/{todo['id']}", json={"done": True}).json()["done"] is True
    assert gateway.delete(f"/api/v1/todos/{todo['id']}").status_code == 204
    gone = gateway.get(f"/api/v1/todos/{todo['id']}")
    assert (gone.status_code, gone.json()["error"]) == (404, "not_found")


def test_query_string_and_errors_pass_through(gateway):
    bad = gateway.get("/api/v1/todos", params={"page": 0})
    assert bad.status_code == 422
    assert bad.json()["details"][0]["loc"] == "query.page"
    assert gateway.get("/api/v1/todos", params={"page": 1, "page_size": 5}).json()["page_size"] == 5
    assert gateway.get("/nope").json() == {"status_code": 404, "error": "not_found", "message": "Not Found"}


def test_headers_round_trip(gateway):
    res = gateway.get("/healthz", headers={"x-request-id": "rid-42"})
    assert res.headers["x-request-id"] == "rid-42"


def test_no_compression_unless_asked(gateway):
    host, port = gateway.base_url.host, gateway.base_url.port
    with socket.create_connection((host, port)) as conn:  # raw: httpx would add Accept-Encoding
        conn.sendall(b"GET /openapi.json HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        raw = b"".join(iter(lambda: conn.recv(65536), b""))
    head, _, body = raw.partition(b"\r\n\r\n")
    assert b"content-encoding" not in head.lower()
    assert b'"openapi"' in body


def test_gzip_body_is_passed_raw(gateway):
    with gateway.stream("GET", "/openapi.json", headers={"accept-encoding": "gzip"}) as res:
        raw = b"".join(res.iter_raw())
    assert res.headers["content-encoding"] == "gzip"
    assert b'"openapi"' in gzip.decompress(raw)


def test_large_body_is_refused_at_the_gateway(gateway):
    big = b'{"title": "' + b"x" * (3 * 1024 * 1024) + b'"}'

    def chunks():
        for i in range(0, len(big), 64 * 1024):
            yield big[i:i + 64 * 1024]

    streamed = gateway.post("/api/v1/todos", content=chunks(), headers={"content-type": "application/json"})
    assert (streamed.status_code, streamed.json()["error"]) == (413, "payload_too_large")
    declared = gateway.post("/api/v1/todos", content=big, headers={"content-type": "application/json"})
    assert (declared.status_code, declared.json()["error"]) == (413, "payload_too_large")
    under = b'{"title": "' + b"y" * 150 + b'"}'
    assert gateway.post("/api/v1/todos", content=under, headers={"content-type": "application/json"}).status_code == 201


def test_large_body_under_the_limit_streams_through(gateway):
    body = b'{"title": "streamed ' + str(time.time()).encode() + b'", "done": false}' + b" " * (1024 * 1024)

    def chunks():
        for i in range(0, len(body), 16 * 1024):
            yield body[i:i + 16 * 1024]

    res = gateway.post("/api/v1/todos", content=chunks(), headers={"content-type": "application/json"})
    assert res.status_code == 201, res.text


def test_gateway_exits_when_backend_dies():
    proc, base = _start()
    backend = subprocess.run(["pgrep", "-P", str(proc.pid)], capture_output=True, text=True).stdout.split()
    assert backend, "no backend child process"
    os.kill(int(backend[0]), signal.SIGKILL)
    assert proc.wait(timeout=15) != 0


def test_startup_fails_cleanly_with_a_missing_binary():
    proc = subprocess.run(
        [sys.executable, "-m", "uvicorn", "app.main:app", "--port", str(_free_port())],
        env={**os.environ, "RUST_BACKEND_BIN": "/does/not/exist"}, cwd=ROOT,
        capture_output=True, text=True, timeout=30)
    assert proc.returncode != 0
    assert "backend failed to start" in proc.stderr
