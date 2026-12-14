"""Streams one ASGI HTTP request to the backend and its response back, unchanged."""
from __future__ import annotations

import json
import logging
from typing import AsyncIterator

import httpx

logger = logging.getLogger("gateway")

# Hop-by-hop headers (RFC 9110 §7.6.1): they describe one connection, not the message.
HOP_BY_HOP = frozenset({
    b"connection", b"keep-alive", b"proxy-authenticate", b"proxy-authorization", b"te", b"trailer",
    b"transfer-encoding", b"upgrade", b"host",
})


class ClientDisconnected(Exception):
    pass


class BodyTooLarge(Exception):
    pass


def error_response(status: int, error: str, message: str) -> tuple[int, list[tuple[bytes, bytes]], bytes]:
    """Same shape as prf_core::error::ErrorBody."""
    body = json.dumps({"status_code": status, "error": error, "message": message}).encode()
    return status, [(b"content-type", b"application/json"), (b"content-length", str(len(body)).encode())], body


def _request_headers(scope: dict) -> list[tuple[bytes, bytes]]:
    headers = [(k, v) for k, v in scope["headers"] if k.lower() not in HOP_BY_HOP]
    names = {k.lower() for k, _ in headers}
    client = scope.get("client")
    if client:
        prior = next((v for k, v in headers if k == b"x-forwarded-for"), None)
        headers = [(k, v) for k, v in headers if k != b"x-forwarded-for"]
        peer = client[0].encode()
        headers.append((b"x-forwarded-for", prior + b", " + peer if prior else peer))
    if b"x-forwarded-proto" not in names:
        headers.append((b"x-forwarded-proto", scope.get("scheme", "http").encode()))
    host = next((v for k, v in scope["headers"] if k == b"host"), None)
    if host and b"x-forwarded-host" not in names:
        headers.append((b"x-forwarded-host", host))
    return headers


async def _body(receive, first: bytes, limit: int) -> AsyncIterator[bytes]:
    seen = len(first)
    if first:
        yield first
    while True:
        message = await receive()
        if message["type"] == "http.disconnect":
            raise ClientDisconnected
        chunk = message.get("body", b"")
        seen += len(chunk)
        if limit and seen > limit:
            raise BodyTooLarge
        if chunk:
            yield chunk
        if not message.get("more_body", False):
            return


def _too_large(limit: int):
    return error_response(413, "payload_too_large", f"Request body exceeds {limit} bytes")


async def forward(client: httpx.AsyncClient, scope: dict, receive, send, body_limit: int = 0) -> None:
    declared = next((v for k, v in scope["headers"] if k == b"content-length"), b"")
    if body_limit and declared.isdigit() and int(declared) > body_limit:
        return await _send_error(send, *_too_large(body_limit))
    # Small bodies (the usual case) go as bytes; a body in several chunks streams through.
    first = await receive()
    if first["type"] == "http.disconnect":
        return
    chunk = first.get("body", b"")
    if body_limit and len(chunk) > body_limit:
        return await _send_error(send, *_too_large(body_limit))
    content = _body(receive, chunk, body_limit) if first.get("more_body", False) else chunk

    path = scope.get("raw_path") or scope["path"].encode()
    query = scope.get("query_string", b"")
    url = httpx.URL(path=path.decode("latin-1"), query=query) if query else httpx.URL(path=path.decode("latin-1"))
    request = client.build_request(scope["method"], url, headers=_request_headers(scope), content=content)
    try:
        upstream = await client.send(request, stream=True)
    except ClientDisconnected:
        return
    except BodyTooLarge:
        return await _send_error(send, *_too_large(body_limit))
    except httpx.TimeoutException:
        return await _send_error(send, *error_response(504, "gateway_timeout", "Backend timed out"))
    except httpx.TransportError as exc:
        logger.error("backend unreachable: %r", exc)
        return await _send_error(send, *error_response(503, "service_unavailable", "Backend unavailable"))

    try:
        # raw headers: duplicates (set-cookie) kept; content-encoding kept, as the body is sent raw.
        headers = [(k, v) for k, v in upstream.headers.raw if k.lower() not in HOP_BY_HOP]
        await send({"type": "http.response.start", "status": upstream.status_code, "headers": headers})
        async for part in upstream.aiter_raw():
            await send({"type": "http.response.body", "body": part, "more_body": True})
        await send({"type": "http.response.body", "body": b"", "more_body": False})
    except httpx.HTTPError as exc:  # backend broke mid-body: nothing sane left to send
        logger.error("backend failed mid-response: %r", exc)
    finally:
        await upstream.aclose()


async def _send_error(send, status: int, headers: list[tuple[bytes, bytes]], body: bytes) -> None:
    await send({"type": "http.response.start", "status": status, "headers": headers})
    await send({"type": "http.response.body", "body": body, "more_body": False})
