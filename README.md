# python-rust-framework

A reusable backend framework: **business logic in Rust (axum 0.8)**, served behind **uvicorn (Python)**.
It contains no project-specific code; each project only adds its own modules.

```
client ──HTTP──▶ uvicorn (app/) ──Unix socket──▶ Rust binary (axum + prf-core)
```

- Python only spawns the Rust binary and streams requests to it. Routing, validation, OpenAPI, logging and errors all live in Rust.
- Each uvicorn worker talks to its own backend over a private Unix socket (no port conflicts, backend not exposed).
- Deploy command is always `uvicorn app.main:app --host 0.0.0.0 --port 8000`.

## Layout

```
crates/prf-core/         # framework core: config, errors, extractors, middleware, OpenAPI, server, testing
services/example-api/    # sample service, copy it to start a new one
  src/modules/<feature>/ # handlers.rs, schemas.rs, service.rs, repository.rs, error.rs
app/                     # uvicorn gateway (plain ASGI): spawn, health-check, proxy
tests/                   # end-to-end tests through uvicorn
scripts/                 # new-service.sh, new-module.sh
```

Layer rules: handlers know HTTP but not storage; services know business rules but not HTTP; repositories know storage only; each module maps its errors to `AppError` in one place.

## Quick start

Requires Rust ≥ 1.85 and Python ≥ 3.10.

```sh
make venv    # create .venv with dev requirements
make test    # Rust tests + gateway end-to-end tests
make dev     # run example-api behind uvicorn on :8000
```

Docs: http://localhost:8000/docs, `/redoc`, `/openapi.json`.

```sh
curl -X POST localhost:8000/api/v1/todos -H 'content-type: application/json' -d '{"title":"hello"}'
```

## New services and modules

```sh
make new-service NAME=orders
make new-module SERVICE=orders NAME=invoices   # wired in via the // prf:... markers (keep them)
make dev SERVICE=orders
```

An endpoint:

```rust
#[utoipa::path(post, path = "/orders", tag = TAG, request_body = CreateOrder,
    responses((status = 201, body = Order), (status = 422, body = ErrorBody)))]
pub async fn create(
    State(orders): State<OrderService>,
    ValidJson(input): ValidJson<CreateOrder>,   // invalid input → 422
) -> AppResult<(StatusCode, Json<Order>)> {
    Ok((StatusCode::CREATED, Json(orders.create(input).await?)))
}
```

Register it with `.routes(routes!(handlers::create))`; the route and its OpenAPI entry are generated together.

## What prf-core provides

- `AppError` / `AppResult<T>`: one JSON error shape everywhere; internal errors are logged, never leaked.
- `ValidJson`, `ValidQuery`, `ValidPath`, `Pagination`, `ClientIp`, `RequestId` extractors.
- Middleware: request id, access log, panic catching, CORS, gzip, body limit, timeout.
- `/docs`, `/redoc`, `/openapi.json`, `/healthz`.
- TCP or Unix socket serving with graceful shutdown; text or JSON logs.
- Elastic APM (one transaction per request, `METHOD /route/{param}`) and the ELK log center, both from env vars; see [Observability](#observability).
- `env_config!` for typed config that fails fast on bad values; `TestClient` for in-process tests.

```json
{"status_code": 422, "error": "validation_error", "message": "Validation failed",
 "details": [{"loc": "body.title", "message": "must not be empty"}]}
```

## Configuration

All variables are listed in [.env.example](.env.example). The most common ones:

| Variable | Default | Purpose |
|---|---|---|
| `LOG_LEVEL`, `LOG_FORMAT` | `info`, `text` | Logging |
| `REQUEST_TIMEOUT_SECONDS` | `30` | 504 after timeout; `0` disables |
| `BODY_LIMIT_BYTES` | `2097152` | 413 above the limit |
| `CORS_ORIGINS` | empty | Allowed origins, `*` for any |
| `RUST_BACKEND_BIN` | `example-api` | Binary the gateway spawns |
| `RUST_BACKEND_URL` | – | Use a running backend instead of spawning |
| `RUST_BACKEND_TRANSPORT` | `uds` | `uds` or `tcp` |
| `ELASTIC_APM_*` | off | Request traces to Elastic APM |
| `ENABLE_LOG_CENTER`, `ELK_LOG_*` | off | Error records to Elasticsearch |

## Observability

Both are off by default, configured only by env vars, and can never fail or slow a request: they queue in memory, drop when full, send from their own thread, and report an unreachable server on stderr at most once a minute.

**Elastic APM** (`ELASTIC_APM_ENABLED`, `ELASTIC_APM_SERVER_URL`, `ELASTIC_APM_SERVICE_NAME`, `ELASTIC_APM_SECRET_TOKEN`): Rust sends traces over OTLP/HTTP, which APM Server accepts natively. Each request is one transaction named after its route template, with status code and errors; an incoming `traceparent` header continues the caller's trace. `tracing` spans opened inside a handler (`#[tracing::instrument]`) show up as its spans.

**Log center** (`ENABLE_LOG_CENTER`, `ELK_LOG_NODE`, `ELK_LOG_INDEX_PREFIX`, `ELK_LOG_USER`, `ELK_LOG_PASSWORD`, `ELK_LOG_LEVEL`, `ELK_LOG_VERIFY_SSL`): every record at `ELK_LOG_LEVEL` and above (default `ERROR`) is indexed into `<prefix>-YYYY.MM.DD` with the `_bulk` API. Rust records carry `request_id`, the span fields and, with APM on, `trace.id` to jump to the transaction in Kibana. The gateway ships its own errors (backend failed to start, died, unreachable) to the same index.

A service's `main.rs` keeps what `telemetry::init` returns and calls `telemetry.shutdown()` after the server stops, so queued records are flushed.

## Using it in another repo

- **As a template:** fork this repo, run `make new-service`, remove `example-api`.
- **As a library:** depend on `prf-core = { git = "<repo url>", tag = "v0.1.0" }`, then copy `app/`, `requirements.txt`, the `Dockerfile` and `services/example-api/src` as a starting point.

## Docker

```sh
make docker SERVICE=example-api
docker run --env-file .env -p 8000:8000 example-api
```

Runs as non-root with JSON logs and a `/healthz` healthcheck. One uvicorn worker is enough, since the Rust binary uses all cores.

## Limitations

- WebSockets are not proxied (closed with code 1011).
- No built-in DB pool or message queue; add them to the service's `AppState`.
- APM covers the Rust service only; the gateway's few milliseconds are not part of the transaction.

Design rationale: [docs/DECISIONS.md](docs/DECISIONS.md).
