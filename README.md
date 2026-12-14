# python-rust-framework

Framework backend dùng chung: **logic viết bằng Rust (axum 0.8)**, phía ngoài bọc bằng **uvicorn (Python)**.
Không chứa nghiệp vụ của dự án nào: mỗi repo mới chỉ cần viết các module nghiệp vụ của mình.

```
client ──HTTP──▶ uvicorn (app/, Python) ──Unix socket──▶ binary Rust (axum + prf-core)
                 │ spawn binary, chờ /healthz                     │ route, validate, xử lý, log,
                 │ stream request/response nguyên vẹn             │ timeout, lỗi JSON, OpenAPI
                 │ backend chết → uvicorn thoát (container restart)│ SIGTERM → drain rồi dừng
```

- Python **không xử lý gì**: chỉ khởi chạy binary và chuyển tiếp request. Mọi API, validate, Swagger, log đều nằm ở Rust.
- Mặc định gateway nói chuyện với Rust qua **Unix socket** riêng của từng worker: không đụng cổng, bên ngoài không gọi thẳng được vào backend.
- Lệnh deploy luôn là: `uvicorn app.main:app --host 0.0.0.0 --port 8000`. Thư mục `app/` chính là lớp uvicorn bọc ngoài.

## Cấu trúc thư mục

```
.
├── Cargo.toml                  # workspace: version dependency dùng chung, lints, profile release
├── crates/
│   └── prf-core/               # LÕI framework, dùng lại cho mọi service (không có nghiệp vụ)
│       └── src/
│           ├── config.rs       # load .env, đọc env có kiểu, macro env_config!
│           ├── error.rs        # AppError → JSON lỗi thống nhất
│           ├── extract/        # ValidJson / ValidQuery / ValidPath, Pagination, ClientIp, RequestId
│           ├── middleware/     # request-id, access log, timeout, CORS, gzip, body limit, chống panic
│           ├── openapi.rs      # /openapi.json, /docs (Swagger), /redoc
│           ├── health.rs       # /healthz
│           ├── server.rs       # bind TCP hoặc Unix socket, graceful shutdown
│           ├── telemetry.rs    # tracing: text hoặc JSON
│           └── testing.rs      # TestClient gọi Router trong process (feature "testing")
├── services/
│   └── example-api/            # SERVICE MẪU theo bố cục axum (copy để tạo service mới)
│       ├── src/
│       │   ├── main.rs         # chỉ khởi động: config → log → state → serve → dọn dẹp
│       │   ├── lib.rs          # build_app(state): router + middleware (test dùng lại)
│       │   ├── config.rs       # AppConfig: mọi cấu hình, đọc từ env
│       │   ├── state.rs        # AppState: client/pool/service dùng chung, tạo 1 lần
│       │   ├── routes.rs       # router gốc: /, /healthz, docs, /api/v1/<module>
│       │   └── modules/        # MỖI TÍNH NĂNG MỘT THƯ MỤC
│       │       └── todos/
│       │           ├── handlers.rs    # HTTP: nhận input, gọi service, trả response (+ OpenAPI)
│       │           ├── schemas.rs     # DTO request/response + luật validate
│       │           ├── service.rs     # nghiệp vụ, không dính kiểu HTTP
│       │           ├── repository.rs  # lưu trữ (in-memory ở mẫu; DB ở dự án thật)
│       │           └── error.rs       # lỗi riêng của module → AppError (chỉ map ở 1 chỗ)
│       └── tests/              # test HTTP qua router thật, không cần mở cổng
├── app/                        # LỚP UVICORN BỌC NGOÀI (Python): uvicorn app.main:app
│   ├── main.py                 # app ASGI thuần (không FastAPI): lifespan + forward
│   ├── backend.py              # spawn / chờ healthy / theo dõi / dừng binary Rust
│   ├── proxy.py                # stream request ↔ response, header X-Forwarded-*
│   └── config.py               # cấu hình gateway từ env
├── requirements.txt            # uvicorn + httpx (chỉ cho app/)
├── requirements-dev.txt        # + pytest
├── tests/test_gateway_e2e.py   # uvicorn app.main:app → binary Rust thật
├── scripts/
│   ├── new-service.sh          # tạo service mới từ example-api
│   └── new-module.sh           # tạo module mới và tự nối vào service
├── Dockerfile                  # build 1 image cho 1 service (ARG SERVICE)
├── Makefile                    # make help
└── .env.example
```

**Nguyên tắc để dễ scale và dễ bảo trì**

| Lớp | Được biết về | Không được biết về |
|---|---|---|
| `handlers.rs` | axum, schemas, service | storage, SQL |
| `service.rs` | schemas, repository, lỗi của module | axum, status code HTTP |
| `repository.rs` | DB / bộ nhớ | HTTP, luật nghiệp vụ |
| `error.rs` | lỗi của module, `AppError` | chỉ map sang HTTP ở **một** chỗ |

- Thêm tính năng = thêm 1 thư mục trong `modules/`, không phải sửa file của module khác.
- Thêm service = thêm 1 thư mục trong `services/`, tất cả dùng chung `prf-core` và cùng version dependency (khai báo ở `Cargo.toml` gốc).
- Handler chỉ lấy đúng phần state nó cần nhờ `FromRef`: `State(todos): State<TodoService>`.

## Bắt đầu nhanh

Yêu cầu: Rust ≥ 1.85, Python ≥ 3.10.

```sh
make venv            # .venv + requirements-dev.txt
make test            # test Rust + test end-to-end qua uvicorn
make dev             # build example-api rồi chạy sau uvicorn ở :8000
```

Mở http://localhost:8000/docs (Swagger), http://localhost:8000/redoc, http://localhost:8000/openapi.json.

```sh
curl -X POST localhost:8000/api/v1/todos -H 'content-type: application/json' -d '{"title":"hello"}'
curl 'localhost:8000/api/v1/todos?page=1&page_size=20'
```

Chạy riêng Rust (không qua gateway) để debug: `make run-rust PORT=8001`.

## Tạo service và module mới

```sh
make new-service NAME=orders                  # services/orders (crate + binary "orders")
make new-module SERVICE=orders NAME=invoices  # modules/invoices + tests, tự nối vào mod.rs và state.rs
cargo test -p orders
make dev SERVICE=orders
```

`new-module.sh` chèn code tại các dòng đánh dấu `// prf:...` trong `modules/mod.rs` và `state.rs`, nên **đừng xóa các dòng đó**.
Service mới copy cả module mẫu `todos`; khi không cần nữa thì xóa `modules/todos/`, `tests/http_todos.rs` và các dòng nhắc đến `todos` trong `state.rs`, `config.rs`, `modules/mod.rs`, `routes.rs`.

### Viết một endpoint

```rust
// modules/<name>/handlers.rs
#[utoipa::path(post, path = "/orders", tag = TAG, request_body = CreateOrder,
    responses((status = 201, body = Order), (status = 422, body = ErrorBody)))]
pub async fn create(
    State(orders): State<OrderService>,
    ValidJson(input): ValidJson<CreateOrder>,     // JSON sai / thiếu field / vi phạm Validate → 422
) -> AppResult<(StatusCode, Json<Order>)> {
    Ok((StatusCode::CREATED, Json(orders.create(input).await?)))   // OrderError → AppError qua From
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

Rồi đăng ký trong `mod.rs` của module: `.routes(routes!(handlers::create))`. Route và tài liệu OpenAPI được sinh cùng nhau.

### Thêm cấu hình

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

Giá trị sai kiểu (ví dụ `BILLING_TIMEOUT_SECONDS=abc`) làm service **dừng ngay khi khởi động** và báo đúng tên biến.

## prf-core cung cấp gì

| Thành phần | Dùng thế nào |
|---|---|
| `AppError` / `AppResult<T>` | Handler trả `AppResult<T>`; mọi lỗi ra cùng một dạng JSON |
| `ValidJson<T>`, `ValidQuery<T>`, `ValidPath<T>` | Deserialize + `Validate`; lỗi → 422 với `loc` (`body.title`, `query.page`, `path`) |
| `Pagination` + `Page<T>` | `?page=&page_size=` (1..=100) → `{items, page, page_size, total}` |
| `ClientIp`, `RequestId` | IP thật (từ `X-Forwarded-For` do gateway thêm), id của request |
| `middleware::apply` | Request id, access log, chống panic (500 JSON), CORS, gzip, giới hạn body, timeout (504) |
| `openapi::{finalize, router}` | `/openapi.json`, `/docs`, `/redoc` từ chú thích `#[utoipa::path]` |
| `health::router` | `GET /healthz` → `{"status":"ok"}` |
| `server::serve` | Bind TCP hoặc `UNIX_SOCKET`, drain request khi nhận SIGTERM/Ctrl+C |
| `telemetry::init` | `LOG_FORMAT=text\|json`, mỗi dòng log của request mang `request_id` |
| `testing::TestClient` | Gọi router trong process: `client.post_json(...)`, `res.json::<T>()` |

**Dạng lỗi** (Rust và gateway đều trả đúng dạng này):

```json
{"status_code": 422, "error": "validation_error", "message": "Validation failed",
 "details": [{"loc": "body.title", "message": "must not be empty"}]}
```

`AppError::Internal` (mọi `anyhow::Error`, kể cả qua `?`) được log đầy đủ nhưng chỉ trả về `"Internal Server Error"`, không lộ chi tiết.

## Cấu hình (env)

Xem đủ trong [.env.example](.env.example). `ENV_FILE` chọn file env (mặc định `.env`); biến đã có sẵn trong môi trường thì được ưu tiên hơn file.

| Biến | Mặc định | Ý nghĩa |
|---|---|---|
| `LOG_LEVEL` / `RUST_LOG` | `info` | Mức log / filter đầy đủ của tracing |
| `LOG_FORMAT` | `text` (`json` trong Docker) | Định dạng log |
| `REQUEST_TIMEOUT_SECONDS` | `30` | Quá hạn → 504; `0` = tắt |
| `BODY_LIMIT_BYTES` | `2097152` | Body lớn hơn → 413 (cả Rust và gateway đọc biến này) |
| `CORS_ORIGINS` | rỗng (tắt) | Danh sách origin, `*` = mọi origin |
| `COMPRESSION` | `true` | Nén gzip khi client gửi `Accept-Encoding` |
| `ACCESS_LOG_SKIP` | `/healthz` | Các path không ghi access log |
| `HOST`, `PORT`, `UNIX_SOCKET` | `0.0.0.0`, `8000`, – | Gateway tự đặt khi spawn binary |
| `RUST_BACKEND_BIN` | `example-api` | Binary gateway sẽ spawn |
| `RUST_BACKEND_URL` | – | Dùng backend đang chạy sẵn, không spawn |
| `RUST_BACKEND_TRANSPORT` | `uds` | `uds` (Unix socket) hoặc `tcp` |
| `RUST_BACKEND_STARTUP_TIMEOUT` | `60` | Số giây chờ `/healthz` lúc khởi động |
| `RUST_BACKEND_SHUTDOWN_GRACE` | `25` | Từ lúc gửi SIGTERM đến SIGKILL |
| `GATEWAY_PROXY_TIMEOUT` | `60` | Thời gian chờ mỗi lần đọc từ backend (Rust tự áp timeout thật) |
| `GATEWAY_ACCESS_LOG` | `false` | Bật thêm access log của uvicorn (mặc định Rust đã log) |

## Dùng framework cho repo khác

**Cách 1: dùng repo này làm khung (đơn giản nhất).** Copy/fork cả repo, chạy `make new-service NAME=<tên>`, xóa `services/example-api` nếu không cần, rồi viết module.

**Cách 2: dùng như thư viện từ git.** Repo khác chỉ chứa service của mình:

```toml
# Cargo.toml của repo khác
[dependencies]
prf-core = { git = "<url repo này>", tag = "v0.1.0" }
axum = { version = "0.8", features = ["macros"] }
utoipa = { version = "5", features = ["axum_extras"] }
utoipa-axum = "0.2"

[dev-dependencies]
prf-core = { git = "<url repo này>", tag = "v0.1.0", features = ["testing"] }
```

Rồi copy sang repo đó:
- thư mục `app/` và `requirements.txt` (lớp uvicorn, không cần sửa gì: binary chọn bằng `RUST_BACKEND_BIN`);
- `services/example-api/src` làm khung `src/`;
- `Dockerfile` (sửa các dòng `COPY crates` / `COPY services` cho đúng cấu trúc của repo đó).

## Docker

```sh
make docker SERVICE=example-api
docker run --env-file .env -p 8000:8000 example-api
```

Image chạy `uvicorn app.main:app --host 0.0.0.0 --port 8000` bằng user không phải root, log JSON, có `HEALTHCHECK` gọi `/healthz`.
Chỉ cần **1 worker uvicorn**: binary Rust đã dùng hết các core. Nếu chạy `--workers N` thì mỗi worker spawn một backend riêng (mỗi cái một socket, không đụng cổng).

## Test

| Lệnh | Kiểm tra |
|---|---|
| `make test-rust` | Unit test của lõi + test HTTP của service qua router thật (không mở cổng) |
| `make test-gateway` | `uvicorn app.main:app` → binary thật, qua cả Unix socket và TCP: CRUD, header, gzip, body lớn, backend chết, thiếu binary |
| `make lint` | `rustfmt --check` + `clippy -D warnings` |

## Giới hạn hiện tại

- **WebSocket chưa được chuyển tiếp**: gateway đóng kết nối WebSocket với mã 1011.
- Gateway tự trả 413 khi body vượt `BODY_LIMIT_BYTES`. Lý do: nếu Rust từ chối body giữa chừng khi upload thì kết nối bị reset và client nhận 503 thay vì 413. Các trường hợp Rust trả lời sớm khác với upload lớn (ví dụ 401 trước khi đọc body) vẫn có thể gặp hiện tượng này.
- Chưa có sẵn OpenTelemetry/APM, DB pool, Kafka: thêm vào `AppState` của từng service (đã có chỗ dọn dẹp trong `AppState::shutdown`).

Các quyết định thiết kế và lý do: [docs/DECISIONS.md](docs/DECISIONS.md).
