//! Cursor pagination of lists. A cursor is opaque to the client: the position of the last item
//! it saw, so that new items arriving meanwhile do not shift the next page.
//!
//! The list is the JSON array it always was. The next page is named in two response headers,
//! `X-Next-Cursor` and `Link: <...>; rel="next"` (a relative reference, so that no Host header
//! ends up in a link). No `X-Next-Cursor` means the end.

use super::Fail;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub const MAX: usize = 200;

#[derive(Default, Deserialize)]
pub struct Params {
    limit: Option<String>,
    cursor: Option<String>,
}

impl Params {
    /// `limit`, 1 to 200, or `default`. `None` means the caller gave none and wants everything.
    pub fn limit(&self, default: Option<usize>) -> Result<Option<usize>, Fail> {
        match &self.limit {
            None => Ok(default),
            Some(text) => text
                .parse()
                .ok()
                .filter(|n| (1..=MAX).contains(n))
                .map(Some)
                .ok_or(Fail::Coded(
                    StatusCode::BAD_REQUEST,
                    "invalid_limit",
                    "limit: a number from 1 to 200",
                )),
        }
    }

    pub fn cursor<T: DeserializeOwned>(&self) -> Result<Option<T>, Fail> {
        let bad = || {
            Fail::Coded(
                StatusCode::BAD_REQUEST,
                "invalid_cursor",
                "cursor: not one this server gave out",
            )
        };
        let Some(text) = &self.cursor else {
            return Ok(None);
        };
        if text.len() > 512 {
            return Err(bad());
        }
        let bytes = URL_SAFE_NO_PAD.decode(text).map_err(|_| bad())?;
        serde_json::from_slice(&bytes).map(Some).map_err(|_| bad())
    }
}

/// The headers that name the page after this one, for `path` (without a query).
pub fn next<T: Serialize>(path: &str, limit: usize, after: &T) -> HeaderMap {
    let mut headers = HeaderMap::new();
    if let Ok(json) = serde_json::to_vec(after) {
        let cursor = URL_SAFE_NO_PAD.encode(json);
        let link = format!("<{path}?limit={limit}&cursor={cursor}>; rel=\"next\"");
        for (name, value) in [("x-next-cursor", cursor), ("link", link)] {
            if let Ok(value) = HeaderValue::from_str(&value) {
                headers.insert(name, value);
            }
        }
    }
    headers
}
