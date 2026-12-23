"""uvicorn wrapper around the Rust (axum) service.

    uvicorn app.main:app --host 0.0.0.0 --port 8000

starts the Rust binary named by ``RUST_BACKEND_BIN``, waits for its ``/healthz`` and streams
every request to it unchanged. Python answers nothing itself, except 502/503/504/413 when the
backend is unreachable, too slow, or the body is too large (same JSON shape as Rust errors).

    main.py     the ASGI app: lifespan (start/stop the backend) + forward every request
    backend.py  spawn the binary, wait until healthy, watch it, stop it
    proxy.py    stream one request to the backend and its response back
    config.py   settings from the environment
    observability.py  the gateway's own error records to the ELK log center
"""
