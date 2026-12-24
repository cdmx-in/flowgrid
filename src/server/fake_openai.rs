//! A stand-in for an OpenAI-compatible endpoint, on 127.0.0.1: what the tests of the AI assistant
//! talk to. It keeps every request it is sent, and answers as it was told to.

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[derive(Debug)]
pub struct Seen {
    pub path: String,
    pub authorization: Option<String>,
    /// `null` for a request without one.
    pub body: Value,
}

pub struct Behave {
    pub requests: Vec<Seen>,
    /// What the model says.
    pub answer: String,
    pub finish: &'static str,
    /// Every request answers this status, with the request's own body and key in the error, as a
    /// careless proxy does.
    pub status: Option<u16>,
    /// Every request is answered with a redirect here.
    pub redirect: Option<String>,
}

#[derive(Clone)]
pub struct Fake {
    /// `http://127.0.0.1:<port>/v1`
    pub url: String,
    pub state: Arc<Mutex<Behave>>,
}

impl Fake {
    pub fn seen(&self) -> usize {
        self.state.lock().unwrap().requests.len()
    }

    /// The user message of the newest chat request.
    pub fn asked(&self) -> String {
        let state = self.state.lock().unwrap();
        let chat = state.requests.iter().rev();
        chat.filter(|r| r.path.ends_with("/chat/completions"))
            .find_map(|r| r.body["messages"][1]["content"].as_str())
            .unwrap_or_default()
            .to_owned()
    }
}

async fn answer(State(state): State<Arc<Mutex<Behave>>>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    let authorization = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let bytes = axum::body::to_bytes(request.into_body(), 1 << 20)
        .await
        .unwrap_or_default();
    let body: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    let mut s = state.lock().unwrap();
    s.requests.push(Seen {
        path: path.clone(),
        authorization: authorization.clone(),
        body: body.clone(),
    });
    if let Some(to) = &s.redirect {
        return (
            StatusCode::TEMPORARY_REDIRECT,
            [(header::LOCATION, to.clone())],
        )
            .into_response();
    }
    if let Some(status) = s.status {
        let echo = json!({"error": {"message": format!("bad: {body} {authorization:?}")}});
        return Response::builder()
            .status(status)
            .body(Body::from(echo.to_string()))
            .unwrap();
    }
    let reply = if path.ends_with("/models") {
        json!({"data": [{"id": "small"}, {"id": "big"}]})
    } else {
        json!({
            "choices": [{"message": {"content": s.answer}, "finish_reason": s.finish}],
            "usage": {"total_tokens": 42},
        })
    };
    axum::Json(reply).into_response()
}

pub async fn start() -> anyhow::Result<Fake> {
    let state = Arc::new(Mutex::new(Behave {
        requests: Vec::new(),
        answer: "OK".into(),
        finish: "stop",
        status: None,
        redirect: None,
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/v1", listener.local_addr()?);
    let router = Router::new().fallback(answer).with_state(state.clone());
    tokio::spawn(async move { axum::serve(listener, router).await });
    Ok(Fake { url, state })
}
