//! Talking to OpenSearch: one connection object, answers capped in size, and failures turned
//! into something that is safe to show. Nothing here ever returns a header, a credential or a
//! request body, in a value or in an error.

use super::Tuning;
use super::config::{Auth, AuthKind, Secret, Settings};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_ENCODING, CONTENT_TYPE, HeaderValue};
use reqwest::{Method, Url};
use serde::Serialize;
use serde_json::Value;

/// What went wrong, in terms the UI keys its troubleshooting list on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Refused,
    Dns,
    Timeout,
    Tls,
    Unauthorized,
    Forbidden,
    NotFound,
    NotOpensearch,
    RateLimited,
    ServerError,
    VersionTooOld,
    Redirect,
    TooLarge,
    BadRequest,
    PluginMissing,
    Other,
}

/// A failed call, reduced to what may be shown: the HTTP status, OpenSearch's own error type, a
/// short reason with control characters and secrets removed, and a hint in plain words.
#[derive(Clone, Debug, Serialize)]
pub struct Failure {
    pub kind: Kind,
    pub status: Option<u16>,
    pub error_type: String,
    pub reason: String,
    pub hint: String,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self.kind)?;
        if let Some(status) = self.status {
            write!(f, " (HTTP {status})")?;
        }
        if !self.error_type.is_empty() {
            write!(f, ": {}", self.error_type)?;
        }
        Ok(())
    }
}

impl std::error::Error for Failure {}

/// Longest reason shown.
const REASON_MAX: usize = 300;

/// Control characters out, secrets out, cut at `REASON_MAX`.
pub fn clean(text: &str, secrets: &[String]) -> String {
    let mut out: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    for secret in secrets.iter().filter(|s| s.len() >= 3) {
        out = out.replace(secret.as_str(), "***");
    }
    if out.chars().count() > REASON_MAX {
        out = out.chars().take(REASON_MAX).collect::<String>() + "...";
    }
    out.trim().to_owned()
}

pub fn hint(kind: Kind, status: Option<u16>, reason: &str) -> String {
    match kind {
        Kind::Refused => "Nothing is listening at that address and port. Check the address, the port (9200 is the default) and that OpenSearch is running and reachable from this server.".into(),
        Kind::Dns => "The host name does not resolve from this server. Check the spelling, or use an IP address.".into(),
        Kind::Timeout => "The cluster did not answer in time. Check the address, a firewall or proxy in between, and the cluster's load.".into(),
        Kind::Tls => "The server's certificate is not trusted. If your cluster uses a private CA, paste that CA certificate in the CA field. Flowgrid does not offer to skip the check.".into(),
        Kind::Unauthorized => "The cluster did not accept the credentials. Check the user name and password, or the API key.".into(),
        Kind::Forbidden => {
            let permission = reason
                .split_once("no permissions for [")
                .and_then(|(_, rest)| rest.split_once(']'))
                .map(|(p, _)| p);
            match permission {
                Some(p) => format!("The user is signed in but lacks the permission {p}. Add it to the user's role (step 4 of the wizard has a role to copy)."),
                None => "The user is signed in but not allowed to do this. Add the missing permission to the user's role (step 4 of the wizard has a role to copy), or use different credentials for this step.".into(),
            }
        }
        Kind::NotFound => "The cluster has no such path. The address may need a base path, or it is not OpenSearch.".into(),
        Kind::NotOpensearch => "The answer is not from OpenSearch (for example an HTML page or Elasticsearch). Check the address, and that it points at the cluster and not at a login page or proxy.".into(),
        Kind::RateLimited => "The cluster is busy or a circuit breaker tripped. Flowgrid backs off and retries by itself.".into(),
        Kind::ServerError => "The cluster reported an internal error or is unavailable. Flowgrid retries by itself.".into(),
        Kind::VersionTooOld => "This OpenSearch is older than 2.0. Flowgrid targets 2.x and later.".into(),
        Kind::Redirect => "The address answers with a redirect, which Flowgrid does not follow. Use the final address.".into(),
        Kind::TooLarge => "The answer was larger than Flowgrid reads. This is not an OpenSearch API answer.".into(),
        Kind::PluginMissing => "This cluster does not have the plugin that serves this request (index state management, or the security plugin). The step is optional, or the cluster is set up without it.".into(),
        Kind::BadRequest => match status {
            Some(413) => "The cluster refused the request as too large. Lower the batch size.".into(),
            Some(415) => "The cluster does not accept this encoding. Turn gzip off.".into(),
            _ => "The cluster refused the request as malformed or in conflict with what exists.".into(),
        },
        Kind::Other => "The request failed. Check the address and the network path.".into(),
    }
}

pub fn failure(
    kind: Kind,
    status: Option<u16>,
    error_type: &str,
    reason: &str,
    secrets: &[String],
) -> Failure {
    let reason = clean(reason, secrets);
    Failure {
        kind,
        status,
        error_type: clean(error_type, secrets),
        hint: hint(kind, status, &reason),
        reason,
    }
}

/// An answer, whatever its status.
pub struct Reply {
    pub status: u16,
    pub json: Option<Value>,
}

pub struct Body {
    pub bytes: Vec<u8>,
    pub content_type: &'static str,
    pub gzip: bool,
}

impl Body {
    pub fn json(value: &Value) -> Self {
        Self {
            bytes: serde_json::to_vec(value).unwrap_or_default(),
            content_type: "application/json",
            gzip: false,
        }
    }
}

pub struct Conn {
    http: reqwest::Client,
    base: Url,
    auth: Option<HeaderValue>,
    secrets: Vec<String>,
    max_response: usize,
}

/// An `Authorization` value that never shows up in a log.
fn header(auth: &Auth) -> Result<Option<HeaderValue>, Failure> {
    let value = match auth {
        Auth::None => return Ok(None),
        Auth::Basic { username, password } => {
            format!(
                "Basic {}",
                STANDARD.encode(format!("{username}:{}", password.0))
            )
        }
        Auth::ApiKey(key) => format!("ApiKey {}", key.0),
        Auth::Bearer(key) => format!("Bearer {}", key.0),
    };
    let mut value = HeaderValue::from_str(&value).map_err(|_| {
        failure(
            Kind::Other,
            None,
            "",
            "the credentials cannot be sent as a header",
            &[],
        )
    })?;
    value.set_sensitive(true);
    Ok(Some(value))
}

/// The credentials as stored, opened with the master key.
pub fn stored_auth(app: &crate::server::Inner, s: &Settings) -> anyhow::Result<Auth> {
    let secret = match &s.sealed_secret {
        Some(sealed) => Some(String::from_utf8(
            app.key.open(super::SECRET_PURPOSE, sealed)?,
        )?),
        None => None,
    };
    Ok(match (s.auth_kind, secret) {
        (AuthKind::Basic, Some(password)) => Auth::Basic {
            username: s.username.clone(),
            password: Secret(password),
        },
        (AuthKind::ApiKey, Some(key)) => Auth::ApiKey(Secret(key)),
        _ => Auth::None,
    })
}

impl Conn {
    /// `url` is the normalised address from the settings. The proxy variables
    /// (`HTTPS_PROXY`, `HTTP_PROXY`, `NO_PROXY`) apply, except to loopback.
    pub fn new(url: &str, ca_pem: &str, auth: &Auth, tuning: &Tuning) -> Result<Self, Failure> {
        Self::custom(url, ca_pem, auth, tuning, |builder| builder)
    }

    /// The same, with something more said to the HTTP client before it is built.
    pub fn custom(
        url: &str,
        ca_pem: &str,
        auth: &Auth,
        tuning: &Tuning,
        more: impl FnOnce(reqwest::ClientBuilder) -> reqwest::ClientBuilder,
    ) -> Result<Self, Failure> {
        let other = |why: &str| failure(Kind::Other, None, "", why, &[]);
        let base = Url::parse(url).map_err(|_| other("no address is set"))?;
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(tuning.request_timeout)
            .connect_timeout(tuning.connect_timeout)
            .user_agent("flowgrid");
        if crate::net::is_loopback(&base) {
            // A proxy could not reach it, and would be handed the credentials.
            builder = builder.no_proxy();
        }
        if !ca_pem.is_empty() {
            let certs = reqwest::Certificate::from_pem_bundle(ca_pem.as_bytes())
                .map_err(|_| other("the CA certificate cannot be read"))?;
            builder = builder.tls_certs_merge(certs);
        }
        Ok(Self {
            http: more(builder)
                .build()
                .map_err(|_| other("the HTTP client cannot be built"))?,
            base,
            auth: header(auth)?,
            secrets: auth.secrets(),
            max_response: tuning.max_response,
        })
    }

    pub fn secrets(&self) -> &[String] {
        &self.secrets
    }

    fn url(&self, path: &[&str], query: &[(&str, &str)]) -> Url {
        let mut url = self.base.clone();
        if let Ok(mut segments) = url.path_segments_mut() {
            // Each piece is one path segment, escaped: a name can never add a slash.
            segments.pop_if_empty().extend(path);
        }
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        url
    }

    /// One request. `Err` only when no usable HTTP answer came back at all, or it was a
    /// redirect or too large; any status, 4xx and 5xx included, is a `Reply`.
    pub async fn call(
        &self,
        method: Method,
        path: &[&str],
        query: &[(&str, &str)],
        body: Option<Body>,
    ) -> Result<Reply, Failure> {
        let mut request = self
            .http
            .request(method, self.url(path, query))
            .header(ACCEPT, "application/json");
        if let Some(auth) = &self.auth {
            request = request.header(AUTHORIZATION, auth.clone());
        }
        if let Some(body) = body {
            request = request.header(CONTENT_TYPE, body.content_type);
            let bytes = if body.gzip {
                request = request.header(CONTENT_ENCODING, "gzip");
                // Compression takes CPU: not on the async threads.
                let raw = body.bytes;
                tokio::task::spawn_blocking(move || gzip(&raw))
                    .await
                    .map_err(|_| failure(Kind::Other, None, "", "compression failed", &[]))?
            } else {
                body.bytes
            };
            request = request.body(bytes);
        }
        let mut response = request.send().await.map_err(|e| self.transport(&e))?;
        let status = response.status().as_u16();
        if (300..400).contains(&status) {
            return Err(failure(Kind::Redirect, Some(status), "", "", &self.secrets));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| self.transport(&e))? {
            if bytes.len() + chunk.len() > self.max_response {
                return Err(failure(Kind::TooLarge, Some(status), "", "", &self.secrets));
            }
            bytes.extend_from_slice(&chunk);
        }
        let json = serde_json::from_slice(&bytes).ok();
        Ok(Reply { status, json })
    }

    fn transport(&self, error: &reqwest::Error) -> Failure {
        let mut chain = format!("{error} {error:?}");
        let mut source: Option<&dyn std::error::Error> = std::error::Error::source(error);
        while let Some(e) = source {
            chain.push_str(&format!(" {e} {e:?}"));
            source = e.source();
        }
        let chain = chain.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| chain.contains(w));
        let kind = if has(&[
            "certificate",
            "unknownissuer",
            "unknown ca",
            "notvalidforname",
            "invalidcert",
            "handshake",
        ]) {
            Kind::Tls
        } else if error.is_timeout() {
            Kind::Timeout
        } else if has(&[
            "dns error",
            "failed to lookup",
            "name or service not known",
            "no such host",
            "name resolution",
            "nodename nor servname",
        ]) {
            Kind::Dns
        } else if has(&["connection refused", "connect error"]) || error.is_connect() {
            Kind::Refused
        } else {
            Kind::Other
        };
        failure(kind, None, "", "", &self.secrets)
    }

    /// The failure that an unwanted status stands for. The reason is OpenSearch's own, cleaned.
    pub fn fail(&self, reply: &Reply) -> Failure {
        let (error_type, reason) = error_parts(reply.json.as_ref());
        let status = reply.status;
        let kind = match status {
            401 => Kind::Unauthorized,
            403 => Kind::Forbidden,
            404 => Kind::NotFound,
            429 => Kind::RateLimited,
            500..=599 => Kind::ServerError,
            // The security plugin and ISM answer a missing handler with 400 and this text.
            400 if reason.contains("no handler found") => Kind::PluginMissing,
            400..=499 => Kind::BadRequest,
            200..=299 if reply.json.is_none() => Kind::NotOpensearch,
            _ => Kind::Other,
        };
        let mut f = failure(kind, Some(status), &error_type, &reason, &self.secrets);
        // An HTML or plain-text answer is not shown.
        if reply.json.is_none() {
            f.reason.clear();
        }
        f
    }
}

/// `error.type` and `error.reason`, or the plain `error` text.
pub fn error_parts(json: Option<&Value>) -> (String, String) {
    let Some(error) = json.and_then(|j| j.get("error")) else {
        return (String::new(), String::new());
    };
    match error {
        Value::String(text) => (String::new(), text.clone()),
        _ => (
            error
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            error
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        ),
    }
}

pub fn gzip(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let _ = encoder.write_all(bytes);
    encoder.finish().unwrap_or_default()
}
