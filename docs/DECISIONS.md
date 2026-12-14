# Quyết định thiết kế

## 1. Rust xử lý tất cả, Python chỉ là cửa vào

uvicorn được giữ lại để lệnh deploy không đổi (`uvicorn app.main:app --host 0.0.0.0 --port 8000`, code nằm trong `app/`), nhưng không xử lý gì trong Python.
Nếu chia logic cho cả hai bên thì một lỗi có thể nằm ở hai nơi, còn log và timeout sẽ bị lặp lại.
Hệ quả: Swagger, validate, access log, timeout đều do Rust làm; uvicorn tắt access log của mình (`GATEWAY_ACCESS_LOG`).

## 2. Gateway là ASGI thuần, không dùng FastAPI

Gateway chỉ cần lifespan và một catch-all, nên không cần router, validate hay OpenAPI của FastAPI.
Bỏ FastAPI thì ít dependency hơn và bớt một lớp xử lý trên mỗi request.

## 3. Unix socket mặc định, TCP là tùy chọn

- Mỗi worker uvicorn có socket riêng trong một thư mục tạm riêng, nên chạy `--workers N` không đụng cổng.
- Bên ngoài container (hay các process khác) không gọi thẳng được vào backend, bỏ qua gateway.
- Bỏ được phần overhead TCP trên loopback.

TCP (`RUST_BACKEND_TRANSPORT=tcp`, cổng trống ngẫu nhiên hoặc `RUST_BACKEND_PORT`) dùng cho nền tảng không có Unix socket hoặc khi cần gọi thẳng backend.

## 4. Stream nguyên vẹn

- Response được chuyển nguyên byte (`aiter_raw`): giữ nguyên `content-encoding` và header trùng tên (`set-cookie`).
- Gateway xóa header mặc định của httpx: request phải đi tiếp với header của client, không phải của httpx (nếu không, httpx sẽ tự xin gzip thay cho client).
- Body nhận trong một lần thì gửi bằng bytes (có `content-length`); body nhiều chunk thì stream tiếp.
- Gateway thêm `X-Forwarded-For`, `X-Forwarded-Proto`, `X-Forwarded-Host`; `ClientIp` trong Rust đọc lại các header này.

## 5. Vòng đời process

- Binary chạy trong session riêng (`start_new_session`): Ctrl+C chỉ đến uvicorn, rồi uvicorn gửi SIGTERM cho Rust theo thứ tự (Rust drain xong mới dừng).
- `PR_SET_PDEATHSIG` (Linux): nếu worker Python bị SIGKILL thì Rust cũng nhận SIGTERM, không bị bỏ lại thành process mồ côi.
- Backend chết ngoài ý muốn thì gateway thoát với mã 1 để orchestrator restart container. Không tự restart backend bên trong, vì như vậy sẽ che mất lỗi.

## 6. Bố cục axum: theo tính năng, chia lớp

`modules/<tính năng>/{handlers, schemas, service, repository, error}`. Thêm tính năng không phải sửa code của tính năng khác; HTTP chỉ nằm trong `handlers.rs`; status code chỉ được quyết định trong `error.rs`.
`AppState` + `FromRef` để mỗi handler lấy đúng phần state nó dùng.
`lib.rs::build_app` được cả `main.rs` và test dùng, nên test chạy đúng router thật kèm middleware thật.

## 7. Một dạng lỗi JSON

`{status_code, error, message, details?}` dùng cho lỗi nghiệp vụ, extractor bị từ chối, 404/405, timeout, panic, và cả lỗi của gateway.
Client chỉ cần một cách xử lý lỗi. `Internal` không bao giờ lộ chi tiết ra ngoài.

## 8. OpenAPI sinh từ code (utoipa)

Route và tài liệu được khai báo cùng một chỗ (`#[utoipa::path]` + `routes!`), nên không bị lệch nhau.
Swagger UI / ReDoc lấy asset từ CDN: không phải tải asset khi build, binary nhỏ hơn.

## 9. Workspace + `[workspace.dependencies]`

Mọi service dùng cùng một version axum/tokio/serde. Nâng version chỉ sửa ở một chỗ.
`Cargo.lock` được commit vì đây là các binary.
