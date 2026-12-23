//! What the setup buttons do: test the connection, show and create the index template, the
//! retention policy and the first index, and send and remove a test event. Each step reads
//! the cluster first, so that pressing it twice changes nothing the second time, and nothing
//! that exists is ever deleted or overwritten without being asked.
//!
//! Every answer is a value that may be shown as it is: it holds no header, no credential and no
//! request body.

use super::Tuning;
use super::client::{Body, Conn, Failure, Kind, Reply, failure, stored_auth};
use super::config::{Auth, Settings, index_name, rfc3339};
use crate::server::{App, now};
use reqwest::Method;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// The template's priority. A fixed number, high enough to win over catch-all templates.
const TEMPLATE_PRIORITY: u32 = 200;
const POLICY_PRIORITY: u32 = 100;
const POLICY_MARK: &str = "Managed by Flowgrid";

// ---------------------------------------------------------------------------------------
// The objects

fn keyword() -> Value {
    json!({"type": "keyword", "ignore_above": 1024})
}

fn text_with_keyword() -> Value {
    json!({"type": "text", "fields": {"keyword": {"type": "keyword", "ignore_above": 512}}})
}

fn properties() -> Value {
    let mut p = serde_json::Map::new();
    p.insert("@timestamp".into(), json!({"type": "date"}));
    for name in [
        "event_type",
        "instance",
        "event",
        "state",
        "action",
        "actor",
        "step_name",
        "project_name",
        "trigger",
        "branch",
        "commit_sha",
        "runner_name",
    ] {
        p.insert(name.into(), keyword());
    }
    for name in [
        "run_id",
        "run_number",
        "step_index",
        "project_id",
        "line_offset",
        "audit_id",
        "actor_id",
        "user_id",
        "runner_id",
        "duration_seconds",
    ] {
        p.insert(name.into(), json!({"type": "long"}));
    }
    p.insert("read_at".into(), json!({"type": "date"}));
    p.insert("truncated".into(), json!({"type": "boolean"}));
    p.insert("line".into(), text_with_keyword());
    p.insert("detail".into(), text_with_keyword());
    Value::Object(p)
}

/// The composable index template. `dynamic: false`: a field this template does not know is
/// kept in the document and not indexed, so that a newer Flowgrid that adds a field is never
/// refused by an older template. Update the template, and new indices have it searchable.
pub fn template_body(s: &Settings, version: u64) -> Value {
    json!({
        "index_patterns": [s.pattern()],
        "priority": TEMPLATE_PRIORITY,
        "version": version,
        "_meta": {"managed_by": "flowgrid", "version": version},
        "template": {
            "settings": {"index": {
                "number_of_shards": s.shards.to_string(),
                "number_of_replicas": s.replicas.to_string(),
                "refresh_interval": format!("{}s", s.refresh_seconds),
            }},
            "mappings": {"dynamic": false, "properties": properties()},
        },
    })
}

/// `min_index_age` of the policy: ISM counts from the creation of an index, so the age asked
/// for is the retention plus the time the index stays open for writing.
pub fn policy_age_days(s: &Settings) -> u32 {
    s.retention_days + s.rotation.period_days()
}

pub fn policy_body(s: &Settings) -> Value {
    let age = format!("{}d", policy_age_days(s));
    json!({"policy": {
        "description": format!(
            "{POLICY_MARK}: deletes {} indices {age} after they were created, so that documents are kept at least {} days and at most {} days. Optional.",
            s.index_prefix, s.retention_days, policy_age_days(s)
        ),
        "default_state": "hot",
        "states": [
            {"name": "hot", "actions": [],
             "transitions": [{"state_name": "delete", "conditions": {"min_index_age": age}}]},
            {"name": "delete", "actions": [{"delete": {}}], "transitions": []},
        ],
        "ism_template": [{"index_patterns": [s.pattern()], "priority": POLICY_PRIORITY}],
    }})
}

pub fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

// ---------------------------------------------------------------------------------------
// Comparing with what the cluster has

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Equal, with numbers and booleans read as the text OpenSearch normalises them to.
pub fn loose_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| loose_eq(v, w)))
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| loose_eq(p, q))
        }
        (Value::Object(_) | Value::Array(_), _) | (_, Value::Object(_) | Value::Array(_)) => false,
        _ => scalar(a) == scalar(b),
    }
}

fn flatten(prefix: &str, v: &Value, out: &mut BTreeMap<String, Value>) {
    match v {
        Value::Object(map) => map.iter().for_each(|(k, v)| {
            let key = if prefix.is_empty() {
                k.clone()
            } else {
                format!("{prefix}.{k}")
            };
            flatten(&key, v, out);
        }),
        other => {
            out.insert(prefix.to_owned(), Value::String(scalar(other)));
        }
    }
}

/// A template as it can be compared: settings in one flat shape, an empty `composed_of` gone.
fn normal(template: &Value) -> Value {
    let mut t = template.clone();
    if let Some(obj) = t.as_object_mut() {
        if obj
            .get("composed_of")
            .is_some_and(|c| c.as_array().is_some_and(Vec::is_empty))
        {
            obj.remove("composed_of");
        }
        if let Some(settings) = obj.get_mut("template").and_then(|t| t.get_mut("settings")) {
            let mut flat = BTreeMap::new();
            flatten("", settings, &mut flat);
            let fixed: serde_json::Map<String, Value> = flat
                .into_iter()
                .map(|(k, v)| {
                    (
                        if k.starts_with("index.") {
                            k
                        } else {
                            format!("index.{k}")
                        },
                        v,
                    )
                })
                .collect();
            *settings = Value::Object(fixed);
        }
    }
    t
}

#[derive(Clone, Debug, Serialize)]
pub struct Change {
    pub path: String,
    pub from: String,
    pub to: String,
}

fn short(v: Option<&Value>) -> String {
    let text = v.map_or_else(|| "(absent)".to_owned(), |v| v.to_string());
    if text.chars().count() > 100 {
        text.chars().take(100).collect::<String>() + "..."
    } else {
        text
    }
}

fn diff(path: &str, old: Option<&Value>, new: Option<&Value>, out: &mut Vec<Change>) {
    if out.len() >= 40 {
        return;
    }
    if let (Some(Value::Object(o)), Some(Value::Object(n))) = (old, new) {
        let keys: std::collections::BTreeSet<_> = o.keys().chain(n.keys()).collect();
        for key in keys {
            let at = if path.is_empty() {
                key.clone()
            } else {
                format!("{path}.{key}")
            };
            diff(&at, o.get(key), n.get(key), out);
        }
        return;
    }
    if !matches!((old, new), (Some(a), Some(b)) if loose_eq(a, b)) {
        out.push(Change {
            path: path.to_owned(),
            from: short(old),
            to: short(new),
        });
    }
}

/// What pressing the button would do, and the exact JSON it would send.
#[derive(Clone, Debug, Serialize)]
pub struct Plan {
    /// `create`, `update` or `up_to_date`.
    pub action: &'static str,
    /// It exists and Flowgrid did not make it.
    pub foreign: bool,
    pub existing_version: Option<u64>,
    pub version: u64,
    pub name: String,
    pub path: String,
    pub body: String,
    pub changes: Vec<Change>,
}

fn version_of(meta: Option<&Value>) -> Option<u64> {
    meta.and_then(|m| m.get("version")).and_then(Value::as_u64)
}

/// `existing` is the `index_template` object from `GET _index_template/<name>`.
pub fn plan_template(s: &Settings, existing: Option<&Value>) -> Plan {
    let name = s.template_name().to_owned();
    let path = format!("/_index_template/{name}");
    let Some(e) = existing else {
        let body = template_body(s, 1);
        return Plan {
            action: "create",
            foreign: false,
            existing_version: None,
            version: 1,
            name,
            path,
            body: pretty(&body),
            changes: Vec::new(),
        };
    };
    let managed = e.pointer("/_meta/managed_by").and_then(Value::as_str) == Some("flowgrid");
    let have = if managed {
        version_of(e.get("_meta"))
    } else {
        None
    };
    // The same content as it is now, at the version it has: if that matches, nothing to do.
    let same_version = have.unwrap_or(1);
    let ours = normal(&template_body(s, same_version));
    if managed && loose_eq(&ours, &normal(e)) {
        return Plan {
            action: "up_to_date",
            foreign: false,
            existing_version: have,
            version: same_version,
            name,
            path,
            body: pretty(&template_body(s, same_version)),
            changes: Vec::new(),
        };
    }
    let version = have.map_or(1, |v| v + 1);
    let body = template_body(s, version);
    let mut changes = Vec::new();
    diff("", Some(&normal(e)), Some(&normal(&body)), &mut changes);
    Plan {
        action: "update",
        foreign: !managed,
        existing_version: have,
        version,
        name,
        path,
        body: pretty(&body),
        changes,
    }
}

fn policy_facts(policy: &Value) -> (Option<String>, Vec<String>) {
    let age = policy
        .get("states")
        .and_then(Value::as_array)
        .and_then(|states| states.iter().find(|s| s["name"] == "hot"))
        .and_then(|s| s.pointer("/transitions/0/conditions/min_index_age"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let patterns = policy
        .get("ism_template")
        .and_then(Value::as_array)
        .map(|t| {
            t.iter()
                .flat_map(|t| t["index_patterns"].as_array().cloned().unwrap_or_default())
                .filter_map(|p| p.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    (age, patterns)
}

#[derive(Clone, Debug, Serialize)]
pub struct PolicyPlan {
    #[serde(flatten)]
    pub plan: Plan,
    /// Documents are kept at least this many days...
    pub keep_min_days: u32,
    /// ...and at most this many.
    pub keep_max_days: u32,
    #[serde(skip)]
    pub seq: Option<(i64, i64)>,
}

/// `existing` is the answer of `GET _plugins/_ism/policies/<id>`.
pub fn plan_policy(s: &Settings, existing: Option<&Value>) -> PolicyPlan {
    let name = s.policy_name();
    let path = format!("/_plugins/_ism/policies/{name}");
    let body = policy_body(s);
    let wrap =
        |action: &'static str, foreign: bool, have: Option<u64>, changes: Vec<Change>, seq| {
            PolicyPlan {
                plan: Plan {
                    action,
                    foreign,
                    existing_version: have,
                    version: 1,
                    name: name.clone(),
                    path: path.clone(),
                    body: pretty(&body),
                    changes,
                },
                keep_min_days: s.retention_days,
                keep_max_days: policy_age_days(s),
                seq,
            }
        };
    let Some(e) = existing else {
        return wrap("create", false, None, Vec::new(), None);
    };
    let seq = e["_seq_no"].as_i64().zip(e["_primary_term"].as_i64());
    let policy = e.get("policy").unwrap_or(&Value::Null);
    let managed = policy["description"]
        .as_str()
        .is_some_and(|d| d.starts_with(POLICY_MARK));
    let (age, patterns) = policy_facts(policy);
    let (our_age, our_patterns) = policy_facts(&body["policy"]);
    if managed && age == our_age && patterns == our_patterns {
        return wrap("up_to_date", false, None, Vec::new(), seq);
    }
    let mut changes = Vec::new();
    if age != our_age {
        changes.push(Change {
            path: "states.hot.transitions.conditions.min_index_age".into(),
            from: age.unwrap_or_else(|| "(absent)".into()),
            to: our_age.unwrap_or_default(),
        });
    }
    if patterns != our_patterns {
        changes.push(Change {
            path: "ism_template.index_patterns".into(),
            from: format!("{patterns:?}"),
            to: format!("{our_patterns:?}"),
        });
    }
    wrap("update", !managed, None, changes, seq)
}

// ---------------------------------------------------------------------------------------
// Talking to the cluster

/// Credentials for one setup step, used and dropped.
pub fn once_auth(
    kind: &str,
    username: Option<String>,
    password: Option<String>,
    key: Option<String>,
) -> Result<Auth, String> {
    use super::config::{Secret, check_secret, check_username};
    match kind {
        "basic" => {
            let (user, pass) = (username.unwrap_or_default(), password.unwrap_or_default());
            check_username(&user)?;
            check_secret(&pass, "Password")?;
            Ok(Auth::Basic {
                username: user,
                password: Secret(pass),
            })
        }
        "api_key" => {
            let key = key.unwrap_or_default();
            check_secret(&key, "API key")?;
            Ok(Auth::ApiKey(Secret(key)))
        }
        _ => Err("Credentials: basic or api_key".into()),
    }
}

/// The stored sign-in, or `once` for this step only.
pub fn connect(app: &App, s: &Settings, once: Option<Auth>) -> Result<Conn, Failure> {
    let auth = match once {
        Some(auth) => auth,
        None => stored_auth(app, s).map_err(|_| {
            failure(
                Kind::Other,
                None,
                "",
                "the stored credentials cannot be opened",
                &[],
            )
        })?,
    };
    if s.url.is_empty() {
        return Err(failure(Kind::Other, None, "", "no address is set yet", &[]));
    }
    Conn::new(&s.url, &s.ca_pem, &auth, &app.shipping.tuning())
}

/// The answer's JSON when the status is wanted, the failure otherwise.
fn json_ok(conn: &Conn, reply: Reply) -> Result<Value, Failure> {
    if reply.status / 100 == 2 && reply.json.is_some() {
        Ok(reply.json.unwrap_or_default())
    } else {
        Err(conn.fail(&reply))
    }
}

#[derive(Serialize)]
pub struct Check {
    pub name: &'static str,
    /// `ok`, `failed`, `unverified` or `skipped`. A thing that could not be checked is never `ok`.
    pub state: &'static str,
    pub detail: String,
}

#[derive(Serialize, Default)]
pub struct Report {
    pub ok: bool,
    pub cluster_name: String,
    pub version: String,
    pub distribution: String,
    pub health: String,
    pub tls: String,
    pub authentication: String,
    pub checks: Vec<Check>,
    pub failure: Option<Failure>,
    pub elapsed_ms: u64,
}

fn check(name: &'static str, state: &'static str, detail: impl Into<String>) -> Check {
    Check {
        name,
        state,
        detail: detail.into(),
    }
}

fn major(version: &str) -> Option<u32> {
    version.split('.').next()?.parse().ok()
}

/// `GET /`, `_cluster/health`, and the checks that need nothing but reading.
pub async fn test_connection(app: &App, s: &Settings, once: Option<Auth>) -> Report {
    let started = Instant::now();
    let mut r = Report::default();
    let done = |mut r: Report, started: Instant| {
        r.elapsed_ms = started.elapsed().as_millis() as u64;
        r
    };
    let conn = match connect(app, s, once) {
        Ok(conn) => conn,
        Err(f) => {
            r.failure = Some(f);
            return done(r, started);
        }
    };
    let https = s.url.starts_with("https://");
    let root = match conn.call(Method::GET, &[], &[], None).await {
        Ok(reply) => reply,
        Err(f) => {
            r.tls = if f.kind == Kind::Tls {
                "failed".into()
            } else if https {
                "not reached".into()
            } else {
                "not used".into()
            };
            r.failure = Some(f);
            return done(r, started);
        }
    };
    r.tls = if https {
        "certificate trusted".into()
    } else {
        "not used (loopback)".into()
    };
    let info = match json_ok(&conn, root) {
        Ok(info) => info,
        Err(f) => {
            r.authentication = match f.kind {
                Kind::Unauthorized | Kind::Forbidden => "refused".into(),
                _ => "unknown".into(),
            };
            r.failure = Some(f);
            return done(r, started);
        }
    };
    r.authentication = if matches!(s.auth_kind, super::config::AuthKind::None) {
        "none sent".into()
    } else {
        "accepted".into()
    };
    r.cluster_name = info["cluster_name"].as_str().unwrap_or_default().to_owned();
    r.version = info
        .pointer("/version/number")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    r.distribution = info
        .pointer("/version/distribution")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if r.distribution != "opensearch" {
        r.failure = Some(failure(
            Kind::NotOpensearch,
            Some(200),
            "",
            "",
            conn.secrets(),
        ));
        return done(r, started);
    }
    if major(&r.version).is_none_or(|m| m < 2) {
        r.failure = Some(failure(
            Kind::VersionTooOld,
            Some(200),
            "",
            &format!("version {}", r.version),
            conn.secrets(),
        ));
        return done(r, started);
    }
    r.checks.push(check(
        "OpenSearch version",
        "ok",
        format!("{} {} (2.0 or later)", r.distribution, r.version),
    ));

    match conn
        .call(Method::GET, &["_cluster", "health"], &[], None)
        .await
    {
        Ok(reply) => match json_ok(&conn, reply) {
            Ok(health) => {
                r.health = health["status"].as_str().unwrap_or("unknown").to_owned();
                r.checks.push(check(
                    "Cluster health (cluster_monitor)",
                    "ok",
                    format!("status {}", r.health),
                ));
            }
            Err(f) => r
                .checks
                .push(check("Cluster health (cluster_monitor)", "failed", f.hint)),
        },
        Err(f) => r
            .checks
            .push(check("Cluster health (cluster_monitor)", "failed", f.hint)),
    }
    // Who the cluster thinks this is. Roles are names, not permissions: say so.
    match conn
        .call(
            Method::GET,
            &["_plugins", "_security", "api", "account"],
            &[],
            None,
        )
        .await
    {
        Ok(reply) if reply.status == 200 && reply.json.is_some() => {
            let account = reply.json.unwrap_or_default();
            let roles: Vec<&str> = account["roles"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            r.checks.push(check(
                "Signed in as",
                "ok",
                format!(
                    "{} with roles: {}",
                    account["user_name"].as_str().unwrap_or("?"),
                    if roles.is_empty() {
                        "none".into()
                    } else {
                        roles.join(", ")
                    }
                ),
            ));
        }
        Ok(reply) if matches!(reply.status, 400 | 404) => r.checks.push(check(
            "Signed in as",
            "skipped",
            "no security plugin on this cluster",
        )),
        _ => r.checks.push(check(
            "Signed in as",
            "unverified",
            "the account could not be read with these credentials",
        )),
    }
    // Reading the template is what the setup buttons need first.
    match conn.call(Method::GET, &["_index_template", s.template_name()], &[], None).await {
        Ok(reply) if reply.status == 200 || reply.status == 404 => r.checks.push(check("Reading index templates", "ok", if reply.status == 200 { "the template exists" } else { "no template yet" })),
        Ok(reply) if reply.status == 403 => r.checks.push(check("Reading index templates", "unverified", "not allowed with these credentials: fine for shipping, the setup buttons need other credentials")),
        _ => r.checks.push(check("Reading index templates", "unverified", "could not be checked")),
    }
    r.checks.push(check(
        "Writing documents",
        "unverified",
        "could not be verified without writing a document: use Send test event",
    ));
    r.ok = true;
    done(r, started)
}

#[derive(Serialize)]
pub struct Piece {
    /// `missing`, `up_to_date`, `outdated`, `foreign` or `unknown`.
    pub state: &'static str,
    pub plan: Plan,
    pub failure: Option<Failure>,
}

#[derive(Serialize)]
pub struct PolicyPiece {
    pub state: &'static str,
    pub plan: PolicyPlan,
    pub failure: Option<Failure>,
}

#[derive(Serialize)]
pub struct IndexPiece {
    pub name: String,
    /// `None` when the cluster could not be asked.
    pub exists: Option<bool>,
}

#[derive(Serialize)]
pub struct Inspection {
    pub reachable: bool,
    pub failure: Option<Failure>,
    pub template: Piece,
    pub retention: PolicyPiece,
    pub index: IndexPiece,
    /// Indices that exist now, match the pattern of the template and the policy, and are not
    /// named the way Flowgrid names them. Up to 20. The template would apply to indices made
    /// later with such names, and the retention policy would delete them.
    pub strangers: Vec<String>,
    /// `false` when the cluster could not be asked, so that an empty list means nothing.
    pub strangers_known: bool,
}

/// `<prefix>-YYYY`, `<prefix>-YYYY.MM` or `<prefix>-YYYY.MM.DD`: the three names Flowgrid makes.
pub fn is_ours(prefix: &str, name: &str) -> bool {
    let Some(rest) = name.strip_prefix(prefix).and_then(|r| r.strip_prefix('-')) else {
        return false;
    };
    let parts: Vec<&str> = rest.split('.').collect();
    let digits = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit());
    match parts.as_slice() {
        [y] => digits(y, 4),
        [y, m] => digits(y, 4) && digits(m, 2),
        [y, m, d] => digits(y, 4) && digits(m, 2) && digits(d, 2),
        _ => false,
    }
}

fn piece_state(plan: &Plan) -> &'static str {
    match (plan.action, plan.foreign) {
        ("create", _) => "missing",
        ("up_to_date", _) => "up_to_date",
        (_, true) => "foreign",
        _ => "outdated",
    }
}

async fn read_template(conn: &Conn, s: &Settings) -> Result<Option<Value>, Failure> {
    let reply = conn
        .call(
            Method::GET,
            &["_index_template", s.template_name()],
            &[],
            None,
        )
        .await?;
    if reply.status == 404 {
        return Ok(None);
    }
    let json = json_ok(conn, reply)?;
    Ok(json["index_templates"]
        .as_array()
        .and_then(|t| t.first())
        .map(|t| t["index_template"].clone()))
}

async fn read_policy(conn: &Conn, s: &Settings) -> Result<Option<Value>, Failure> {
    let name = s.policy_name();
    let reply = conn
        .call(
            Method::GET,
            &["_plugins", "_ism", "policies", &name],
            &[],
            None,
        )
        .await?;
    if reply.status == 404 {
        // Either the policy is missing, or ISM is not there: ISM's own answer says which.
        let reason = super::client::error_parts(reply.json.as_ref());
        if reason.1.contains("no handler found") {
            return Err(conn.fail(&Reply {
                status: 400,
                ..reply
            }));
        }
        return Ok(None);
    }
    json_ok(conn, reply).map(Some)
}

pub fn current_index(s: &Settings) -> String {
    index_name(&s.index_prefix, s.rotation, now())
}

/// The state of each object on the cluster, and what the buttons would send. When the cluster
/// cannot be read, the plans are those for an empty cluster and `reachable` says so.
pub async fn inspect(app: &App, s: &Settings, once: Option<Auth>) -> Inspection {
    let offline = |failure: Option<Failure>| Inspection {
        reachable: false,
        failure,
        template: {
            let plan = plan_template(s, None);
            Piece {
                state: "unknown",
                plan,
                failure: None,
            }
        },
        retention: {
            let plan = plan_policy(s, None);
            PolicyPiece {
                state: "unknown",
                plan,
                failure: None,
            }
        },
        index: IndexPiece {
            name: current_index(s),
            exists: None,
        },
        strangers: Vec::new(),
        strangers_known: false,
    };
    let conn = match connect(app, s, once) {
        Ok(conn) => conn,
        Err(f) => return offline(Some(f)),
    };
    let template = match read_template(&conn, s).await {
        Ok(existing) => {
            let plan = plan_template(s, existing.as_ref());
            Piece {
                state: piece_state(&plan),
                plan,
                failure: None,
            }
        }
        Err(f)
            if matches!(
                f.kind,
                Kind::Refused
                    | Kind::Dns
                    | Kind::Timeout
                    | Kind::Tls
                    | Kind::Redirect
                    | Kind::NotOpensearch
            ) =>
        {
            return offline(Some(f));
        }
        Err(f) => Piece {
            state: "unknown",
            plan: plan_template(s, None),
            failure: Some(f),
        },
    };
    let retention = match read_policy(&conn, s).await {
        Ok(existing) => {
            let plan = plan_policy(s, existing.as_ref());
            PolicyPiece {
                state: piece_state(&plan.plan),
                plan,
                failure: None,
            }
        }
        Err(f) => PolicyPiece {
            state: "unknown",
            plan: plan_policy(s, None),
            failure: Some(f),
        },
    };
    let name = current_index(s);
    let exists = match conn.call(Method::HEAD, &[&name], &[], None).await {
        Ok(reply) if reply.status == 200 => Some(true),
        Ok(reply) if reply.status == 404 => Some(false),
        _ => None,
    };
    // What else is already named like the pattern. Asked of the cluster, so it may be refused.
    let pattern = format!("{}-2*", s.index_prefix);
    let (strangers, strangers_known) = match conn
        .call(
            Method::GET,
            &["_cat", "indices", &pattern],
            &[("format", "json"), ("h", "index")],
            None,
        )
        .await
    {
        Ok(reply) if reply.status == 200 => {
            let mut names: Vec<String> = reply
                .json
                .as_ref()
                .and_then(Value::as_array)
                .map(|list| {
                    list.iter()
                        .filter_map(|i| i["index"].as_str())
                        .filter(|n| !is_ours(&s.index_prefix, n))
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            names.truncate(20);
            (names, true)
        }
        Ok(reply) if reply.status == 404 => (Vec::new(), true),
        _ => (Vec::new(), false),
    };
    Inspection {
        reachable: true,
        failure: None,
        template,
        retention,
        index: IndexPiece { name, exists },
        strangers,
        strangers_known,
    }
}

#[derive(Serialize)]
pub struct Applied {
    /// `created`, `updated`, `unchanged`, `needs_update` or `failed`.
    pub outcome: &'static str,
    pub plan: Option<Plan>,
    pub failure: Option<Failure>,
}

fn applied(outcome: &'static str, plan: Option<Plan>) -> Applied {
    Applied {
        outcome,
        plan,
        failure: None,
    }
}

fn failed(f: Failure) -> Applied {
    Applied {
        outcome: "failed",
        plan: None,
        failure: Some(f),
    }
}

/// Creates the template, or updates it when `update` says so. Without `update`, a template
/// that exists and differs is reported and left alone.
pub async fn apply_template(app: &App, s: &Settings, once: Option<Auth>, update: bool) -> Applied {
    let conn = match connect(app, s, once) {
        Ok(conn) => conn,
        Err(f) => return failed(f),
    };
    let existing = match read_template(&conn, s).await {
        Ok(existing) => existing,
        Err(f) => return failed(f),
    };
    let plan = plan_template(s, existing.as_ref());
    match plan.action {
        "up_to_date" => return applied("unchanged", Some(plan)),
        "update" if !update => return applied("needs_update", Some(plan)),
        _ => {}
    }
    let body = Body {
        bytes: plan.body.clone().into_bytes(),
        content_type: "application/json",
        gzip: false,
    };
    match conn
        .call(
            Method::PUT,
            &["_index_template", &plan.name],
            &[],
            Some(body),
        )
        .await
    {
        Ok(reply) if reply.status == 200 && reply.json.is_some() => {
            let outcome = if plan.action == "create" {
                "created"
            } else {
                "updated"
            };
            applied(outcome, Some(plan))
        }
        Ok(reply) => failed(conn.fail(&reply)),
        Err(f) => failed(f),
    }
}

#[derive(Serialize)]
pub struct AppliedPolicy {
    pub outcome: &'static str,
    pub plan: Option<PolicyPlan>,
    pub failure: Option<Failure>,
}

pub async fn apply_policy(
    app: &App,
    s: &Settings,
    once: Option<Auth>,
    update: bool,
) -> AppliedPolicy {
    let fail = |f: Failure| AppliedPolicy {
        outcome: "failed",
        plan: None,
        failure: Some(f),
    };
    let conn = match connect(app, s, once) {
        Ok(conn) => conn,
        Err(f) => return fail(f),
    };
    let existing = match read_policy(&conn, s).await {
        Ok(existing) => existing,
        Err(f) => return fail(f),
    };
    let plan = plan_policy(s, existing.as_ref());
    let outcome = |outcome: &'static str, plan: PolicyPlan| AppliedPolicy {
        outcome,
        plan: Some(plan),
        failure: None,
    };
    match plan.plan.action {
        "up_to_date" => return outcome("unchanged", plan),
        "update" if !update => return outcome("needs_update", plan),
        _ => {}
    }
    // An update names the version it replaces, so that two admins cannot overwrite each other.
    let mut query: Vec<(String, String)> = Vec::new();
    if plan.plan.action == "update" {
        let Some((seq, term)) = plan.seq else {
            return fail(failure(
                Kind::Other,
                None,
                "",
                "the policy's version could not be read",
                &[],
            ));
        };
        query.push(("if_seq_no".into(), seq.to_string()));
        query.push(("if_primary_term".into(), term.to_string()));
    }
    let query: Vec<(&str, &str)> = query
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let body = Body {
        bytes: plan.plan.body.clone().into_bytes(),
        content_type: "application/json",
        gzip: false,
    };
    match conn
        .call(
            Method::PUT,
            &["_plugins", "_ism", "policies", &plan.plan.name],
            &query,
            Some(body),
        )
        .await
    {
        Ok(reply) if reply.status / 100 == 2 && reply.json.is_some() => {
            let kind = if plan.plan.action == "create" {
                "created"
            } else {
                "updated"
            };
            outcome(kind, plan)
        }
        Ok(reply) => fail(conn.fail(&reply)),
        Err(f) => fail(f),
    }
}

#[derive(Serialize)]
pub struct Made {
    /// `created`, `exists` or `failed`.
    pub outcome: &'static str,
    pub index: String,
    pub failure: Option<Failure>,
}

/// The index of the current period, made now so that it gets the template's settings and the
/// retention policy before the first document arrives. Nothing happens if it exists.
pub async fn create_index(app: &App, s: &Settings, once: Option<Auth>) -> Made {
    let index = current_index(s);
    let fail = |index: String, f: Failure| Made {
        outcome: "failed",
        index,
        failure: Some(f),
    };
    let conn = match connect(app, s, once) {
        Ok(conn) => conn,
        Err(f) => return fail(index, f),
    };
    match conn
        .call(Method::PUT, &[&index], &[], Some(Body::json(&json!({}))))
        .await
    {
        Ok(reply) if reply.status == 200 => Made {
            outcome: "created",
            index,
            failure: None,
        },
        Ok(reply)
            if reply.status == 400
                && reply
                    .json
                    .as_ref()
                    .is_some_and(|j| j["error"]["type"] == "resource_already_exists_exception") =>
        {
            Made {
                outcome: "exists",
                index,
                failure: None,
            }
        }
        Ok(reply) => {
            let f = conn.fail(&reply);
            fail(index, f)
        }
        Err(f) => fail(index, f),
    }
}

#[derive(Serialize)]
pub struct Sent {
    pub outcome: &'static str,
    pub id: String,
    pub index: String,
    /// Seconds until a search found it.
    pub found_after: Option<f64>,
    pub failure: Option<Failure>,
}

fn random_id() -> String {
    let mut bytes = [0u8; 16];
    let _ = aws_lc_rs::rand::fill(&mut bytes);
    format!(
        "flowgrid-test-{}",
        bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
    )
}

/// One document, clearly labelled, with a random `_id`, written the way the shipper writes,
/// then looked for by that `_id`.
pub async fn send_test_event(app: &App, s: &Settings, once: Option<Auth>) -> Sent {
    let (id, index) = (random_id(), current_index(s));
    let bad = |f: Failure, id: &str, index: &str| Sent {
        outcome: "failed",
        id: id.to_owned(),
        index: index.to_owned(),
        found_after: None,
        failure: Some(f),
    };
    // The write is made as the account Flowgrid ships with: that is what is being tested. Looking
    // for the document and deleting it need rights that account should not have, so they use the
    // credentials for this step if there are any.
    let conn = match connect(app, s, None) {
        Ok(conn) => conn,
        Err(f) => return bad(f, &id, &index),
    };
    let reader = match once {
        Some(auth) => match connect(app, s, Some(auth)) {
            Ok(reader) => reader,
            Err(f) => return bad(f, &id, &index),
        },
        None => match connect(app, s, None) {
            Ok(reader) => reader,
            Err(f) => return bad(f, &id, &index),
        },
    };
    let doc = json!({
        "@timestamp": rfc3339(now() * 1000),
        "event_type": "test_event",
        "instance": s.instance,
        "line": "Flowgrid log shipping test event. It can be deleted.",
    });
    let item = super::docs::Item::new(index.clone(), id.clone(), &doc);
    let started = Instant::now();
    let body = Body {
        bytes: item.ndjson,
        content_type: "application/x-ndjson",
        gzip: false,
    };
    // `wait_for`: the document is searchable when the answer comes.
    match conn
        .call(
            Method::POST,
            &["_bulk"],
            &[
                ("refresh", "wait_for"),
                ("filter_path", "errors,items.*.status,items.*.error.type"),
            ],
            Some(body),
        )
        .await
    {
        Ok(reply) if reply.status == 200 => {
            let status = reply
                .json
                .as_ref()
                .and_then(|j| j.pointer("/items/0/create/status"))
                .and_then(Value::as_u64);
            if !matches!(status, Some(200..=299)) {
                let kind = reply
                    .json
                    .as_ref()
                    .and_then(|j| j.pointer("/items/0/create/error/type"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let code = status.and_then(|s| u16::try_from(s).ok());
                let kind_of = match code {
                    Some(403) => Kind::Forbidden,
                    Some(401) => Kind::Unauthorized,
                    Some(400) => Kind::BadRequest,
                    _ => Kind::ServerError,
                };
                return bad(
                    failure(kind_of, code, &kind, "", conn.secrets()),
                    &id,
                    &index,
                );
            }
        }
        Ok(reply) => return bad(conn.fail(&reply), &id, &index),
        Err(f) => return bad(f, &id, &index),
    }
    *app.shipping
        .test_event
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((index.clone(), id.clone()));
    let tuning = app.shipping.tuning();
    let found = look_for(&reader, &index, &id, &tuning).await;
    match found {
        Ok(true) => Sent {
            outcome: "found",
            id,
            index,
            found_after: Some(started.elapsed().as_secs_f64()),
            failure: None,
        },
        Ok(false) => Sent {
            outcome: "sent_not_found",
            id,
            index,
            found_after: None,
            failure: None,
        },
        // Writing worked, reading did not: normal for the least-privilege writer.
        Err(f) => Sent {
            outcome: "sent_not_verified",
            id,
            index,
            found_after: None,
            failure: Some(f),
        },
    }
}

async fn look_for(conn: &Conn, index: &str, id: &str, tuning: &Tuning) -> Result<bool, Failure> {
    let deadline = Instant::now() + tuning.find_for;
    loop {
        let query = json!({"query": {"ids": {"values": [id]}}, "size": 1, "_source": false});
        let reply = conn
            .call(
                Method::POST,
                &[index, "_search"],
                &[("filter_path", "hits.hits._id")],
                Some(Body::json(&query)),
            )
            .await?;
        let json = json_ok(conn, reply)?;
        if json.pointer("/hits/hits/0/_id").and_then(Value::as_str) == Some(id) {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[derive(Serialize)]
pub struct Removed {
    pub outcome: &'static str,
    pub failure: Option<Failure>,
}

/// Deletes the one document the last test event made, and nothing else.
pub async fn remove_test_event(app: &App, s: &Settings, once: Option<Auth>, id: &str) -> Removed {
    let known = app
        .shipping
        .test_event
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let Some((index, known_id)) = known.filter(|(_, k)| k == id) else {
        return Removed {
            outcome: "unknown",
            failure: None,
        };
    };
    let conn = match connect(app, s, once) {
        Ok(conn) => conn,
        Err(f) => {
            return Removed {
                outcome: "failed",
                failure: Some(f),
            };
        }
    };
    let reply = conn
        .call(
            Method::DELETE,
            &[&index, "_doc", &known_id],
            &[("refresh", "true")],
            None,
        )
        .await;
    match reply {
        Ok(reply) if reply.status == 200 || reply.status == 404 => {
            *app.shipping
                .test_event
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
            Removed {
                outcome: if reply.status == 200 {
                    "removed"
                } else {
                    "already_gone"
                },
                failure: None,
            }
        }
        Ok(reply) => Removed {
            outcome: "failed",
            failure: Some(conn.fail(&reply)),
        },
        Err(f) => Removed {
            outcome: "failed",
            failure: Some(f),
        },
    }
}
