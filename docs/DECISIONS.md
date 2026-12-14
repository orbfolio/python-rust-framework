# Design decisions

## 1. Rust handles everything; Python is only the entry point

uvicorn stays so the deploy command doesn't change (`uvicorn app.main:app --host 0.0.0.0 --port 8000`, code lives in `app/`), but no request handling happens in Python.
If the logic were split across both sides, a bug could live in two places, and logging and timeouts would be duplicated.
As a result, Swagger, validation, access logs and timeouts are all done in Rust; uvicorn turns off its own access log (`GATEWAY_ACCESS_LOG`).

## 2. The gateway is plain ASGI, not FastAPI

The gateway only needs lifespan and a catch-all route, so it has no use for FastAPI's router, validation or OpenAPI.
Dropping FastAPI means fewer dependencies and one less layer on every request.

## 3. Unix socket by default, TCP optional

- Each uvicorn worker gets its own socket in its own temp directory, so `--workers N` never fights over a port.
- Nothing outside the container (or other processes) can call the backend directly and bypass the gateway.
- It avoids the TCP overhead on loopback.

TCP (`RUST_BACKEND_TRANSPORT=tcp`, on a random free port or `RUST_BACKEND_PORT`) is for platforms without Unix sockets, or when you need to call the backend directly.

## 4. Streams pass through untouched

- Responses are forwarded as raw bytes (`aiter_raw`): `content-encoding` and repeated headers (`set-cookie`) are preserved.
- The gateway strips httpx's default headers: the request must go on with the client's headers, not httpx's (otherwise httpx would ask for gzip on the client's behalf).
- A body received in one piece is sent as bytes (with `content-length`); a multi-chunk body is streamed on.
- The gateway adds `X-Forwarded-For`, `X-Forwarded-Proto` and `X-Forwarded-Host`; `ClientIp` in Rust reads them back.

## 5. Process lifecycle

- The binary runs in its own session (`start_new_session`): Ctrl+C reaches only uvicorn, which then sends SIGTERM to Rust in order (Rust finishes draining before it stops).
- `PR_SET_PDEATHSIG` (Linux): if the Python worker is SIGKILLed, Rust still gets SIGTERM instead of being left behind as an orphan.
- If the backend dies unexpectedly, the gateway exits with code 1 so the orchestrator restarts the container. It does not restart the backend internally, because that would hide the failure.

## 6. axum layout: by feature, in layers

`modules/<feature>/{handlers, schemas, service, repository, error}`. Adding a feature never touches another feature's code; HTTP lives only in `handlers.rs`; status codes are decided only in `error.rs`.
`AppState` + `FromRef` let each handler take exactly the part of the state it uses.
`lib.rs::build_app` is used by both `main.rs` and the tests, so tests run the real router with the real middleware.

## 7. One JSON error shape

`{status_code, error, message, details?}` is used for business errors, rejected extractors, 404/405, timeouts, panics, and gateway errors too.
Clients need only one way to handle errors. `Internal` never leaks details.

## 8. OpenAPI generated from code (utoipa)

Routes and their docs are declared in the same place (`#[utoipa::path]` + `routes!`), so they can't drift apart.
Swagger UI / ReDoc load their assets from a CDN: nothing to download at build time, and the binary stays smaller.

## 9. Workspace + `[workspace.dependencies]`

Every service uses the same axum/tokio/serde versions. Upgrading means editing one place.
`Cargo.lock` is committed because these are binaries.
