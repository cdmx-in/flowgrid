//! The web UI: static files built from `web/` and embedded by `build.rs`. They hold no data,
//! so they need no session. Everything they show comes from `/api/v1`, which does.

use super::Fail;
use axum::extract::Path;
use axum::http::{Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};

static FILES: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/ui_files.rs"));

/// The one page whose form leaves this origin: the hand-off of GitHub's app manifest flow
/// (`/github/handoff`). The UI loads it with a full page load, so that this policy applies. The
/// GitHub page itself is an ordinary page with the ordinary policy.
const GITHUB_POLICY: &str = "default-src 'self'; object-src 'none'; frame-ancestors 'none'; \
                             base-uri 'none'; form-action 'self' https://github.com";

fn file(name: &str) -> Result<Response, Fail> {
    let missing = Fail::Status(StatusCode::NOT_FOUND, "not found");
    let (_, bytes) = FILES.iter().find(|(n, _)| *n == name).ok_or(missing)?;
    let kind = match name.rsplit_once('.').map(|x| x.1) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("woff2") => "font/woff2",
        _ => "text/plain; charset=utf-8",
    };
    Ok(([(header::CONTENT_TYPE, kind)], *bytes).into_response())
}

/// Every page of the UI is the same document. The script picks what to show.
pub async fn shell() -> Result<Response, Fail> {
    file("index.html")
}

/// A path that no route has. A page address gets the app, which says there is no such page and leads
/// back; an address of the API or of a file gets the API's error. 404 either way.
pub async fn missing(method: Method, uri: Uri) -> Result<Response, Fail> {
    let file_or_api = ["/api/", "/assets/", "/install/"]
        .iter()
        .any(|prefix| uri.path().starts_with(prefix));
    if method != Method::GET || file_or_api {
        return Err(Fail::Status(StatusCode::NOT_FOUND, "not found"));
    }
    Ok((StatusCode::NOT_FOUND, file("index.html")?).into_response())
}

pub async fn github_shell() -> Result<Response, Fail> {
    Ok((
        [(header::CONTENT_SECURITY_POLICY, GITHUB_POLICY)],
        file("index.html")?,
    )
        .into_response())
}

pub async fn asset(Path(name): Path<String>) -> Result<Response, Fail> {
    // A lookup in a fixed table: no path on disk is ever built from the name.
    file(&format!("assets/{name}"))
}
