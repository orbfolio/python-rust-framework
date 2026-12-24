"""The Rust process: spawn, wait until healthy, watch, stop."""
from __future__ import annotations

import asyncio
import contextlib
import logging
import os
import shutil
import signal
import socket
import subprocess
import sys
import tempfile

import httpx

from . import observability
from .config import Settings

logger = logging.getLogger("gateway")


def _free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def _die_with_parent() -> None:
    """Linux: SIGTERM the backend if this worker dies without cleaning up (SIGKILL, OOM)."""
    with contextlib.suppress(OSError, AttributeError):
        import ctypes

        ctypes.CDLL("libc.so.6", use_errno=True).prctl(1, signal.SIGTERM)  # PR_SET_PDEATHSIG


class Backend:
    """One Rust process per uvicorn worker (none with RUST_BACKEND_URL), on a Unix socket in a
    private temp dir by default: workers never collide on a port, nothing else can reach it."""

    def __init__(self, settings: Settings) -> None:
        self.settings = settings
        self.proc: subprocess.Popen | None = None
        self._tmpdir: str | None = None
        self._watcher: asyncio.Task | None = None
        self._stopping = False

    def client(self) -> httpx.AsyncClient:
        s = self.settings
        limits = httpx.Limits(max_connections=None, max_keepalive_connections=s.max_keepalive)
        self.uds = None
        if s.spawn and s.transport == "uds":
            self._tmpdir = tempfile.mkdtemp(prefix="prf-")
            self.uds = os.path.join(self._tmpdir, "backend.sock")
            base_url = "http://backend"
        else:
            self.port = s.backend_port or _free_port()
            base_url = s.backend_url or f"http://127.0.0.1:{self.port}"
        transport = httpx.AsyncHTTPTransport(uds=self.uds, limits=limits)
        timeout = httpx.Timeout(s.proxy_timeout, connect=s.connect_timeout)
        client = httpx.AsyncClient(base_url=base_url, transport=transport, timeout=timeout)
        # No default headers (Accept-Encoding, User-Agent...): forward the caller's, not httpx's.
        client.headers.clear()
        return client

    def start(self) -> None:
        if not self.settings.spawn:
            return
        binary = shutil.which(self.settings.backend_bin) or self.settings.backend_bin
        env = dict(os.environ)
        if self.uds:
            env["UNIX_SOCKET"] = self.uds
        else:
            env.update(HOST="127.0.0.1", PORT=str(self.port))
            env.pop("UNIX_SOCKET", None)
        logger.info("starting %s on %s", binary, f"unix:{self.uds}" if self.uds else f"127.0.0.1:{self.port}")
        self.proc = subprocess.Popen(  # stdout/stderr go to the container log
            [binary, *self.settings.backend_args], env=env,
            # Own session: Ctrl+C reaches the gateway only, which then stops the backend in
            # order (drain first) instead of both dying at once.
            start_new_session=True,
            preexec_fn=_die_with_parent if sys.platform.startswith("linux") else None)

    async def wait_healthy(self, client: httpx.AsyncClient) -> None:
        loop = asyncio.get_running_loop()
        deadline = loop.time() + self.settings.startup_timeout
        while True:
            if self.proc is not None and self.proc.poll() is not None:
                raise RuntimeError(f"{self.settings.backend_bin} exited during startup (code {self.proc.returncode})")
            with contextlib.suppress(httpx.TransportError):
                if (await client.get(self.settings.health_path, timeout=2.0)).status_code == 200:
                    return
            if loop.time() > deadline:
                raise RuntimeError(f"backend not healthy after {self.settings.startup_timeout}s")
            await asyncio.sleep(0.1)

    def watch(self) -> None:
        """The gateway is useless without its backend: if it dies, exit so the orchestrator restarts us."""
        async def _watch(proc: subprocess.Popen) -> None:
            code = await asyncio.to_thread(proc.wait)
            if not self._stopping:
                logger.error("%s exited with code %s; stopping the gateway", self.settings.backend_bin, code)
                observability.stop_log_center()  # os._exit skips every cleanup: ship the line above first
                os._exit(1)

        if self.proc is not None:
            self._watcher = asyncio.create_task(_watch(self.proc))

    async def stop(self) -> None:
        self._stopping = True
        if self.proc is not None and self.proc.poll() is None:
            self.proc.send_signal(signal.SIGTERM)  # Rust drains in-flight requests, then cleans up
            try:
                await asyncio.to_thread(self.proc.wait, self.settings.shutdown_grace)
            except subprocess.TimeoutExpired:
                logger.warning("%s did not stop in %ss; killing it", self.settings.backend_bin, self.settings.shutdown_grace)
                self.proc.kill()
                await asyncio.to_thread(self.proc.wait)
        if self._watcher:
            self._watcher.cancel()
        if self._tmpdir:
            shutil.rmtree(self._tmpdir, ignore_errors=True)
