# One image per service: docker build --build-arg SERVICE=example-api -t example-api .
#
# --- build -------------------------------------------------------------------------------
# cargo-chef: `prepare` reduces the workspace to a recipe (manifests + lockfile), `cook`
# builds only the dependencies, so a source-only change reuses the dependency layer.
FROM lukemathwalker/cargo-chef:0.1.78-rust-1.100-bookworm AS chef
WORKDIR /src

FROM chef AS planner
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY services ./services
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS build
ARG SERVICE=example-api
COPY --from=planner /src/recipe.json recipe.json
RUN cargo chef cook --release --locked --recipe-path recipe.json
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY services ./services
RUN cargo build --release --locked -p ${SERVICE} --bin ${SERVICE} \
    && cp target/release/${SERVICE} /service

# --- runtime -----------------------------------------------------------------------------
# uvicorn outside, Rust inside: `uvicorn app.main:app` spawns the binary on a
# private Unix socket and streams every request to it. If the binary dies, uvicorn exits
# and the orchestrator restarts the container.
FROM python:3.12-slim-bookworm
ARG SERVICE=example-api
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 app
WORKDIR /app
COPY requirements.txt ./
RUN pip install --no-cache-dir -r requirements.txt
COPY app ./app
COPY --from=build /service /usr/local/bin/${SERVICE}
ENV RUST_BACKEND_BIN=${SERVICE} \
    LOG_FORMAT=json \
    PYTHONUNBUFFERED=1
USER app
EXPOSE 8000
HEALTHCHECK --interval=15s --timeout=3s --start-period=20s \
    CMD python -c "import urllib.request,sys; sys.exit(urllib.request.urlopen('http://127.0.0.1:8000/healthz').status != 200)"
# One uvicorn worker is enough: the Rust backend uses every core. With --workers N, each
# worker spawns its own backend (own socket, no port clash).
ENTRYPOINT ["uvicorn", "app.main:app", "--host", "0.0.0.0", "--port", "8000"]
