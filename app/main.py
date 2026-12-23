"""The ASGI application uvicorn serves: lifespan starts/stops the backend, every HTTP
request is forwarded. Plain ASGI (no FastAPI): one less layer between uvicorn and Rust.

    uvicorn app.main:app --host 0.0.0.0 --port 8000
    uvicorn app.main:create_app --factory ...       # same, built on demand
"""
from __future__ import annotations

import logging

from . import observability
from .backend import Backend
from .config import Settings
from .proxy import error_response, forward

logger = logging.getLogger("gateway")


def create_app(settings: Settings | None = None):
    settings = settings or Settings()
    if not settings.access_log:
        # Rust logs one access line per request (with the request id); uvicorn's would double it.
        logging.getLogger("uvicorn.access").disabled = True
    state: dict = {}

    async def lifespan(receive, send) -> None:
        while True:
            message = await receive()
            if message["type"] == "lifespan.startup":
                observability.start_log_center(settings)
                backend = Backend(settings)
                client = backend.client()
                try:
                    backend.start()
                    await backend.wait_healthy(client)
                    backend.watch()
                except Exception as exc:  # noqa: BLE001 - reported to uvicorn, which exits
                    logger.error("backend failed to start: %s", exc)
                    await backend.stop()
                    await client.aclose()
                    observability.stop_log_center()  # flush the error above
                    await send({"type": "lifespan.startup.failed", "message": str(exc)})
                    return
                state.update(backend=backend, client=client)
                logger.info("backend ready at %s", client.base_url if not backend.uds else f"unix:{backend.uds}")
                await send({"type": "lifespan.startup.complete"})
            elif message["type"] == "lifespan.shutdown":
                if "backend" in state:
                    await state["backend"].stop()
                    await state["client"].aclose()
                observability.stop_log_center()
                await send({"type": "lifespan.shutdown.complete"})
                return

    async def app(scope, receive, send) -> None:
        kind = scope["type"]
        if kind == "http":
            client = state.get("client")
            if client is None:  # lifespan disabled (--lifespan off) or startup not finished
                status, headers, body = error_response(503, "service_unavailable", "Backend not started")
                await send({"type": "http.response.start", "status": status, "headers": headers})
                await send({"type": "http.response.body", "body": body})
                return
            await forward(client, scope, receive, send, settings.body_limit)
        elif kind == "lifespan":
            await lifespan(receive, send)
        elif kind == "websocket":
            await send({"type": "websocket.close", "code": 1011})  # not proxied (yet)

    return app


app = create_app()
