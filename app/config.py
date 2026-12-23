"""Gateway settings, all from the environment."""
from __future__ import annotations

import os
from dataclasses import dataclass, field


def _float(name: str, default: float) -> float:
    value = os.getenv(name, "").strip()
    return float(value) if value else default


def _str(name: str, default: str = "") -> str:
    return os.getenv(name, "").strip() or default


def _flag(name: str, default: bool) -> bool:
    """Same spellings as the Rust side: 1 / true / yes / on, any case."""
    value = os.getenv(name, "").strip().lower()
    return value in ("1", "true", "yes", "on") if value else default


def _level(name: str, default: str) -> str:
    value = _str(name, default).upper()
    return {"WARN": "WARNING", "FATAL": "CRITICAL"}.get(value, value)


@dataclass(frozen=True)
class Settings:
    """
    RUST_BACKEND_URL              use this running backend; spawn nothing (http://127.0.0.1:8001)
    RUST_BACKEND_BIN              binary to spawn (default: example-api)
    RUST_BACKEND_ARGS             extra arguments for it, space-separated
    RUST_BACKEND_TRANSPORT        uds (default on Unix) | tcp
    RUST_BACKEND_PORT             tcp port for the spawned binary (default 0 = any free port)
    RUST_BACKEND_HEALTH_PATH      readiness probe (default /healthz)
    RUST_BACKEND_STARTUP_TIMEOUT  seconds to wait for the probe (default 60)
    RUST_BACKEND_SHUTDOWN_GRACE   seconds between SIGTERM and SIGKILL (default 25)
    GATEWAY_CONNECT_TIMEOUT       seconds to open a backend connection (default 5)
    GATEWAY_PROXY_TIMEOUT         seconds to wait for each read from the backend (default 60;
                                  Rust enforces the real request deadline and answers 504)
    GATEWAY_MAX_KEEPALIVE         idle backend connections kept open (default 200)
    GATEWAY_ACCESS_LOG            also keep uvicorn's access log (default false: Rust logs it)
    BODY_LIMIT_BYTES              largest request body (default 2 MiB, 0 = no limit). The same
                                  variable sets the Rust limit: the gateway answers 413 itself,
                                  before the body reaches Rust, because a backend that rejects
                                  a body mid-upload resets the connection and the 413 is lost.

    Log center (the gateway's own records; Rust ships its own, see app/observability.py):
    ENABLE_LOG_CENTER, ELK_LOG_NODE, ELK_LOG_INDEX_PREFIX (default logs-<service>), ELK_LOG_USER,
    ELK_LOG_PASSWORD, ELK_LOG_LEVEL (default ERROR), ELK_LOG_VERIFY_SSL (default true).
    The service name is ELASTIC_APM_SERVICE_NAME, else SERVICE_NAME; the environment APP_ENV.
    """

    backend_url: str = field(default_factory=lambda: _str("RUST_BACKEND_URL"))
    backend_bin: str = field(default_factory=lambda: _str("RUST_BACKEND_BIN", "example-api"))
    backend_args: tuple[str, ...] = field(default_factory=lambda: tuple(_str("RUST_BACKEND_ARGS").split()))
    transport: str = field(
        default_factory=lambda: _str("RUST_BACKEND_TRANSPORT", "uds" if hasattr(os, "fork") else "tcp").lower())
    backend_port: int = field(default_factory=lambda: int(_float("RUST_BACKEND_PORT", 0)))
    health_path: str = field(default_factory=lambda: _str("RUST_BACKEND_HEALTH_PATH", "/healthz"))
    startup_timeout: float = field(default_factory=lambda: _float("RUST_BACKEND_STARTUP_TIMEOUT", 60.0))
    shutdown_grace: float = field(default_factory=lambda: _float("RUST_BACKEND_SHUTDOWN_GRACE", 25.0))
    connect_timeout: float = field(default_factory=lambda: _float("GATEWAY_CONNECT_TIMEOUT", 5.0))
    proxy_timeout: float = field(default_factory=lambda: _float("GATEWAY_PROXY_TIMEOUT", 60.0))
    max_keepalive: int = field(default_factory=lambda: int(_float("GATEWAY_MAX_KEEPALIVE", 200)))
    access_log: bool = field(
        default_factory=lambda: _str("GATEWAY_ACCESS_LOG", "false").lower() in ("1", "true", "yes", "on"))
    body_limit: int = field(default_factory=lambda: int(_float("BODY_LIMIT_BYTES", 2 * 1024 * 1024)))

    service_name: str = field(
        default_factory=lambda: _str("ELASTIC_APM_SERVICE_NAME") or _str("SERVICE_NAME", "prf-service"))
    environment: str = field(default_factory=lambda: _str("APP_ENV", "local"))
    log_center_enabled: bool = field(default_factory=lambda: _flag("ENABLE_LOG_CENTER", False))
    elk_log_node: str = field(default_factory=lambda: _str("ELK_LOG_NODE"))
    elk_log_index_prefix: str = field(default_factory=lambda: _str("ELK_LOG_INDEX_PREFIX"))
    elk_log_user: str = field(default_factory=lambda: _str("ELK_LOG_USER"))
    elk_log_password: str = field(default_factory=lambda: os.getenv("ELK_LOG_PASSWORD", ""), repr=False)
    elk_log_level: str = field(default_factory=lambda: _level("ELK_LOG_LEVEL", "ERROR"))
    elk_log_verify_ssl: bool = field(default_factory=lambda: _flag("ELK_LOG_VERIFY_SSL", True))

    @property
    def spawn(self) -> bool:
        return not self.backend_url

    def __post_init__(self) -> None:
        if self.transport not in ("uds", "tcp"):
            raise ValueError(f"RUST_BACKEND_TRANSPORT must be uds or tcp, not {self.transport!r}")
        if self.elk_log_level not in ("CRITICAL", "ERROR", "WARNING", "INFO", "DEBUG"):
            raise ValueError(f"ELK_LOG_LEVEL must be ERROR, WARNING, INFO or DEBUG, not {self.elk_log_level!r}")
        if not self.elk_log_index_prefix:  # frozen: set the derived default once
            object.__setattr__(self, "elk_log_index_prefix", f"logs-{self.service_name}")
