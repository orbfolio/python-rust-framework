"""Gateway settings, all from the environment."""
from __future__ import annotations

import os
from dataclasses import dataclass, field


def _str(name: str, default: str = "") -> str:
    return os.getenv(name, "").strip() or default


def _float(name: str, default: float) -> float:
    return float(_str(name) or default)


def _flag(name: str, default: bool) -> bool:
    """Same spellings as the Rust side: 1 / true / yes / on, any case."""
    value = _str(name).lower()
    return value in ("1", "true", "yes", "on") if value else default


def _level(name: str, default: str) -> str:
    value = _str(name, default).upper()
    return {"WARN": "WARNING", "FATAL": "CRITICAL"}.get(value, value)


def _env(read, *args, **kwargs):
    """A field read from the environment each time a Settings is built."""
    return field(default_factory=lambda: read(*args), **kwargs)


@dataclass(frozen=True)
class Settings:
    """Every variable is described in .env.example. BODY_LIMIT_BYTES also sets the Rust limit:
    the gateway answers 413 itself, before the body reaches Rust, because a backend that rejects
    a body mid-upload resets the connection and the 413 is lost."""

    backend_url: str = _env(_str, "RUST_BACKEND_URL")
    backend_bin: str = _env(_str, "RUST_BACKEND_BIN", "example-api")
    backend_args: tuple[str, ...] = _env(lambda: tuple(_str("RUST_BACKEND_ARGS").split()))
    transport: str = _env(lambda: _str("RUST_BACKEND_TRANSPORT", "uds" if hasattr(os, "fork") else "tcp").lower())
    backend_port: int = _env(lambda: int(_float("RUST_BACKEND_PORT", 0)))
    health_path: str = _env(_str, "RUST_BACKEND_HEALTH_PATH", "/healthz")
    startup_timeout: float = _env(_float, "RUST_BACKEND_STARTUP_TIMEOUT", 60.0)
    shutdown_grace: float = _env(_float, "RUST_BACKEND_SHUTDOWN_GRACE", 25.0)
    connect_timeout: float = _env(_float, "GATEWAY_CONNECT_TIMEOUT", 5.0)
    proxy_timeout: float = _env(_float, "GATEWAY_PROXY_TIMEOUT", 60.0)
    max_keepalive: int = _env(lambda: int(_float("GATEWAY_MAX_KEEPALIVE", 200)))
    access_log: bool = _env(_flag, "GATEWAY_ACCESS_LOG", False)
    body_limit: int = _env(lambda: int(_float("BODY_LIMIT_BYTES", 2 * 1024 * 1024)))

    service_name: str = _env(lambda: _str("ELASTIC_APM_SERVICE_NAME") or _str("SERVICE_NAME", "prf-service"))
    environment: str = _env(_str, "APP_ENV", "local")
    log_center_enabled: bool = _env(_flag, "ENABLE_LOG_CENTER", False)
    elk_log_node: str = _env(_str, "ELK_LOG_NODE")
    elk_log_index_prefix: str = _env(_str, "ELK_LOG_INDEX_PREFIX")
    elk_log_user: str = _env(_str, "ELK_LOG_USER")
    elk_log_password: str = _env(os.getenv, "ELK_LOG_PASSWORD", "", repr=False)
    elk_log_level: str = _env(_level, "ELK_LOG_LEVEL", "ERROR")
    elk_log_verify_ssl: bool = _env(_flag, "ELK_LOG_VERIFY_SSL", True)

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
