//! A local stand-in for an OpenID Connect provider: discovery, a key set with an RSA and an EC
//! key, an authorization endpoint that hands out a code, a token endpoint that checks the
//! client, the code and PKCE and signs an ID token whose claims each test can bend, and an
//! end-session endpoint. It listens on loopback and never touches the network.
//!
//! Written from the specifications and from the real discovery documents of Google and of an
//! AuthBridge, read on 2026-12-22. It can share our misreadings of them.

use aws_lc_rs::hmac;
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::{KeySize, PublicKeyComponents};
use aws_lc_rs::signature::{self, EcdsaKeyPair, KeyPair, RsaKeyPair};
use axum::body::Body;
use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

pub const CLIENT_ID: &str = "flowgrid-client";
pub const SECRET: &str = "s3cr3t-client-secret-CANARY";
/// In an error answer, to show that nothing the provider says is passed on.
pub const LEAK: &str = "PROVIDER-ERROR-TEXT-CANARY";

struct Keys {
    rsa_a: RsaKeyPair,
    rsa_b: RsaKeyPair,
    rogue: RsaKeyPair,
    ec: EcdsaKeyPair,
}

fn keys() -> &'static Keys {
    static KEYS: OnceLock<Keys> = OnceLock::new();
    KEYS.get_or_init(|| Keys {
        rsa_a: RsaKeyPair::generate(KeySize::Rsa2048).unwrap(),
        rsa_b: RsaKeyPair::generate(KeySize::Rsa2048).unwrap(),
        rogue: RsaKeyPair::generate(KeySize::Rsa2048).unwrap(),
        ec: EcdsaKeyPair::generate(&signature::ECDSA_P256_SHA256_FIXED_SIGNING).unwrap(),
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    RsaA,
    /// For rotation tests.
    RsaB,
    /// Not published, ever.
    Rogue,
    Ec,
}

fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn jwk(key: Key, kid: &str) -> Value {
    let rsa = |pair: &RsaKeyPair| {
        let c = PublicKeyComponents::<Vec<u8>>::from(pair.public_key());
        json!({"kty":"RSA","use":"sig","alg":"RS256","kid":kid,"n":b64(&c.n),"e":b64(&c.e)})
    };
    match key {
        Key::RsaA => rsa(&keys().rsa_a),
        Key::RsaB => rsa(&keys().rsa_b),
        Key::Rogue => rsa(&keys().rogue),
        Key::Ec => {
            let point = keys().ec.public_key().as_ref().to_vec();
            json!({"kty":"EC","use":"sig","alg":"ES256","crv":"P-256","kid":kid,
                   "x":b64(&point[1..33]),"y":b64(&point[33..65])})
        }
    }
}

/// How the ID token is signed.
#[derive(Clone)]
pub struct Signer {
    /// `RS256`, `ES256`, `HS256` or `none`.
    pub alg: &'static str,
    pub key: Key,
    pub kid: Option<String>,
}

impl Signer {
    pub fn rs256() -> Self {
        Signer {
            alg: "RS256",
            key: Key::RsaA,
            kid: Some("rsa-a".into()),
        }
    }

    pub fn es256() -> Self {
        Signer {
            alg: "ES256",
            key: Key::Ec,
            kid: Some("ec-1".into()),
        }
    }

    fn sign(&self, claims: &Map<String, Value>) -> String {
        let mut header = json!({"alg": self.alg, "typ": "JWT"});
        if let Some(kid) = &self.kid {
            header["kid"] = json!(kid);
        }
        let message = format!(
            "{}.{}",
            b64(header.to_string().as_bytes()),
            b64(Value::Object(claims.clone()).to_string().as_bytes())
        );
        let rng = SystemRandom::new();
        let sig: Vec<u8> = match self.alg {
            "RS256" => {
                let pair = match self.key {
                    Key::RsaB => &keys().rsa_b,
                    Key::Rogue => &keys().rogue,
                    _ => &keys().rsa_a,
                };
                let mut out = vec![0; pair.public_modulus_len()];
                pair.sign(
                    &signature::RSA_PKCS1_SHA256,
                    &rng,
                    message.as_bytes(),
                    &mut out,
                )
                .unwrap();
                out
            }
            "ES256" => keys()
                .ec
                .sign(&rng, message.as_bytes())
                .unwrap()
                .as_ref()
                .to_vec(),
            // The attack: the public key, as the provider publishes it, used as an HMAC secret.
            "HS256" => {
                let n = jwk(self.key, "x")["n"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                let key = hmac::Key::new(hmac::HMAC_SHA256, n.as_bytes());
                hmac::sign(&key, message.as_bytes()).as_ref().to_vec()
            }
            _ => Vec::new(),
        };
        format!("{message}.{}", b64(&sig))
    }
}

/// The person at the provider's login page.
#[derive(Clone)]
pub struct User {
    pub sub: String,
    pub email: Option<String>,
    /// `None`: the claim is missing.
    pub email_verified: Option<bool>,
    pub hd: Option<String>,
    pub name: String,
    pub extra: Map<String, Value>,
}

impl User {
    pub fn new(sub: &str, email: &str) -> Self {
        User {
            sub: sub.into(),
            email: Some(email.into()),
            email_verified: Some(true),
            hd: None,
            name: "Test Person".into(),
            extra: Map::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    /// This status, with a body that carries `LEAK`.
    Status(u16),
    /// A redirect to `/elsewhere` on this server.
    Redirect,
    /// Answers after thirty seconds.
    Hang,
    /// Two megabytes.
    Giant,
    /// A byte every 100 ms, for good.
    Drip,
    Garbage,
}

pub type Tweak = Arc<dyn Fn(&mut Map<String, Value>) + Send + Sync>;

struct Code {
    nonce: String,
    challenge: String,
    redirect_uri: String,
    user: User,
    used: bool,
}

#[derive(Default, Clone)]
pub struct Hits {
    pub userinfo: usize,
    pub picture: usize,
    pub discovery: usize,
    pub jwks: usize,
    pub authorize: usize,
    pub token: usize,
    pub end_session: usize,
    pub elsewhere: usize,
}

pub struct Data {
    pub redirect_uri: String,
    pub post_logout_uri: String,
    pub published: Vec<(Key, String)>,
    pub signer: Signer,
    pub user: User,
    pub tweak: Option<Tweak>,
    /// What discovery says `issuer` is, when it is not the address of this server.
    pub issuer_says: Option<String>,
    pub methods: Vec<&'static str>,
    /// `iss` in the authorization response, and discovery says so.
    pub iss_param: bool,
    pub iss_param_value: Option<String>,
    pub end_session: bool,
    /// What the userinfo endpoint answers. `None`: discovery lists none.
    pub userinfo: Option<Value>,
    /// What `/picture` serves, whatever its name says it is.
    pub picture: Vec<u8>,
    pub mode: Mode,
    pub at_hash: bool,
    /// What `token_type` says. `None`: it is left out.
    pub token_type: Option<&'static str>,
    /// Whether discovery lists `code_challenge_methods_supported`.
    pub pkce_advertised: bool,
    pub discovery_status: u16,
    codes: HashMap<String, Code>,
    pub hits: Hits,
    /// Basic credentials, form and verifier outcome of each token request.
    pub token_requests: Vec<TokenRequest>,
    pub end_sessions: Vec<HashMap<String, String>>,
    pub access_token: String,
    pub issued_id_token: String,
}

#[derive(Clone, Default, Debug)]
pub struct TokenRequest {
    pub basic: Option<(String, String)>,
    pub form: HashMap<String, String>,
    /// What the fake answered.
    pub status: u16,
    pub reason: String,
}

#[derive(Clone)]
pub struct Fake {
    pub url: String,
    pub data: Arc<Mutex<Data>>,
}

type Shared = State<Fake>;

pub async fn start() -> anyhow::Result<Fake> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    let data = Data {
        redirect_uri: String::new(),
        post_logout_uri: String::new(),
        published: vec![(Key::RsaA, "rsa-a".into()), (Key::Ec, "ec-1".into())],
        signer: Signer::rs256(),
        user: User::new("sub-1", "alice@example.com"),
        tweak: None,
        issuer_says: None,
        methods: vec!["client_secret_basic", "client_secret_post", "none"],
        iss_param: true,
        iss_param_value: None,
        end_session: true,
        userinfo: None,
        picture: b"\x89PNG\r\n\x1a\nfake".to_vec(),
        mode: Mode::Normal,
        at_hash: true,
        token_type: Some("Bearer"),
        pkce_advertised: true,
        discovery_status: 200,
        codes: HashMap::new(),
        hits: Hits::default(),
        token_requests: Vec::new(),
        end_sessions: Vec::new(),
        access_token: String::new(),
        issued_id_token: String::new(),
    };
    let fake = Fake {
        url,
        data: Arc::new(Mutex::new(data)),
    };
    let app = axum::Router::new()
        .route("/.well-known/openid-configuration", get(discovery))
        .route("/jwks.json", get(jwks))
        .route("/authorize", get(authorize))
        .route("/token", post(token))
        .route("/end-session", get(end_session))
        .route("/userinfo", get(userinfo))
        .route("/picture", get(picture))
        .route("/elsewhere", get(elsewhere).post(elsewhere))
        .with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    Ok(fake)
}

impl Fake {
    pub fn edit<T>(&self, change: impl FnOnce(&mut Data) -> T) -> T {
        change(&mut self.data.lock().unwrap())
    }

    pub fn hits(&self) -> Hits {
        self.edit(|d| d.hits.clone())
    }

    /// Changes the claims of the next ID tokens.
    pub fn bend(&self, tweak: impl Fn(&mut Map<String, Value>) + Send + Sync + 'static) {
        self.edit(|d| d.tweak = Some(Arc::new(tweak)));
    }

    pub fn last_token_request(&self) -> TokenRequest {
        self.edit(|d| d.token_requests.last().cloned().unwrap_or_default())
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn json_response(status: u16, body: Value) -> Response {
    (
        StatusCode::from_u16(status).unwrap(),
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response()
}

async fn discovery(State(fake): Shared) -> Response {
    let mut d = fake.data.lock().unwrap();
    d.hits.discovery += 1;
    if d.discovery_status != 200 {
        return json_response(d.discovery_status, json!({"error": LEAK}));
    }
    let base = &fake.url;
    let mut doc = json!({
        "issuer": d.issuer_says.clone().unwrap_or_else(|| base.clone()),
        "authorization_endpoint": format!("{base}/authorize"),
        "token_endpoint": format!("{base}/token"),
        "jwks_uri": format!("{base}/jwks.json"),
        "response_types_supported": ["code"],
        "id_token_signing_alg_values_supported": ["RS256", "ES256"],
        "token_endpoint_auth_methods_supported": d.methods,
        "authorization_response_iss_parameter_supported": d.iss_param,
    });
    if d.pkce_advertised {
        doc["code_challenge_methods_supported"] = json!(["S256"]);
    }
    if d.end_session {
        doc["end_session_endpoint"] = json!(format!("{base}/end-session"));
    }
    if d.userinfo.is_some() {
        doc["userinfo_endpoint"] = json!(format!("{base}/userinfo"));
    }
    json_response(200, doc)
}

/// For the holder of the last access token issued, and nobody else.
async fn userinfo(State(fake): Shared, headers: HeaderMap) -> Response {
    let mut d = fake.data.lock().unwrap();
    d.hits.userinfo += 1;
    let bearer = format!("Bearer {}", d.access_token);
    let sent = headers.get(header::AUTHORIZATION);
    if sent.and_then(|v| v.to_str().ok()) != Some(bearer.as_str()) {
        return json_response(401, json!({"error": LEAK}));
    }
    json_response(200, d.userinfo.clone().unwrap_or_default())
}

async fn picture(State(fake): Shared) -> Response {
    let mut d = fake.data.lock().unwrap();
    d.hits.picture += 1;
    // A lying type: the server reads the bytes.
    ([(header::CONTENT_TYPE, "text/html")], d.picture.clone()).into_response()
}

async fn jwks(State(fake): Shared) -> Response {
    let mut d = fake.data.lock().unwrap();
    d.hits.jwks += 1;
    let keys: Vec<Value> = d.published.iter().map(|(k, kid)| jwk(*k, kid)).collect();
    json_response(200, json!({ "keys": keys }))
}

fn random(n: usize) -> String {
    let mut bytes = vec![0u8; n];
    aws_lc_rs::rand::fill(&mut bytes).unwrap();
    b64(&bytes)
}

fn bad_request(why: &str) -> Response {
    (StatusCode::BAD_REQUEST, format!("{why} {LEAK}")).into_response()
}

/// Hands out a code if the request is exactly what was registered, else an error page, never
/// a redirect to a stranger.
async fn authorize(State(fake): Shared, Query(q): Query<HashMap<String, String>>) -> Response {
    let mut d = fake.data.lock().unwrap();
    d.hits.authorize += 1;
    let get = |k: &str| q.get(k).cloned().unwrap_or_default();
    if get("client_id") != CLIENT_ID || get("redirect_uri") != d.redirect_uri {
        return bad_request("unregistered redirect_uri or client");
    }
    if get("response_type") != "code"
        || get("code_challenge_method") != "S256"
        || get("code_challenge").len() != 43
        || get("state").len() < 8
        || get("nonce").is_empty()
        || !get("scope").split(' ').any(|s| s == "openid")
    {
        return bad_request("invalid request");
    }
    let code = random(24);
    let user = d.user.clone();
    d.codes.insert(
        code.clone(),
        Code {
            nonce: get("nonce"),
            challenge: get("code_challenge"),
            redirect_uri: get("redirect_uri"),
            user,
            used: false,
        },
    );
    let mut back = reqwest::Url::parse(&d.redirect_uri).unwrap();
    back.query_pairs_mut()
        .append_pair("code", &code)
        .append_pair("state", &get("state"));
    if d.iss_param {
        let iss = d
            .iss_param_value
            .clone()
            .unwrap_or_else(|| fake.url.clone());
        back.query_pairs_mut().append_pair("iss", &iss);
    }
    (StatusCode::FOUND, [(header::LOCATION, String::from(back))]).into_response()
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("00");
                out.push(u8::from_str_radix(hex, 16).unwrap_or(b'?'));
                i += 2;
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn client_basic(headers: &HeaderMap) -> Option<(String, String)> {
    let value = headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Basic ")?;
    let decoded = String::from_utf8(STANDARD.decode(value).ok()?).ok()?;
    let (id, secret) = decoded.split_once(':')?;
    Some((percent_decode(id), percent_decode(secret)))
}

async fn token(
    State(fake): Shared,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let mode;
    let answer = {
        let mut d = fake.data.lock().unwrap();
        d.hits.token += 1;
        mode = d.mode;
        let basic = client_basic(&headers);
        let mut record = TokenRequest {
            basic: basic.clone(),
            form: form.clone(),
            ..Default::default()
        };
        let answer = issue(&mut d, &fake.url, basic, &form);
        match &answer {
            Ok(_) => record.status = 200,
            Err(why) => {
                record.status = 400;
                record.reason = (*why).to_owned();
            }
        }
        d.token_requests.push(record);
        answer
    };
    let tokens = match answer {
        Ok(t) => t,
        Err(why) => {
            return json_response(
                400,
                json!({"error": "invalid_grant", "error_description": format!("{why} {LEAK}")}),
            );
        }
    };
    match mode {
        Mode::Normal => json_response(200, tokens),
        Mode::Status(code) => json_response(
            code,
            json!({"error": "server_error", "error_description": LEAK}),
        ),
        Mode::Redirect => (
            StatusCode::FOUND,
            [(header::LOCATION, format!("{}/elsewhere", fake.url))],
        )
            .into_response(),
        Mode::Hang => {
            tokio::time::sleep(Duration::from_secs(30)).await;
            json_response(200, tokens)
        }
        Mode::Giant => (StatusCode::OK, "a".repeat(2 << 20)).into_response(),
        Mode::Drip => {
            let stream = futures_util::stream::unfold(0u32, |n| async move {
                tokio::time::sleep(Duration::from_millis(100)).await;
                Some((
                    Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b" ")),
                    n + 1,
                ))
            });
            Response::new(Body::from_stream(stream))
        }
        Mode::Garbage => (StatusCode::OK, "<html>not json</html>").into_response(),
    }
}

/// What a real provider checks before it signs.
fn issue(
    d: &mut Data,
    base: &str,
    basic: Option<(String, String)>,
    form: &HashMap<String, String>,
) -> Result<Value, &'static str> {
    let get = |k: &str| form.get(k).cloned().unwrap_or_default();
    let (id, secret) = match basic {
        Some(pair) => pair,
        None => (get("client_id"), get("client_secret")),
    };
    let public = d.methods.contains(&"none") && secret.is_empty() && id == CLIENT_ID;
    if id != CLIENT_ID || (secret != SECRET && !public) {
        return Err("client authentication failed");
    }
    if get("grant_type") != "authorization_code" {
        return Err("unsupported grant");
    }
    let code = d.codes.get_mut(&get("code")).ok_or("unknown code")?;
    if code.used {
        return Err("code already used");
    }
    code.used = true;
    if code.redirect_uri != get("redirect_uri") {
        return Err("redirect_uri differs");
    }
    let verifier = get("code_verifier");
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, verifier.as_bytes());
    if verifier.len() < 43 || b64(digest.as_ref()) != code.challenge {
        return Err("PKCE verifier does not match");
    }
    let (nonce, user) = (code.nonce.clone(), code.user.clone());
    let access = format!("at-{}", random(16));
    d.access_token = access.clone();
    let time = now();
    let mut claims = Map::new();
    claims.insert(
        "iss".into(),
        json!(d.issuer_says.clone().unwrap_or_else(|| base.to_owned())),
    );
    claims.insert("sub".into(), json!(user.sub));
    claims.insert("aud".into(), json!(CLIENT_ID));
    claims.insert("iat".into(), json!(time));
    claims.insert("exp".into(), json!(time + 300));
    claims.insert("nonce".into(), json!(nonce));
    claims.insert("name".into(), json!(user.name));
    if let Some(email) = &user.email {
        claims.insert("email".into(), json!(email));
    }
    if let Some(verified) = user.email_verified {
        claims.insert("email_verified".into(), json!(verified));
    }
    if let Some(hd) = &user.hd {
        claims.insert("hd".into(), json!(hd));
    }
    if d.at_hash {
        let hash = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, access.as_bytes());
        claims.insert("at_hash".into(), json!(b64(&hash.as_ref()[..16])));
    }
    for (k, v) in &user.extra {
        claims.insert(k.clone(), v.clone());
    }
    if let Some(tweak) = &d.tweak {
        tweak(&mut claims);
    }
    let id_token = d.signer.sign(&claims);
    d.issued_id_token = id_token.clone();
    let mut answer = json!({"access_token": access, "expires_in": 3600, "id_token": id_token});
    if let Some(kind) = d.token_type {
        answer["token_type"] = json!(kind);
    }
    Ok(answer)
}

async fn end_session(State(fake): Shared, Query(q): Query<HashMap<String, String>>) -> Response {
    let mut d = fake.data.lock().unwrap();
    d.hits.end_session += 1;
    d.end_sessions.push(q.clone());
    // Only the registered address, to the byte.
    match q.get("post_logout_redirect_uri") {
        Some(uri) if *uri == d.post_logout_uri => {
            (StatusCode::FOUND, [(header::LOCATION, uri.clone())]).into_response()
        }
        _ => bad_request("post_logout_redirect_uri is not registered"),
    }
}

async fn elsewhere(State(fake): Shared) -> Response {
    fake.data.lock().unwrap().hits.elsewhere += 1;
    json_response(200, json!({}))
}
