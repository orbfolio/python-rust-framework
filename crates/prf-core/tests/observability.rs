//! APM and the log center against local stand-ins for APM Server and Elasticsearch.
//!
//! One test in its own binary: the subscriber is process-global, so it is installed once.

#![allow(clippy::unwrap_used)] // the fake servers below are test code too

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::routing::get;
use prf_core::config::{ApmConfig, HttpConfig, LogCenterConfig, LogConfig, Secret};
use prf_core::error::AppError;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;
use tower::ServiceExt;

struct Captured {
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Captured {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// An HTTP/1.1 server that answers every request with `reply` and reports what it got.
fn fake_server(reply: &'static str) -> (String, Receiver<Captured>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                let path = line.split_whitespace().nth(1).unwrap_or_default().to_string();
                let mut headers = Vec::new();
                loop {
                    let mut h = String::new();
                    reader.read_line(&mut h).unwrap();
                    let h = h.trim_end();
                    if h.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        headers.push((k.trim().to_string(), v.trim().to_string()));
                    }
                }
                let len = headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.parse().ok())
                    .unwrap_or(0);
                let mut body = vec![0; len];
                reader.read_exact(&mut body).unwrap();
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{reply}",
                    reply.len()
                );
                stream.write_all(response.as_bytes()).unwrap();
                let _ = tx.send(Captured { path, headers, body });
            }
        }
    });
    (url, rx)
}

#[tokio::test(flavor = "multi_thread")]
async fn ships_traces_and_error_logs() {
    let (es_url, es) = fake_server(r#"{"errors":false,"items":[]}"#);
    let (apm_url, apm) = fake_server("{}");
    let config = LogConfig {
        level: "warn".into(),
        format: "text".into(),
        apm: ApmConfig {
            enabled: true,
            server_url: Some(apm_url),
            service_name: "obs-test".into(),
            secret_token: Some(Secret("apm-token".into())),
            environment: "test".into(),
        },
        log_center: LogCenterConfig {
            enabled: true,
            node: Some(es_url),
            index_prefix: "logs-test".into(),
            user: Some("dev".into()),
            password: Some(Secret("pw".into())),
            level: tracing::Level::ERROR,
            verify_ssl: false,
            service_name: "obs-test".into(),
            environment: "test".into(),
        },
    };
    assert!(!format!("{config:?}").contains("apm-token"), "secrets stay out of Debug");
    let telemetry = prf_core::telemetry::init(&config).unwrap();
    assert!(telemetry.apm_enabled() && telemetry.log_center_enabled());

    let router = Router::new().route(
        "/boom/{id}",
        get(|| async {
            tracing::warn!("below the shipping level");
            Err::<(), _>(AppError::internal("database is on fire"))
        }),
    );
    let app = prf_core::middleware::apply(router, &HttpConfig::from_env().unwrap());
    let request = Request::get("/boom/7")
        .header("x-request-id", "req-123")
        .header("traceparent", "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01")
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);

    tokio::task::spawn_blocking(move || telemetry.shutdown()).await.unwrap();

    // Log center: one bulk request, the error only, carrying the request and trace ids.
    let bulk = es.recv_timeout(Duration::from_secs(5)).expect("no request reached the log node");
    assert_eq!(bulk.path, "/_bulk");
    assert_eq!(bulk.header("authorization"), Some("Basic ZGV2OnB3")); // dev:pw
    let lines: Vec<serde_json::Value> =
        String::from_utf8(bulk.body).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 2, "one action + one document: {lines:?}");
    let index = lines[0]["create"]["_index"].as_str().unwrap();
    assert!(index.starts_with("logs-test-") && index.len() == "logs-test-2026.01.01".len(), "{index}");
    let doc = &lines[1];
    assert_eq!(doc["level"], "ERROR");
    assert!(doc["message"].as_str().unwrap().contains("database is on fire"));
    assert_eq!(doc["service"], "obs-test");
    assert_eq!(doc["environment"], "test");
    assert_eq!(doc["request_id"], "req-123");
    assert_eq!(doc["trace.id"], "0af7651916cd43dd8448eb211c80319c", "continues the caller's trace");

    // APM: OTLP/HTTP with the secret token; the transaction is named after the route template.
    let traces = apm.recv_timeout(Duration::from_secs(5)).expect("no request reached APM");
    assert_eq!(traces.path, "/v1/traces");
    assert_eq!(traces.header("authorization"), Some("Bearer apm-token"));
    assert_eq!(traces.header("content-type"), Some("application/x-protobuf"));
    let body = String::from_utf8_lossy(&traces.body);
    assert!(body.contains("GET /boom/{id}"), "transaction name missing");
    assert!(body.contains("obs-test"), "service name missing");
}
