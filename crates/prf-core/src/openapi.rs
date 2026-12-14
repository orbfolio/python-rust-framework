//! Serves an OpenAPI document with Swagger UI and ReDoc (assets from the jsDelivr CDN).

use crate::error::{ErrorBody, FieldError};
use axum::Router;
use axum::http::header;
use axum::response::{Html, IntoResponse};
use axum::routing::get;
use std::sync::Arc;
use utoipa::openapi::OpenApi;
use utoipa::{PartialSchema, ToSchema};

pub const SPEC_PATH: &str = "/openapi.json";
pub const SWAGGER_PATH: &str = "/docs";
pub const REDOC_PATH: &str = "/redoc";

/// Sets the title and version, and registers the framework's error schemas so handlers can
/// write `(status = 404, body = ErrorBody)`.
pub fn finalize(mut spec: OpenApi, title: &str, version: &str) -> OpenApi {
    spec.info.title = title.to_string();
    spec.info.version = version.to_string();
    let components = spec.components.get_or_insert_with(Default::default);
    components.schemas.insert(ErrorBody::name().into_owned(), ErrorBody::schema());
    components.schemas.insert(FieldError::name().into_owned(), FieldError::schema());
    spec
}

/// `GET /openapi.json`, `GET /docs`, `GET /redoc`.
pub fn router<S: Clone + Send + Sync + 'static>(spec: &OpenApi) -> Router<S> {
    let json: Arc<str> = spec.to_json().unwrap_or_else(|_| "{}".to_string()).into();
    let title = html_escape(&spec.info.title);
    let swagger: Arc<str> = swagger_html(&title).into();
    let redoc: Arc<str> = redoc_html(&title).into();
    Router::new()
        .route(SPEC_PATH, get(move || async move { ([(header::CONTENT_TYPE, "application/json")], json.to_string()) }))
        .route(SWAGGER_PATH, get(move || async move { Html(swagger.to_string()).into_response() }))
        .route(REDOC_PATH, get(move || async move { Html(redoc.to_string()).into_response() }))
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn swagger_html(title: &str) -> String {
    format!(
        r#"<!DOCTYPE html>
<html><head>
<meta charset="utf-8"/><meta name="viewport" content="width=device-width, initial-scale=1">
<link rel="stylesheet" href="https://cdn.jsdelivr.net/npm/swagger-ui-dist@5/swagger-ui.css">
<title>{title} - Swagger UI</title>
</head><body>
<div id="swagger-ui"></div>
<script src="https://cdn.jsdelivr.net/npm/swagger-ui-dist@5/swagger-ui-bundle.js"></script>
<script>
SwaggerUIBundle({{ url: '{SPEC_PATH}', dom_id: '#swagger-ui', deepLinking: true,
  presets: [SwaggerUIBundle.presets.apis, SwaggerUIBundle.SwaggerUIStandalonePreset], layout: 'BaseLayout' }});
</script>
</body></html>"#
    )
}

fn redoc_html(title: &str) -> String {
    format!(
        r#"<!DOCTYPE html>
<html><head>
<meta charset="utf-8"/><meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title} - ReDoc</title>
<style>body {{ margin: 0; padding: 0; }}</style>
</head><body>
<redoc spec-url="{SPEC_PATH}"></redoc>
<script src="https://cdn.jsdelivr.net/npm/redoc@2/bundles/redoc.standalone.js"></script>
</body></html>"#
    )
}
