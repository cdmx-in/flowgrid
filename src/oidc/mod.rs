//! OpenID Connect, the client's half: discovery, the authorization code flow with PKCE, and the
//! ID token checks. About the little that a relying party needs, written on `aws-lc-rs`,
//! `reqwest` and `serde_json`. The crate `openidconnect` is not used: see TECH_STACK.md.
//!
//! Nothing here touches the database or the request. The server calls it with plain values.

pub mod picture;
pub mod token;

use crate::net::is_loopback;
use aws_lc_rs::{constant_time, digest, rand, rsa, signature};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use reqwest::Url;
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Clock drift allowed on `exp`, `iat` and `nbf`.
pub const SKEW: i64 = 60;
const MAX_DISCOVERY: usize = 64 * 1024;
const MAX_JWKS: usize = 256 * 1024;
const MAX_TOKEN_RESPONSE: usize = 128 * 1024;
const MAX_USERINFO: usize = 64 * 1024;
const MAX_KEYS: usize = 32;

/// Why a step failed. It goes to the audit log and the server log, never to the browser.
/// It is built from fixed text, status codes and host names: nothing from a response body,
/// a token or a secret is ever put in one. The kind, if any, is all the sign-in page is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Why(pub String, pub Option<Kind>);

/// What kind of refusal it is, for the person at the sign-in page. Without one it is a fault in
/// the set-up, which is the admin's to fix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// This person may not come in.
    Access,
    /// The provider gave no verified email address.
    Email,
    /// Another try would do.
    Retry,
}

impl Why {
    /// A fault in the set-up, or anything else the person can do nothing about.
    pub fn new(text: impl Into<String>) -> Self {
        Why(text.into(), None)
    }

    pub fn of(kind: Kind, text: impl Into<String>) -> Self {
        Why(text.into(), Some(kind))
    }
}

impl std::fmt::Display for Why {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

type R<T> = Result<T, Why>;

/// A client secret. It prints as nothing.
pub struct Secret(String);

impl Secret {
    pub fn new(value: String) -> Self {
        Secret(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

pub fn random(bytes: usize) -> anyhow::Result<String> {
    let mut buffer = vec![0u8; bytes];
    rand::fill(&mut buffer).map_err(|_| anyhow::anyhow!("no randomness"))?;
    Ok(URL_SAFE_NO_PAD.encode(buffer))
}

// --- Talking to the provider -------------------------------------------------------------

/// Every call: no redirect followed, a time limit for the whole answer, a size limit on the
/// body, and the system's `HTTPS_PROXY`.
pub struct Http {
    client: reqwest::Client,
    millis: AtomicU64,
}

impl Http {
    pub fn new() -> anyhow::Result<Self> {
        let mut builder = reqwest::Client::builder()
            .user_agent(concat!("flowgrid/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5));
        if cfg!(test) {
            // A developer's proxy settings must not decide what a test reaches.
            builder = builder.no_proxy();
        }
        Ok(Self {
            client: builder.build()?,
            millis: AtomicU64::new(10_000),
        })
    }

    /// For tests.
    #[cfg(test)]
    pub fn set_timeout(&self, time: Duration) {
        self.millis
            .store(time.as_millis() as u64, Ordering::Relaxed);
    }

    async fn send(&self, request: reqwest::RequestBuilder, cap: usize, what: &str) -> R<Vec<u8>> {
        let time = Duration::from_millis(self.millis.load(Ordering::Relaxed));
        let mut response = request.timeout(time).send().await.map_err(|e| {
            let kind = if e.is_timeout() {
                "timed out"
            } else if e.is_connect() {
                "could not connect"
            } else {
                "failed"
            };
            Why::new(format!("{what}: the request {kind}"))
        })?;
        let code = response.status();
        // A redirect is not followed, so it ends here too.
        if !code.is_success() {
            return Err(Why::new(format!("{what}: answered {}", code.as_u16())));
        }
        let too_big = || Why::new(format!("{what}: the answer is larger than {cap} bytes"));
        if response.content_length().is_some_and(|n| n > cap as u64) {
            return Err(too_big());
        }
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| Why::new(format!("{what}: the answer was cut off or too slow")))?
        {
            if body.len() + chunk.len() > cap {
                return Err(too_big());
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }

    async fn get(&self, url: &Url, cap: usize, what: &str) -> R<Vec<u8>> {
        let request = self
            .client
            .get(url.clone())
            .header("accept", "application/json");
        self.send(request, cap, what).await
    }
}

/// An address we may talk to: `https`, or `http` when `loopback_ok` and the host is loopback.
/// Never one with a name and password in it.
fn url_ok(text: &str, loopback_ok: bool, what: &str) -> R<Url> {
    let url = Url::parse(text).map_err(|_| Why::new(format!("{what} is not a URL")))?;
    if !url.username().is_empty() || url.password().is_some() || url.host().is_none() {
        return Err(Why::new(format!(
            "{what} has a name or password in it, or no host"
        )));
    }
    let secure =
        url.scheme() == "https" || (loopback_ok && url.scheme() == "http" && is_loopback(&url));
    if !secure {
        return Err(Why::new(format!("{what} must be https")));
    }
    Ok(url)
}

/// An issuer address, and whether it is `http` on loopback.
pub fn check_issuer(issuer: &str) -> R<bool> {
    let url = url_ok(issuer, true, "the issuer")?;
    if url.query().is_some() || url.fragment().is_some() {
        return Err(Why::new("the issuer has a query or fragment"));
    }
    Ok(url.scheme() == "http")
}

// --- Discovery ---------------------------------------------------------------------------

pub struct Discovery {
    pub authorization_endpoint: Url,
    pub token_endpoint: Url,
    pub jwks_uri: Url,
    pub end_session_endpoint: Option<Url>,
    pub userinfo_endpoint: Option<Url>,
    /// `client_secret_basic` is offered, or the provider did not say (its default).
    pub basic: bool,
    pub post: bool,
    /// The provider puts `iss` in the authorization response (RFC 9207).
    pub iss_in_response: bool,
}

fn list(doc: &Value, key: &str) -> Option<Vec<String>> {
    Some(
        doc.get(key)?
            .as_array()?
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect(),
    )
}

/// The provider's document, checked against the issuer we were given. `issuer` must be what
/// the document says, to the byte.
pub fn parse_discovery(body: &[u8], issuer: &str) -> R<Discovery> {
    let doc: Value = serde_json::from_slice(body).map_err(|_| Why::new("discovery is not JSON"))?;
    if doc.get("issuer").and_then(Value::as_str) != Some(issuer) {
        return Err(Why::new(
            "the issuer in the discovery document is not the configured one",
        ));
    }
    let loopback = check_issuer(issuer)?;
    let endpoint = |key: &str| -> R<Url> {
        let text = doc.get(key).and_then(Value::as_str).unwrap_or_default();
        url_ok(text, loopback, key)
    };
    // PKCE is not optional here, so the provider has to say it does it. Google and AuthBridge do.
    if !list(&doc, "code_challenge_methods_supported")
        .is_some_and(|methods| methods.iter().any(|m| m == "S256"))
    {
        return Err(Why::new(
            "the provider does not say it offers PKCE with S256 (code_challenge_methods_supported)",
        ));
    }
    if let Some(algs) = list(&doc, "id_token_signing_alg_values_supported")
        && !algs.iter().any(|a| a == "RS256" || a == "ES256")
    {
        return Err(Why::new(
            "the provider signs ID tokens with neither RS256 nor ES256",
        ));
    }
    let methods = list(&doc, "token_endpoint_auth_methods_supported");
    let offers = |m: &str| methods.as_ref().is_some_and(|l| l.iter().any(|x| x == m));
    Ok(Discovery {
        authorization_endpoint: endpoint("authorization_endpoint")?,
        token_endpoint: endpoint("token_endpoint")?,
        jwks_uri: endpoint("jwks_uri")?,
        // Without a usable one there is no provider logout, which is no error.
        end_session_endpoint: endpoint("end_session_endpoint").ok(),
        // Without one, a name or picture comes from the ID token or not at all.
        userinfo_endpoint: endpoint("userinfo_endpoint").ok(),
        basic: methods.is_none() || offers("client_secret_basic"),
        post: offers("client_secret_post"),
        iss_in_response: doc
            .get("authorization_response_iss_parameter_supported")
            .and_then(Value::as_bool)
            == Some(true),
    })
}

pub async fn discover(http: &Http, issuer: &str) -> R<Discovery> {
    check_issuer(issuer)?;
    let url = format!(
        "{}/.well-known/openid-configuration",
        issuer.trim_end_matches('/')
    );
    let url = Url::parse(&url).map_err(|_| Why::new("the issuer is not a URL"))?;
    parse_discovery(&http.get(&url, MAX_DISCOVERY, "discovery").await?, issuer)
}

// --- Keys and signatures -----------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Alg {
    Rs256,
    Es256,
}

impl Alg {
    /// Exactly these two. `none`, `HS256` and the rest are not here.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "RS256" => Some(Alg::Rs256),
            "ES256" => Some(Alg::Es256),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum KeyData {
    Rsa {
        n: Vec<u8>,
        e: Vec<u8>,
    },
    /// An uncompressed P-256 point.
    Ec(Vec<u8>),
}

#[derive(Debug, Clone)]
pub struct Jwk {
    pub kid: Option<String>,
    pub data: KeyData,
}

impl Jwk {
    fn suits(&self, alg: Alg) -> bool {
        matches!(
            (&self.data, alg),
            (KeyData::Rsa { .. }, Alg::Rs256) | (KeyData::Ec(_), Alg::Es256)
        )
    }
}

fn big(value: &Value, key: &str) -> Option<Vec<u8>> {
    let mut bytes = URL_SAFE_NO_PAD.decode(value.get(key)?.as_str()?).ok()?;
    let zeros = bytes.iter().take_while(|b| **b == 0).count();
    bytes.drain(..zeros);
    (!bytes.is_empty()).then_some(bytes)
}

/// The keys we can use. A key of another type or use is left out, not an error.
pub fn parse_jwks(body: &[u8]) -> R<Vec<Jwk>> {
    let doc: Value =
        serde_json::from_slice(body).map_err(|_| Why::new("the key set is not JSON"))?;
    let listed = doc
        .get("keys")
        .and_then(Value::as_array)
        .ok_or_else(|| Why::new("the key set has no keys"))?;
    let mut keys = Vec::new();
    for key in listed.iter().take(MAX_KEYS) {
        let kid = key.get("kid").and_then(Value::as_str).map(str::to_owned);
        let alg = key.get("alg").and_then(Value::as_str);
        if key
            .get("use")
            .and_then(Value::as_str)
            .is_some_and(|u| u != "sig")
        {
            continue;
        }
        let data = match key.get("kty").and_then(Value::as_str) {
            Some("RSA") if alg.is_none_or(|a| a == "RS256") => {
                match (big(key, "n"), big(key, "e")) {
                    (Some(n), Some(e)) => KeyData::Rsa { n, e },
                    _ => continue,
                }
            }
            Some("EC")
                if key.get("crv").and_then(Value::as_str) == Some("P-256")
                    && alg.is_none_or(|a| a == "ES256") =>
            {
                let part = |k: &str| {
                    URL_SAFE_NO_PAD
                        .decode(key.get(k)?.as_str()?)
                        .ok()
                        .filter(|b| b.len() == 32)
                };
                match (part("x"), part("y")) {
                    (Some(x), Some(y)) => KeyData::Ec([&[4u8][..], &x, &y].concat()),
                    _ => continue,
                }
            }
            _ => continue,
        };
        keys.push(Jwk { kid, data });
    }
    if keys.is_empty() {
        return Err(Why::new("the key set has no usable key"));
    }
    Ok(keys)
}

pub enum Pick<'a> {
    Key(&'a Jwk),
    /// No key with this `kid`: the set may be out of date.
    Unknown,
    /// A key is there, of another type than the algorithm, or the choice is not clear.
    Mismatch,
}

/// The key by `kid`, and only if its type is the algorithm's. The algorithm comes from the
/// allowlist and the key from the provider's set, so the token never picks both.
pub fn pick<'a>(keys: &'a [Jwk], kid: Option<&str>, alg: Alg) -> Pick<'a> {
    match kid {
        Some(kid) => {
            let named: Vec<_> = keys
                .iter()
                .filter(|k| k.kid.as_deref() == Some(kid))
                .collect();
            if named.is_empty() {
                return Pick::Unknown;
            }
            named
                .into_iter()
                .find(|k| k.suits(alg))
                .map_or(Pick::Mismatch, Pick::Key)
        }
        None => {
            let mut suited = keys.iter().filter(|k| k.suits(alg));
            match (suited.next(), suited.next()) {
                (Some(only), None) => Pick::Key(only),
                _ => Pick::Mismatch,
            }
        }
    }
}

pub fn verify_signature(key: &Jwk, alg: Alg, signed: &[u8], signature: &[u8]) -> bool {
    match (&key.data, alg) {
        (KeyData::Rsa { n, e }, Alg::Rs256) => rsa::PublicKeyComponents {
            n: n.as_slice(),
            e: e.as_slice(),
        }
        .verify(&signature::RSA_PKCS1_2048_8192_SHA256, signed, signature)
        .is_ok(),
        (KeyData::Ec(point), Alg::Es256) => {
            signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, point)
                .verify(signed, signature)
                .is_ok()
        }
        _ => false,
    }
}

// --- The ID token's claims ---------------------------------------------------------------

pub struct Expect<'a> {
    pub issuer: &'a str,
    pub client_id: &'a str,
    pub nonce: &'a str,
    pub access_token: Option<&'a str>,
    pub now: i64,
}

/// What a verified token says about the person. `email` is there only if the provider says
/// it is verified.
#[derive(Debug, PartialEq, Eq)]
pub struct Identity {
    pub sub: String,
    pub email: Option<String>,
    pub hd: Option<String>,
    pub name: Option<String>,
    pub picture: Option<String>,
    /// As [`token::groups`] reads it. `None`: the ID token has no such claim.
    pub groups: Option<Vec<String>>,
}

/// The left half of the access token's SHA-256, as the `at_hash` claim has it.
fn at_hash(access_token: &str) -> String {
    let hash = digest::digest(&digest::SHA256, access_token.as_bytes());
    URL_SAFE_NO_PAD.encode(&hash.as_ref()[..16])
}

/// Every check on the claims, after the signature has been verified.
pub fn check_claims(c: &token::Claims, e: &Expect) -> R<Identity> {
    let bad = |why: &str| Err(Why::new(why));
    if c.iss.as_deref() != Some(e.issuer) {
        return bad("the token's iss is not the issuer");
    }
    if !c.aud.iter().any(|a| a == e.client_id) {
        return bad("the token's aud does not name this client");
    }
    // With several audiences the token must say which party it was issued to.
    if (c.aud.len() > 1 || c.azp.is_some()) && c.azp.as_deref() != Some(e.client_id) {
        return bad("the token's azp is missing or not this client");
    }
    let Some(exp) = c.exp else {
        return bad("the token has no exp");
    };
    if e.now > exp.saturating_add(SKEW) {
        return bad("the token has expired");
    }
    let Some(iat) = c.iat else {
        return bad("the token has no iat");
    };
    if iat > e.now.saturating_add(SKEW) {
        return bad("the token was issued in the future");
    }
    if c.nbf.is_some_and(|nbf| nbf > e.now.saturating_add(SKEW)) {
        return bad("the token is not valid yet");
    }
    if c.nonce.as_deref() != Some(e.nonce) {
        return bad("the nonce is not the one we sent");
    }
    if let Some(claimed) = &c.at_hash {
        let Some(access) = e.access_token else {
            return bad("the token has an at_hash but there is no access token");
        };
        if constant_time::verify_slices_are_equal(claimed.as_bytes(), at_hash(access).as_bytes())
            .is_err()
        {
            return bad("at_hash does not match the access token");
        }
    }
    let sub = c.sub.clone().unwrap_or_default();
    if sub.is_empty() || sub.len() > 255 {
        return bad("the token has no usable sub");
    }
    Ok(Identity {
        sub,
        email: c.email.clone().filter(|_| c.email_verified),
        hd: c.hd.clone(),
        name: c.name.clone(),
        picture: c.picture.clone(),
        groups: c.groups.clone(),
    })
}

// --- The flow ----------------------------------------------------------------------------

pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

pub fn pkce() -> anyhow::Result<Pkce> {
    // 32 bytes make 43 characters, the shortest verifier the RFC allows.
    let verifier = random(32)?;
    let challenge = URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA256, verifier.as_bytes()));
    Ok(Pkce {
        verifier,
        challenge,
    })
}

pub fn authorize_url(
    d: &Discovery,
    client_id: &str,
    redirect_uri: &str,
    scopes: &str,
    state: &str,
    nonce: &str,
    challenge: &str,
) -> String {
    let mut url = d.authorization_endpoint.clone();
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("scope", scopes)
        .append_pair("state", state)
        .append_pair("nonce", nonce)
        .append_pair("code_challenge", challenge)
        .append_pair("code_challenge_method", "S256");
    url.into()
}

pub fn end_session_url(
    end: &Url,
    id_token: Option<&str>,
    client_id: &str,
    post_logout: &str,
    state: &str,
) -> String {
    let mut url = end.clone();
    {
        let mut query = url.query_pairs_mut();
        if let Some(hint) = id_token {
            query.append_pair("id_token_hint", hint);
        }
        query
            .append_pair("client_id", client_id)
            .append_pair("post_logout_redirect_uri", post_logout)
            .append_pair("state", state);
    }
    url.into()
}

/// `application/x-www-form-urlencoded`.
fn encode(value: &str) -> String {
    let mut out = String::new();
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub struct Tokens {
    pub id_token: String,
    pub access_token: Option<String>,
}

/// Trades the code for tokens. The secret goes the way the provider's discovery says, in the
/// `Authorization` header when it takes that. What the provider answers is read, never echoed.
pub async fn exchange(
    http: &Http,
    d: &Discovery,
    client_id: &str,
    secret: Option<&Secret>,
    code: &str,
    redirect_uri: &str,
    verifier: &str,
) -> R<Tokens> {
    let mut fields = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("code_verifier", verifier),
    ];
    let mut request = http.client.post(d.token_endpoint.clone());
    match secret {
        Some(secret) if d.basic => {
            let pair = format!("{}:{}", encode(client_id), encode(secret.expose()));
            request = request.header("authorization", format!("Basic {}", STANDARD.encode(pair)));
        }
        Some(secret) if d.post => {
            fields.push(("client_id", client_id));
            fields.push(("client_secret", secret.expose()));
        }
        Some(_) => {
            return Err(Why::new(
                "the provider offers no client authentication we support",
            ));
        }
        None => fields.push(("client_id", client_id)),
    }
    let body = fields
        .iter()
        .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    let request = request
        .header("content-type", "application/x-www-form-urlencoded")
        .header("accept", "application/json")
        .body(body);
    let answer = http
        .send(request, MAX_TOKEN_RESPONSE, "token request")
        .await?;
    let doc: Value =
        serde_json::from_slice(&answer).map_err(|_| Why::new("the token response is not JSON"))?;
    // What is sent as a bearer token is a bearer token, and nothing stranger.
    let kind = doc
        .get("token_type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !kind.eq_ignore_ascii_case("bearer") {
        return Err(Why::new("the token response is not of type Bearer"));
    }
    let id_token = doc
        .get("id_token")
        .and_then(Value::as_str)
        .ok_or_else(|| Why::new("the token response has no id_token"))?
        .to_owned();
    Ok(Tokens {
        id_token,
        access_token: doc
            .get("access_token")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

/// What the userinfo endpoint says of a person, for display.
pub struct Profile {
    pub name: Option<String>,
    pub picture: Option<String>,
    /// As [`token::groups`] reads it: for a provider whose ID token has none.
    pub groups: Option<Vec<String>>,
}

/// Asks the userinfo endpoint. The answer counts only if it is about the subject of the ID token
/// (OpenID Connect Core 5.3.2).
pub async fn userinfo(http: &Http, url: &Url, access_token: &str, sub: &str) -> R<Profile> {
    let request = http
        .client
        .get(url.clone())
        .header("accept", "application/json")
        .bearer_auth(access_token);
    let body = http.send(request, MAX_USERINFO, "userinfo").await?;
    let doc: Value = serde_json::from_slice(&body).map_err(|_| Why::new("userinfo is not JSON"))?;
    let text = |key: &str| doc.get(key).and_then(Value::as_str).map(str::to_owned);
    if text("sub").as_deref() != Some(sub) {
        return Err(Why::new("userinfo is about another subject"));
    }
    Ok(Profile {
        name: text("name"),
        picture: text("picture"),
        groups: token::groups(doc.get("groups")),
    })
}

/// A key set fetched from `jwks_uri`.
pub async fn fetch_jwks(http: &Http, d: &Discovery) -> R<Vec<Jwk>> {
    parse_jwks(&http.get(&d.jwks_uri, MAX_JWKS, "key set").await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::rsa::KeySize;
    use aws_lc_rs::signature::{EcdsaKeyPair, KeyPair, RsaKeyPair};

    const GOOGLE: &[u8] = include_bytes!("fixtures/google-discovery.json");
    const GOOGLE_KEYS: &[u8] = include_bytes!("fixtures/google-jwks.json");
    const AUTHBRIDGE: &[u8] = include_bytes!("fixtures/authbridge-discovery.json");
    const AUTHBRIDGE_KEYS: &[u8] = include_bytes!("fixtures/authbridge-jwks.json");

    #[test]
    fn the_real_documents_parse() {
        // Copies of what accounts.google.com and an AuthBridge answered on 2026-12-22.
        let d = parse_discovery(GOOGLE, "https://accounts.google.com").unwrap();
        assert!(d.basic && d.post && d.iss_in_response && d.end_session_endpoint.is_none());
        assert_eq!(d.jwks_uri.host_str(), Some("www.googleapis.com"));
        let d = parse_discovery(AUTHBRIDGE, "https://idp.example.com").unwrap();
        assert!(d.basic && d.post && d.iss_in_response);
        assert_eq!(
            d.end_session_endpoint.map(String::from).as_deref(),
            Some("https://idp.example.com/end-session")
        );
        for body in [GOOGLE_KEYS, AUTHBRIDGE_KEYS] {
            let keys = parse_jwks(body).unwrap();
            assert_eq!(keys.len(), 2);
            assert!(
                keys.iter()
                    .all(|k| k.kid.is_some() && matches!(k.data, KeyData::Rsa { .. }))
            );
        }
    }

    #[test]
    fn discovery_is_held_to_the_configured_issuer_and_to_https() {
        // The issuer to the byte, so a trailing slash is a different issuer.
        assert!(parse_discovery(GOOGLE, "https://accounts.google.com/").is_err());
        assert!(parse_discovery(GOOGLE, "https://accounts.example.com").is_err());
        let edit = |from: &str, to: &str| String::from_utf8_lossy(GOOGLE).replace(from, to);
        for doc in [
            edit(
                "https://oauth2.googleapis.com/token",
                "http://oauth2.googleapis.com/token",
            ),
            edit(
                "https://oauth2.googleapis.com/token",
                "http://127.0.0.1/token",
            ),
            edit(
                "https://oauth2.googleapis.com/token",
                "https://u:p@oauth2.googleapis.com/token",
            ),
            edit("\"S256\"", "\"plain2\""),
            // Not saying is not offering.
            edit(
                "code_challenge_methods_supported",
                "code_challenge_methods_unsupported",
            ),
            edit("\"RS256\"", "\"HS256\""),
        ] {
            assert!(
                parse_discovery(doc.as_bytes(), "https://accounts.google.com").is_err(),
                "{doc}"
            );
        }
        // Plain http is for an issuer on loopback only, and only with endpoints there too.
        assert!(check_issuer("http://127.0.0.1:9000").unwrap());
        assert!(check_issuer("http://localhost").is_ok());
        assert!(check_issuer("http://[::1]:1/").is_ok());
        for bad in [
            "http://idp.example.com",
            "https://a@b.c",
            "https://b.c/?x=1",
            "ftp://b.c",
            "nonsense",
            "https://b.c/#f",
        ] {
            assert!(check_issuer(bad).is_err(), "{bad}");
        }
    }

    fn claims() -> token::Claims {
        token::Claims {
            iss: Some("https://i".into()),
            sub: Some("s1".into()),
            aud: vec!["cid".into()],
            exp: Some(1000),
            iat: Some(900),
            nonce: Some("n".into()),
            email: Some("a@b.c".into()),
            email_verified: true,
            ..Default::default()
        }
    }

    fn expect(now: i64) -> Expect<'static> {
        Expect {
            issuer: "https://i",
            client_id: "cid",
            nonce: "n",
            access_token: None,
            now,
        }
    }

    #[test]
    fn claims_are_checked_one_by_one() {
        let ok = |c: &token::Claims, now| check_claims(c, &expect(now)).is_ok();
        assert!(ok(&claims(), 950));
        let mut c = claims();
        c.iss = Some("https://i/".into());
        assert!(!ok(&c, 950));
        let mut c = claims();
        c.aud = vec!["other".into()];
        assert!(!ok(&c, 950));
        // Several audiences need an azp that is ours. A single one may carry an azp, ours.
        let mut c = claims();
        c.aud = vec!["cid".into(), "other".into()];
        assert!(!ok(&c, 950));
        c.azp = Some("other".into());
        assert!(!ok(&c, 950));
        c.azp = Some("cid".into());
        assert!(ok(&c, 950));
        let mut c = claims();
        c.azp = Some("other".into());
        assert!(!ok(&c, 950));
        let mut c = claims();
        c.nonce = Some("m".into());
        assert!(!ok(&c, 950));
        c.nonce = None;
        assert!(!ok(&c, 950));
        for field in 0..3 {
            let mut c = claims();
            match field {
                0 => c.exp = None,
                1 => c.iat = None,
                _ => c.sub = Some(String::new()),
            }
            assert!(!ok(&c, 950), "{field}");
        }
    }

    #[test]
    fn the_clock_edges_are_exact() {
        let ok = |c: &token::Claims, now| check_claims(c, &expect(now)).is_ok();
        let c = claims();
        // exp 1000 and a skew of 60: the last good second is 1060.
        assert!(ok(&c, 1000 + SKEW));
        assert!(!ok(&c, 1000 + SKEW + 1));
        // iat 900: seen by a clock 60 s behind, and not by one 61 s behind.
        assert!(ok(&c, 900 - SKEW));
        assert!(!ok(&c, 900 - SKEW - 1));
        let mut c = claims();
        c.nbf = Some(960);
        assert!(ok(&c, 960 - SKEW));
        assert!(!ok(&c, 960 - SKEW - 1));
        // A date at the end of time does not overflow.
        c.exp = Some(i64::MAX);
        assert!(ok(&c, 950));
    }

    #[test]
    fn at_hash_is_checked_when_present() {
        let mut c = claims();
        c.at_hash = Some(at_hash("access-1"));
        let with = |access| Expect {
            access_token: access,
            ..expect(950)
        };
        assert!(check_claims(&c, &with(Some("access-1"))).is_ok());
        assert!(check_claims(&c, &with(Some("access-2"))).is_err());
        assert!(check_claims(&c, &with(None)).is_err());
        assert!(check_claims(&claims(), &with(Some("anything"))).is_ok());
        // The example in OpenID Connect Core, appendix A.3.
        assert_eq!(
            at_hash("jHkWEdUXMU1BwAsC4vtUsZwnNvTIxEl0z9K3vx5KF0Y"),
            "77QmUPtjPfzWtF2AnpK9RQ"
        );
    }

    #[test]
    fn email_counts_only_when_verified() {
        let mut c = claims();
        assert_eq!(
            check_claims(&c, &expect(950)).unwrap().email.as_deref(),
            Some("a@b.c")
        );
        c.email_verified = false;
        assert_eq!(check_claims(&c, &expect(950)).unwrap().email, None);
    }

    #[test]
    fn algorithms_and_keys_are_matched_not_chosen_by_the_token() {
        for bad in [
            "none", "HS256", "HS384", "RS384", "PS256", "ES384", "rs256", "",
        ] {
            assert!(Alg::parse(bad).is_none(), "{bad}");
        }
        let ec = EcdsaKeyPair::generate(&signature::ECDSA_P256_SHA256_FIXED_SIGNING).unwrap();
        let keys = vec![
            Jwk {
                kid: Some("e".into()),
                data: KeyData::Ec(ec.public_key().as_ref().to_vec()),
            },
            Jwk {
                kid: Some("r".into()),
                data: KeyData::Rsa {
                    n: vec![1],
                    e: vec![1],
                },
            },
        ];
        assert!(matches!(pick(&keys, Some("e"), Alg::Es256), Pick::Key(_)));
        assert!(matches!(pick(&keys, Some("e"), Alg::Rs256), Pick::Mismatch));
        assert!(matches!(pick(&keys, Some("x"), Alg::Rs256), Pick::Unknown));
        assert!(matches!(pick(&keys, None, Alg::Es256), Pick::Key(_)));
        let two = [&keys[0..1], &keys[0..1]].concat();
        assert!(matches!(pick(&two, None, Alg::Es256), Pick::Mismatch));
    }

    #[test]
    fn rs256_and_es256_signatures_verify_and_nothing_else_does() {
        let rng = rand::SystemRandom::new();
        let rsa_pair = RsaKeyPair::generate(KeySize::Rsa2048).unwrap();
        let mut sig = vec![0; rsa_pair.public_modulus_len()];
        rsa_pair
            .sign(&signature::RSA_PKCS1_SHA256, &rng, b"m", &mut sig)
            .unwrap();
        let components = rsa::PublicKeyComponents::<Vec<u8>>::from(rsa_pair.public_key());
        let key = Jwk {
            kid: None,
            data: KeyData::Rsa {
                n: components.n,
                e: components.e,
            },
        };
        assert!(verify_signature(&key, Alg::Rs256, b"m", &sig));
        assert!(!verify_signature(&key, Alg::Rs256, b"other", &sig));
        assert!(!verify_signature(&key, Alg::Es256, b"m", &sig));
        sig[0] ^= 1;
        assert!(!verify_signature(&key, Alg::Rs256, b"m", &sig));

        let ec = EcdsaKeyPair::generate(&signature::ECDSA_P256_SHA256_FIXED_SIGNING).unwrap();
        let sig = ec.sign(&rng, b"m").unwrap();
        let key = Jwk {
            kid: None,
            data: KeyData::Ec(ec.public_key().as_ref().to_vec()),
        };
        assert!(verify_signature(&key, Alg::Es256, b"m", sig.as_ref()));
        assert!(!verify_signature(&key, Alg::Es256, b"x", sig.as_ref()));
        assert!(!verify_signature(&key, Alg::Rs256, b"m", sig.as_ref()));
    }

    #[test]
    fn pkce_and_urls() {
        let p = pkce().unwrap();
        assert_eq!(p.verifier.len(), 43);
        assert_eq!(p.challenge.len(), 43);
        // RFC 7636, appendix B.
        let challenge = URL_SAFE_NO_PAD.encode(digest::digest(
            &digest::SHA256,
            b"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
        ));
        assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_eq!(encode("a b&c=d/é*"), "a+b%26c%3Dd%2F%C3%A9*");
        let d = parse_discovery(GOOGLE, "https://accounts.google.com").unwrap();
        let url = authorize_url(
            &d,
            "c",
            "https://x/cb?a=b",
            "openid email",
            "st",
            "no",
            "ch",
        );
        assert!(url.starts_with(
            "https://accounts.google.com/o/oauth2/v2/auth?response_type=code&client_id=c"
        ));
        assert!(url.contains(
            "redirect_uri=https%3A%2F%2Fx%2Fcb%3Fa%3Db&scope=openid+email&state=st&nonce=no"
        ));
        assert!(url.ends_with("&code_challenge=ch&code_challenge_method=S256"));
    }

    #[test]
    fn a_secret_prints_as_nothing() {
        let secret = Secret::new("hunter2hunter2".into());
        assert_eq!(format!("{secret:?}"), "[redacted]");
    }
}
