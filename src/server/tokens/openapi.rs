//! The OpenAPI document, written by hand, embedded in the binary and served without a
//! credential: it holds no secret and no instance data. A test keeps it in step with the
//! route table and with real responses.

use axum::http::header;
use axum::response::{IntoResponse, Response};

pub const SPEC: &str = include_str!("openapi.json");

pub async fn serve() -> Response {
    ([(header::CONTENT_TYPE, "application/json")], SPEC).into_response()
}
