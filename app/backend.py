"""The Rust process: spawn, wait until healthy, watch, stop."""
from __future__ import annotations

import asyncio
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
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def _die_with_parent() -> None:
    """Linux: SIGTERM the backend if this worker dies without cleaning up (SIGKILL, OOM)."""
    try:
        import ctypes

        ctypes.CDLL("libc.so.6", use_errno=True).prctl(1, signal.SIGTERM)  # PR_SET_PDEATHSIG
    except (OSError, AttributeError):
        pass


class Backend:
    """One Rust process per uvicorn worker (or none, with RUST_BACKEND_URL).

    Over a Unix socket in a private temp dir by default, so several workers never collide
    on a port and nothing else on the host can reach the backend.
    """

    def __init__(self, settings: Settings) -> None:
        self.settings = settings
        self.proc: subprocess.Popen | None = None
        self._tmpdir: str | None = None
        self._watcher: asyncio.Task | None = None
        self._stopping = False

    def client(self) -> httpx.AsyncClient:
        s = self.settings
        limits = httpx.Limits(max_connections=None, max_keepalive_connections=s.max_keepalive)
        timeout = httpx.Timeout(s.proxy_timeout, connect=s.connect_timeout)
        if s.spawn and s.transport == "uds":
            self._tmpdir = tempfile.mkdtemp(prefix="prf-")
            self.uds = os.path.join(self._tmpdir, "backend.sock")
            transport = httpx.AsyncHTTPTransport(uds=self.uds, limits=limits)
            base_url = "http://backend"
        else:
            self.uds = None
            self.port = s.backend_port or _free_port()
            transport = httpx.AsyncHTTPTransport(limits=limits)
            base_url = s.backend_url or f"http://127.0.0.1:{self.port}"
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
        where = f"unix:{self.uds}" if self.uds else f"127.0.0.1:{self.port}"
        logger.info("starting %s on %s", binary, where)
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
            try:
                if (await client.get(self.settings.health_path, timeout=2.0)).status_code == 200:
                    return
            except httpx.TransportError:
                pass
            if loop.time() > deadline:
                raise RuntimeError(f"backend not healthy after {self.settings.startup_timeout}s")
            await asyncio.sleep(0.1)

    def watch(self) -> None:
        """The gateway is useless without its backend: if it dies, exit so the
        orchestrator restarts the container."""
        if self.proc is None:
            return

        async def _watch(proc: subprocess.Popen) -> None:
            code = await asyncio.to_thread(proc.wait)
            if not self._stopping:
                logger.error("%s exited with code %s; stopping the gateway", self.settings.backend_bin, code)
                observability.stop_log_center()  # os._exit skips every cleanup: ship the line above first
                os._exit(1)

        self._watcher = asyncio.create_task(_watch(self.proc))

    async def stop(self) -> None:
        self._stopping = True
        if self.proc is not None and self.proc.poll() is None:
            self.proc.send_signal(signal.SIGTERM)  # Rust drains in-flight requests, then cleans up
            try:
                await asyncio.to_thread(self.proc.wait, self.settings.shutdown_grace)
            except subprocess.TimeoutExpired:
                logger.warning("%s did not stop in %ss; killing it", self.settings.backend_bin,
                               self.settings.shutdown_grace)
                self.proc.kill()
                await asyncio.to_thread(self.proc.wait)
        if self._watcher is not None:
            self._watcher.cancel()
        if self._tmpdir:
            shutil.rmtree(self._tmpdir, ignore_errors=True)
