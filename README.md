# python-rust-framework

A shared backend framework: **logic written in Rust (axum 0.8)**, wrapped on the outside by **uvicorn (Python)**.
It contains no project-specific business logic: each new repo only needs to write its own business modules.

```
client ──HTTP──▶ uvicorn (app/, Python) ──Unix socket──▶ Rust binary (axum + prf-core)
                 │ spawns the binary, waits for /healthz          │ routing, validation, handling, logging,
                 │ streams requests/responses untouched           │ timeouts, JSON errors, OpenAPI
                 │ backend dies → uvicorn exits (container restarts)│ SIGTERM → drain, then stop
```

- Python **does no processing**: it only starts the binary and forwards requests. All APIs, validation, Swagger and logging live in Rust.
- By default the gateway talks to Rust over a **per-worker Unix socket**: no port conflicts, and the backend cannot be reached directly from outside.
- The deploy command is always: `uvicorn app.main:app --host 0.0.0.0 --port 8000`. The `app/` directory is the outer uvicorn layer.

## Directory layout

```
.
├── Cargo.toml                  # workspace: shared dependency versions, lints, release profile
├── crates/
│   └── prf-core/               # Framework CORE, reused by every service (no business logic)
│       └── src/
│           ├── config.rs       # load .env, typed env reading, env_config! macro
│           ├── error.rs        # AppError → uniform JSON error
│           ├── extract/        # ValidJson / ValidQuery / ValidPath, Pagination, ClientIp, RequestId
│           ├── middleware/     # request id, access log, timeout, CORS, gzip, body limit, panic catching
│           ├── openapi.rs      # /openapi.json, /docs (Swagger), /redoc
│           ├── health.rs       # /healthz
│           ├── server.rs       # bind TCP or Unix socket, graceful shutdown
│           ├── telemetry.rs    # tracing: text or JSON
│           └── testing.rs      # in-process TestClient for a Router (feature "testing")
├── services/
│   └── example-api/            # SAMPLE SERVICE using the axum layout (copy it to create a new service)
│       ├── src/
│       │   ├── main.rs         # startup only: config → logging → state → serve → cleanup
│       │   ├── lib.rs          # build_app(state): router + middleware (reused by tests)
│       │   ├── config.rs       # AppConfig: all configuration, read from env
│       │   ├── state.rs        # AppState: shared clients/pools/services, created once
│       │   ├── routes.rs       # root router: /, /healthz, docs, /api/v1/<module>
│       │   └── modules/        # ONE DIRECTORY PER FEATURE
│       │       └── todos/
│       │           ├── handlers.rs    # HTTP: take input, call service, return response (+ OpenAPI)
│       │           ├── schemas.rs     # request/response DTOs + validation rules
│       │           ├── service.rs     # business logic, no HTTP types
│       │           ├── repository.rs  # storage (in-memory in the sample; a DB in real projects)
│       │           └── error.rs       # module-specific errors → AppError (mapped in one place only)
│       └── tests/              # HTTP tests through the real router, no port needed
├── app/                        # OUTER UVICORN LAYER (Python): uvicorn app.main:app
│   ├── main.py                 # plain ASGI app (no FastAPI): lifespan + forwarding
│   ├── backend.py              # spawn / wait for healthy / monitor / stop the Rust binary
│   ├── proxy.py                # stream request ↔ response, X-Forwarded-* headers
│   └── config.py               # gateway configuration from env
├── requirements.txt            # uvicorn + httpx (for app/ only)
├── requirements-dev.txt        # + pytest
├── tests/test_gateway_e2e.py   # uvicorn app.main:app → real Rust binary
├── scripts/
│   ├── new-service.sh          # create a new service from example-api
│   └── new-module.sh           # create a new module and wire it into the service
├── Dockerfile                  # builds one image per service (ARG SERVICE)
├── Makefile                    # make help
└── .env.example
```

**Principles for scalability and maintainability**

| Layer | May know about | Must not know about |
|---|---|---|
| `handlers.rs` | axum, schemas, service | storage, SQL |
| `service.rs` | schemas, repository, module errors | axum, HTTP status codes |
| `repository.rs` | DB / memory | HTTP, business rules |
| `error.rs` | module errors, `AppError` | maps to HTTP in **one** place only |

- Adding a feature = adding one directory under `modules/`, without touching other modules' files.
- Adding a service = adding one directory under `services/`; all share `prf-core` and the same dependency versions (declared in the root `Cargo.toml`).
- Handlers take only the part of the state they need via `FromRef`: `State(todos): State<TodoService>`.

## Quick start

Requirements: Rust ≥ 1.85, Python ≥ 3.10.

```sh
make venv            # .venv + requirements-dev.txt
make test            # Rust tests + end-to-end tests through uvicorn
make dev             # build example-api and run it behind uvicorn on :8000
```

Open http://localhost:8000/docs (Swagger), http://localhost:8000/redoc, http://localhost:8000/openapi.json.

```sh
curl -X POST localhost:8000/api/v1/todos -H 'content-type: application/json' -d '{"title":"hello"}'
curl 'localhost:8000/api/v1/todos?page=1&page_size=20'
```

Run Rust on its own (without the gateway) for debugging: `make run-rust PORT=8001`.

## Creating new services and modules

```sh
make new-service NAME=orders                  # services/orders (crate + binary "orders")
make new-module SERVICE=orders NAME=invoices  # modules/invoices + tests, auto-wired into mod.rs and state.rs
cargo test -p orders
make dev SERVICE=orders
```

`new-module.sh` inserts code at the `// prf:...` marker lines in `modules/mod.rs` and `state.rs`, so **do not delete those lines**.
A new service also copies the sample `todos` module; when you no longer need it, delete `modules/todos/`, `tests/http_todos.rs` and the lines referring to `todos` in `state.rs`, `config.rs`, `modules/mod.rs` and `routes.rs`.

### Writing an endpoint

```rust
// modules/<name>/handlers.rs
#[utoipa::path(post, path = "/orders", tag = TAG, request_body = CreateOrder,
    responses((status = 201, body = Order), (status = 422, body = ErrorBody)))]
pub async fn create(
    State(orders): State<OrderService>,
    ValidJson(input): ValidJson<CreateOrder>,     // bad JSON / missing field / Validate failure → 422
) -> AppResult<(StatusCode, Json<Order>)> {
    Ok((StatusCode::CREATED, Json(orders.create(input).await?)))   // OrderError → AppError via From
}

// modules/<name>/schemas.rs
impl Validate for CreateOrder {
    fn validate(&self) -> Result<(), Vec<FieldError>> {
        let mut checks = Checks::new("body");
        checks.check(self.quantity > 0, "quantity", "must be positive");
        checks.finish()
    }
}
```

Then register it in the module's `mod.rs`: `.routes(routes!(handlers::create))`. Routes and OpenAPI docs are generated together.

### Adding configuration

```rust
// config.rs
env_config! {
    AppConfig { /* ... */ billing: BillingConfig = BillingConfig::from_env()?, }
    BillingConfig {
        url: String = env::string("BILLING_URL", "http://localhost:9000"),
        timeout: Duration = env::secs("BILLING_TIMEOUT_SECONDS", 2.0)?,
    }
}
```

A value of the wrong type (e.g. `BILLING_TIMEOUT_SECONDS=abc`) makes the service **stop immediately at startup**, reporting the exact variable name.

## What prf-core provides

| Component | How to use it |
|---|---|
| `AppError` / `AppResult<T>` | Handlers return `AppResult<T>`; every error has the same JSON shape |
| `ValidJson<T>`, `ValidQuery<T>`, `ValidPath<T>` | Deserialize + `Validate`; errors → 422 with `loc` (`body.title`, `query.page`, `path`) |
| `Pagination` + `Page<T>` | `?page=&page_size=` (1..=100) → `{items, page, page_size, total}` |
| `ClientIp`, `RequestId` | Real client IP (from the `X-Forwarded-For` added by the gateway), request id |
| `middleware::apply` | Request id, access log, panic catching (500 JSON), CORS, gzip, body limit, timeout (504) |
| `openapi::{finalize, router}` | `/openapi.json`, `/docs`, `/redoc` from `#[utoipa::path]` annotations |
| `health::router` | `GET /healthz` → `{"status":"ok"}` |
| `server::serve` | Bind TCP or `UNIX_SOCKET`, drain requests on SIGTERM/Ctrl+C |
| `telemetry::init` | `LOG_FORMAT=text\|json`, every request log line carries `request_id` |
| `testing::TestClient` | Call the router in-process: `client.post_json(...)`, `res.json::<T>()` |

**Error shape** (both Rust and the gateway return exactly this shape):

```json
{"status_code": 422, "error": "validation_error", "message": "Validation failed",
 "details": [{"loc": "body.title", "message": "must not be empty"}]}
```

`AppError::Internal` (any `anyhow::Error`, including via `?`) is logged in full but only returns `"Internal Server Error"`, leaking no details.

## Configuration (env)

See the full list in [.env.example](.env.example). `ENV_FILE` selects the env file (default `.env`); variables already set in the environment take precedence over the file.

| Variable | Default | Meaning |
|---|---|---|
| `LOG_LEVEL` / `RUST_LOG` | `info` | Log level / full tracing filter |
| `LOG_FORMAT` | `text` (`json` in Docker) | Log format |
| `REQUEST_TIMEOUT_SECONDS` | `30` | Exceeded → 504; `0` = disabled |
| `BODY_LIMIT_BYTES` | `2097152` | Larger bodies → 413 (read by both Rust and the gateway) |
| `CORS_ORIGINS` | empty (disabled) | List of origins, `*` = any origin |
| `COMPRESSION` | `true` | Gzip compression when the client sends `Accept-Encoding` |
| `ACCESS_LOG_SKIP` | `/healthz` | Paths excluded from the access log |
| `HOST`, `PORT`, `UNIX_SOCKET` | `0.0.0.0`, `8000`, – | Set by the gateway when spawning the binary |
| `RUST_BACKEND_BIN` | `example-api` | Binary the gateway spawns |
| `RUST_BACKEND_URL` | – | Use an already running backend instead of spawning one |
| `RUST_BACKEND_TRANSPORT` | `uds` | `uds` (Unix socket) or `tcp` |
| `RUST_BACKEND_STARTUP_TIMEOUT` | `60` | Seconds to wait for `/healthz` at startup |
| `RUST_BACKEND_SHUTDOWN_GRACE` | `25` | Time from SIGTERM to SIGKILL |
| `GATEWAY_PROXY_TIMEOUT` | `60` | Timeout for each read from the backend (Rust enforces the real timeout) |
| `GATEWAY_ACCESS_LOG` | `false` | Also enable uvicorn's access log (Rust already logs by default) |

## Using the framework in another repo

**Option 1: use this repo as a template (simplest).** Copy/fork the whole repo, run `make new-service NAME=<name>`, delete `services/example-api` if you don't need it, then write your modules.

**Option 2: use it as a library from git.** The other repo contains only its own services:

```toml
# Cargo.toml of the other repo
[dependencies]
prf-core = { git = "<this repo's url>", tag = "v0.1.0" }
axum = { version = "0.8", features = ["macros"] }
utoipa = { version = "5", features = ["axum_extras"] }
utoipa-axum = "0.2"

[dev-dependencies]
prf-core = { git = "<this repo's url>", tag = "v0.1.0", features = ["testing"] }
```

Then copy into that repo:
- the `app/` directory and `requirements.txt` (the uvicorn layer, no changes needed: the binary is selected with `RUST_BACKEND_BIN`);
- `services/example-api/src` as the `src/` skeleton;
- the `Dockerfile` (adjust the `COPY crates` / `COPY services` lines to match that repo's layout).

## Docker

```sh
make docker SERVICE=example-api
docker run --env-file .env -p 8000:8000 example-api
```

The image runs `uvicorn app.main:app --host 0.0.0.0 --port 8000` as a non-root user, with JSON logs and a `HEALTHCHECK` that calls `/healthz`.
**One uvicorn worker** is enough: the Rust binary already uses all cores. If you run `--workers N`, each worker spawns its own backend (each with its own socket, no port conflicts).

## Tests

| Command | What it checks |
|---|---|
| `make test-rust` | Core unit tests + service HTTP tests through the real router (no port opened) |
| `make test-gateway` | `uvicorn app.main:app` → real binary, over both Unix socket and TCP: CRUD, headers, gzip, large bodies, backend crash, missing binary |
| `make lint` | `rustfmt --check` + `clippy -D warnings` |

## Current limitations

- **WebSockets are not forwarded yet**: the gateway closes WebSocket connections with code 1011.
- The gateway itself returns 413 when the body exceeds `BODY_LIMIT_BYTES`. Reason: if Rust rejected the body midway through an upload, the connection would be reset and the client would get 503 instead of 413. Other cases where Rust responds early to a large upload (e.g. 401 before reading the body) can still hit this behavior.
- No built-in OpenTelemetry/APM, DB pool or Kafka yet: add them to each service's `AppState` (a cleanup hook already exists in `AppState::shutdown`).

Design decisions and their rationale: [docs/DECISIONS.md](docs/DECISIONS.md).
