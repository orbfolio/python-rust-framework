"""uvicorn wrapper around the Rust (axum) service: ``uvicorn app.main:app`` starts the binary named
by ``RUST_BACKEND_BIN`` and streams every request to it unchanged (see the README)."""
