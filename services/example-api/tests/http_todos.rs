//! End-to-end through the real router and middleware stack, in process.
#![expect(clippy::expect_used, reason = "test set-up: a broken default config should fail the test")]

use example_api::config::AppConfig;
use example_api::modules::todos::schemas::Todo;
use example_api::state::AppState;
use prf_core::error::ErrorBody;
use prf_core::extract::Page;
use prf_core::testing::TestClient;
use serde_json::{Value, json};

async fn client() -> TestClient {
    let config = AppConfig::from_env().expect("default config");
    TestClient::new(example_api::build_app(AppState::new(config).await.expect("state")))
}

#[tokio::test]
async fn crud_round_trip() {
    let client = client().await;
    let created = client.post_json("/api/v1/todos", &json!({"title": "  first  "})).await;
    assert_eq!(created.status, 201, "{}", created.text());
    let todo: Todo = created.json();
    assert_eq!((todo.title.as_str(), todo.done), ("first", false));

    let fetched: Todo = client.get(&format!("/api/v1/todos/{}", todo.id)).await.json();
    assert_eq!(fetched, todo);

    let updated = client.patch_json(&format!("/api/v1/todos/{}", todo.id), &json!({"done": true})).await;
    assert_eq!(updated.status, 200);
    assert!(updated.json::<Todo>().done);

    assert_eq!(client.delete(&format!("/api/v1/todos/{}", todo.id)).await.status, 204);
    let gone = client.get(&format!("/api/v1/todos/{}", todo.id)).await;
    assert_eq!(gone.status, 404);
    assert_eq!(gone.json::<ErrorBody>().error, "not_found");
}

#[tokio::test]
async fn pagination() {
    let client = client().await;
    for i in 0..5 {
        assert_eq!(client.post_json("/api/v1/todos", &json!({"title": format!("t{i}")})).await.status, 201);
    }
    let page: Page<Todo> = client.get("/api/v1/todos?page=2&page_size=2").await.json();
    assert_eq!((page.total, page.page, page.items.len()), (5, 2, 2));

    let bad = client.get("/api/v1/todos?page=0&page_size=1000").await;
    assert_eq!(bad.status, 422);
    let locs: Vec<String> = bad.json::<ErrorBody>().details.into_iter().map(|d| d.loc).collect();
    assert_eq!(locs, ["query.page", "query.page_size"]);

    assert_eq!(client.get("/api/v1/todos?page=abc").await.status, 422);
}

#[tokio::test]
async fn validation_and_conflicts() {
    let client = client().await;
    let empty = client.post_json("/api/v1/todos", &json!({"title": "   "})).await;
    assert_eq!(empty.status, 422);
    assert_eq!(empty.json::<ErrorBody>().details[0].loc, "body.title");

    let missing = client.post_json("/api/v1/todos", &json!({})).await;
    assert_eq!(missing.status, 422, "{}", missing.text());

    let unknown_field = client.post_json("/api/v1/todos", &json!({"title": "x", "nope": 1})).await;
    assert_eq!(unknown_field.status, 422);

    assert_eq!(client.post_json("/api/v1/todos", &json!({"title": "Same"})).await.status, 201);
    let dup = client.post_json("/api/v1/todos", &json!({"title": "same"})).await;
    assert_eq!(dup.status, 409);
    assert_eq!(dup.json::<ErrorBody>().error, "conflict");

    let bad_id = client.get("/api/v1/todos/not-a-uuid").await;
    assert_eq!(bad_id.status, 422);
    assert_eq!(bad_id.json::<ErrorBody>().details[0].loc, "path");
}

#[tokio::test]
async fn framework_routes_and_errors() {
    let client = client().await;
    let health = client.get("/healthz").await;
    assert_eq!(health.json::<Value>(), json!({"status": "ok"}));

    let spec: Value = client.get("/openapi.json").await.json();
    assert!(spec["paths"]["/api/v1/todos"]["post"].is_object(), "{spec}");
    assert!(spec["paths"]["/api/v1/todos/{id}"]["patch"].is_object());
    assert!(spec["components"]["schemas"]["ErrorBody"].is_object());
    assert_eq!(client.get("/docs").await.status, 200);

    let missing = client.get("/no/such/route").await;
    assert_eq!((missing.status.as_u16(), missing.json::<ErrorBody>().error.as_str()), (404, "not_found"));
    let wrong_method = client.request(axum::http::Method::PUT, "/healthz", None).await;
    assert_eq!(wrong_method.status, 405);
    assert_eq!(wrong_method.json::<ErrorBody>().error, "method_not_allowed");

    let index: Value = client.get("/").await.json();
    assert_eq!(index["service"], "example-api");
}

#[tokio::test]
async fn request_id_is_generated_or_echoed() {
    let client = client().await;
    let generated = client.get("/healthz").await;
    assert_eq!(generated.headers["x-request-id"].len(), 36);

    let request = axum::http::Request::builder()
        .uri("/healthz")
        .header("x-request-id", "abc-123")
        .body(axum::body::Body::empty())
        .expect("request");
    assert_eq!(client.send(request).await.headers["x-request-id"], "abc-123");
}
