//! In-process HTTP client for integration tests (feature `testing`): no socket, no port.

use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tower::ServiceExt;

#[derive(Clone)]
pub struct TestClient {
    router: Router,
}

#[derive(Debug)]
pub struct TestResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl TestResponse {
    #[expect(clippy::panic, reason = "test helper: a wrong body should fail the test loudly")]
    pub fn json<T: DeserializeOwned>(&self) -> T {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("body is not the expected JSON ({e}): {}", String::from_utf8_lossy(&self.body)))
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

macro_rules! verbs {
    ($($name:ident = $method:ident;)*) => {$(
        pub async fn $name(&self, uri: &str) -> TestResponse {
            self.request(Method::$method, uri, None).await
        }
    )*};
    ($($name:ident = $method:ident(json);)*) => {$(
        pub async fn $name<T: Serialize>(&self, uri: &str, body: &T) -> TestResponse {
            self.request(Method::$method, uri, serde_json::to_value(body).ok()).await
        }
    )*};
}

impl TestClient {
    pub fn new(router: Router) -> Self {
        Self { router }
    }

    pub async fn send(&self, request: Request<Body>) -> TestResponse {
        let Ok(response) = self.router.clone().oneshot(request).await;
        let (parts, body) = response.into_parts();
        let body = body.collect().await.map(|b| b.to_bytes()).unwrap_or_default();
        TestResponse { status: parts.status, headers: parts.headers, body }
    }

    pub async fn request(&self, method: Method, uri: &str, body: Option<serde_json::Value>) -> TestResponse {
        let builder = Request::builder().method(method).uri(uri);
        let request = match body {
            Some(json) => builder.header(header::CONTENT_TYPE, "application/json").body(Body::from(json.to_string())),
            None => builder.body(Body::empty()),
        };
        self.send(request.unwrap_or_default()).await
    }

    verbs! { get = GET; delete = DELETE; }
    verbs! { post_json = POST(json); put_json = PUT(json); patch_json = PATCH(json); }
}
