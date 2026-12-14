//! Who is calling: [`ClientIp`] and [`RequestId`].

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::request::Parts;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};

/// The original client's IP: first `X-Forwarded-For` hop (the gateway appends the peer it
/// saw), then `X-Real-IP`, then the socket peer. `None` when none is known (Unix socket with
/// no proxy header).
///
/// Only trust these headers when the service is reachable through your proxies alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientIp(pub Option<IpAddr>);

impl ClientIp {
    pub fn from_parts(parts: &Parts) -> Self {
        let header = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
        let forwarded = header("x-forwarded-for").and_then(|v| v.split(',').next()).and_then(|v| v.trim().parse().ok());
        let real = || header("x-real-ip").and_then(|v| v.trim().parse().ok());
        let peer = || parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
        Self(forwarded.or_else(real).or_else(peer))
    }
}

impl std::fmt::Display for ClientIp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(ip) => ip.fmt(f),
            None => f.write_str("-"),
        }
    }
}

impl<S: Send + Sync> FromRequestParts<S> for ClientIp {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(Self::from_parts(parts))
    }
}

/// The request's `x-request-id` (set by the request-id middleware when the caller sent none).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RequestId(pub String);

impl RequestId {
    pub fn from_parts(parts: &Parts) -> Self {
        Self(
            parts
                .headers
                .get(crate::middleware::REQUEST_ID_HEADER)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_string(),
        )
    }
}

impl<S: Send + Sync> FromRequestParts<S> for RequestId {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(Self::from_parts(parts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;

    fn parts(headers: &[(&str, &str)]) -> Parts {
        let mut builder = Request::builder();
        for (k, v) in headers {
            builder = builder.header(*k, *v);
        }
        builder.body(()).map(|r| r.into_parts().0).unwrap_or_else(|_| Request::new(()).into_parts().0)
    }

    #[test]
    fn first_forwarded_hop_wins() {
        let p = parts(&[("x-forwarded-for", "203.0.113.9, 10.0.0.1"), ("x-real-ip", "10.0.0.2")]);
        assert_eq!(ClientIp::from_parts(&p).to_string(), "203.0.113.9");
        assert_eq!(ClientIp::from_parts(&parts(&[("x-real-ip", "10.0.0.2")])).to_string(), "10.0.0.2");
        assert_eq!(ClientIp::from_parts(&parts(&[])).to_string(), "-");
    }
}
