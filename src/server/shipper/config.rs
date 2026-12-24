//! What an admin sets, and the checks that make a value safe to put in a URL, a path or an
//! index name. Everything here is pure: no database, no network.

use crate::net::is_loopback;
use reqwest::Url;
use serde::{Deserialize, Serialize};

/// OpenSearch refuses index names longer than this many bytes.
pub const INDEX_NAME_MAX: usize = 255;
pub const PREFIX_MAX: usize = 100;
/// A step-log line longer than this is cut, with a marker.
pub const LINE_MAX: usize = 16 * 1024;

/// How the time part of an index name is cut: a day, a month or a year.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rotation {
    Daily,
    Monthly,
    Yearly,
}

impl Rotation {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "daily" => Some(Self::Daily),
            "monthly" => Some(Self::Monthly),
            "yearly" => Some(Self::Yearly),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Daily => "daily",
            Self::Monthly => "monthly",
            Self::Yearly => "yearly",
        }
    }

    /// Days an index can stay open for writing, counted from its creation. The retention
    /// policy adds this to the age it asks for: ISM counts from the creation of the index.
    pub fn period_days(self) -> u32 {
        match self {
            Self::Daily => 1,
            Self::Monthly => 31,
            Self::Yearly => 366,
        }
    }
}

/// Days since 1970-01-01 into year, month, day of the proleptic Gregorian calendar.
/// (Howard Hinnant's `civil_from_days`.) No time zone is involved anywhere here.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// The time part of an index name, from the UTC time of the event it holds.
pub fn suffix(rotation: Rotation, epoch_secs: i64) -> String {
    let (y, m, d) = civil(epoch_secs.div_euclid(86_400));
    match rotation {
        Rotation::Daily => format!("{y:04}.{m:02}.{d:02}"),
        Rotation::Monthly => format!("{y:04}.{m:02}"),
        Rotation::Yearly => format!("{y:04}"),
    }
}

pub fn index_name(prefix: &str, rotation: Rotation, epoch_secs: i64) -> String {
    format!("{prefix}-{}", suffix(rotation, epoch_secs))
}

/// RFC 3339, UTC, with milliseconds: `2026-12-22T09:30:00.123Z`.
pub fn rfc3339(epoch_millis: i64) -> String {
    let secs = epoch_millis.div_euclid(1000);
    let (y, m, d) = civil(secs.div_euclid(86_400));
    let in_day = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        in_day / 3600,
        in_day % 3600 / 60,
        in_day % 60,
        epoch_millis.rem_euclid(1000)
    )
}

/// `flowgrid`, `acme-ci.prod`: lowercase letters, digits, `-`, `_` and `.`, 1 to 100 of them.
/// Never first `_`, `-`, `+` or `.` (a dot first is how OpenSearch names its own indices), and
/// no `..`. What it must not contain is what is left out of the allowed set: `/ \ * ? # ,`,
/// spaces, `+`, `:`, quotes and anything above ASCII.
pub fn check_prefix(prefix: &str) -> Result<(), String> {
    let first_ok = prefix
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    if prefix.len() > PREFIX_MAX || !first_ok {
        return Err(
            "Index prefix: 1 to 100 characters, starting with a lowercase letter or digit".into(),
        );
    }
    let allowed = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b);
    if !prefix.bytes().all(allowed) || prefix.contains("..") {
        return Err(
            "Index prefix: only lowercase letters, digits, - _ and . (never two dots in a row)"
                .into(),
        );
    }
    // OpenSearch's own indices and the security plugin's have names that start like these: a
    // template or a retention policy on such a pattern could reach them.
    let lower = prefix.to_ascii_lowercase();
    if ["security", "opendistro", "opensearch"]
        .iter()
        .any(|p| lower.starts_with(p))
    {
        return Err(
            "Index prefix: not one that starts with security, opendistro or opensearch, which OpenSearch keeps for itself".into(),
        );
    }
    // The longest name this prefix will make must still be a legal index name.
    debug_assert!(index_name(prefix, Rotation::Daily, 0).len() <= INDEX_NAME_MAX);
    Ok(())
}

/// The name of this Flowgrid server inside every document and `_id`.
pub fn check_instance(name: &str) -> Result<(), String> {
    let ok = (1..=64).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b));
    if ok {
        Ok(())
    } else {
        Err("Instance name: 1 to 64 of a-z 0-9 - _ . , starting with a letter or digit".into())
    }
}

/// The cluster's address: `https://host[:port][/base/path]`, in its one normal form, without
/// a trailing slash. `http` only for a loopback address. Nothing that could carry a second
/// meaning to the HTTP library or the server: no user name or password, no query, no fragment,
/// no `..`, no percent signs, no backslash, no spaces.
pub fn check_url(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    let bad = |why: &str| Err(format!("Address: {why}"));
    if raw.is_empty() || raw.len() > 256 {
        return bad("1 to 256 characters");
    }
    // Checked on the text, because `Url` quietly drops tabs and line breaks.
    if !raw.bytes().all(|b| b.is_ascii_graphic()) || raw.contains('\\') {
        return bad("no spaces, control characters, backslashes or non-ASCII characters");
    }
    // `https:host` and `https:/host` are read as `https://host` by a URL parser: not here.
    let lower = raw.to_ascii_lowercase();
    if !lower.starts_with("https://") && !lower.starts_with("http://") {
        return bad("starts with https://");
    }
    let Ok(url) = Url::parse(raw) else {
        return bad("not a valid URL");
    };
    match url.scheme() {
        "https" => {}
        "http" if is_loopback(&url) => {}
        "http" => return bad("https is required (http only for localhost)"),
        _ => return bad("starts with https://"),
    }
    if url.host().is_none() || url.cannot_be_a_base() {
        return bad("a host name is missing");
    }
    if !url.username().is_empty() || url.password().is_some() || raw.contains('@') {
        return bad("no user name or password in the address, use the authentication fields");
    }
    if url.query().is_some() || raw.contains('?') {
        return bad("no query string");
    }
    if url.fragment().is_some() || raw.contains('#') {
        return bad("no #fragment");
    }
    // The text as written: a URL parser quietly resolves `..` and `.`, and this must not.
    let written = raw.split_once("://").map_or("", |(_, rest)| rest);
    let path = written.find('/').map_or("", |at| &written[at..]);
    let path = path.strip_prefix('/').unwrap_or(path);
    let segments: Vec<&str> = path.strip_suffix('/').unwrap_or(path).split('/').collect();
    let segments: Vec<&str> = if segments == [""] {
        Vec::new()
    } else {
        segments
    };
    let plain = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
    };
    if segments.len() > 4 || !segments.iter().all(|s| plain(s)) {
        return bad("the path, if any, is a base path of letters, digits and - . _ ~");
    }
    let mut out = format!(
        "{}://{}",
        url.scheme(),
        url.host_str().unwrap_or_default().to_owned()
    );
    if let Some(port) = url.port() {
        out.push_str(&format!(":{port}"));
    }
    for s in segments {
        out.push('/');
        out.push_str(s);
    }
    Ok(out)
}

/// The address of OpenSearch Dashboards, for a link. https only, no credentials.
pub fn check_dashboards_url(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(String::new());
    }
    let ok = raw.len() <= 256
        && raw.bytes().all(|b| b.is_ascii_graphic())
        && Url::parse(raw).is_ok_and(|u| {
            u.scheme() == "https"
                && u.host().is_some()
                && u.username().is_empty()
                && u.password().is_none()
        });
    if ok {
        Ok(raw.to_owned())
    } else {
        Err("Dashboards address: an https address without a user name or password".into())
    }
}

/// A pasted CA: one or more certificates in PEM, nothing else. A private key pasted by
/// mistake is refused, not stored.
pub fn check_ca(pem: &str) -> Result<String, String> {
    let pem = pem.trim();
    if pem.is_empty() {
        return Ok(String::new());
    }
    if pem.len() > 32 * 1024 || pem.contains("PRIVATE KEY") {
        return Err(
            "CA certificate: certificates only, at most 32 KiB, never a private key".into(),
        );
    }
    match reqwest::Certificate::from_pem_bundle(pem.as_bytes()) {
        Ok(found) if !found.is_empty() => Ok(format!("{pem}\n")),
        _ => Err("CA certificate: not a PEM certificate".into()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthKind {
    None,
    Basic,
    ApiKey,
}

impl AuthKind {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "none" => Some(Self::None),
            "basic" => Some(Self::Basic),
            "api_key" => Some(Self::ApiKey),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Basic => "basic",
            Self::ApiKey => "api_key",
        }
    }
}

/// A password or key. Its debug output says nothing.
#[derive(Clone)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

/// How requests to the cluster sign in. Stored sealed, or given once for one setup step.
#[derive(Clone, Debug)]
pub enum Auth {
    None,
    Basic {
        username: String,
        password: Secret,
    },
    ApiKey(Secret),
    /// `Authorization: Bearer`: the AI assistant's key.
    Bearer(Secret),
}

impl Auth {
    /// Every secret text in it, so that an error message can be scrubbed of them.
    pub fn secrets(&self) -> Vec<String> {
        use base64::Engine;
        match self {
            Auth::None => Vec::new(),
            // The header carries `user:password` in base64: that is a secret too.
            Auth::Basic { username, password } => vec![
                password.0.clone(),
                base64::engine::general_purpose::STANDARD
                    .encode(format!("{username}:{}", password.0)),
            ],
            Auth::ApiKey(key) | Auth::Bearer(key) => vec![key.0.clone()],
        }
    }
}

/// A secret that travels in a header: no control characters, a sane length.
pub fn check_secret(text: &str, what: &str) -> Result<(), String> {
    if text.is_empty() || text.len() > 1024 || text.chars().any(char::is_control) {
        return Err(format!(
            "{what}: 1 to 1024 characters, no control characters"
        ));
    }
    Ok(())
}

pub fn check_username(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 256
        || name.contains(':')
        || name.chars().any(char::is_control)
    {
        return Err("User name: 1 to 256 characters, no colon, no control characters".into());
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Kinds {
    pub step_logs: bool,
    pub audit_events: bool,
    pub run_events: bool,
}

impl Kinds {
    pub fn any(self) -> bool {
        self.step_logs || self.audit_events || self.run_events
    }
}

/// One row of `log_shipping_destinations`.
#[derive(Clone)]
pub struct Settings {
    pub enabled: bool,
    pub paused: bool,
    pub url: String,
    pub auth_kind: AuthKind,
    pub username: String,
    pub sealed_secret: Option<Vec<u8>>,
    pub secret_hint: String,
    pub ca_pem: String,
    pub index_prefix: String,
    pub rotation: Rotation,
    pub instance: String,
    pub kinds: Kinds,
    pub ship_existing: bool,
    pub batch_documents: usize,
    pub batch_bytes: usize,
    pub flush_seconds: u64,
    pub gzip: bool,
    pub shards: u32,
    pub replicas: u32,
    pub refresh_seconds: u32,
    pub retention_days: u32,
    pub dashboards_url: String,
    pub first_run_id: i64,
    pub documents_shipped: i64,
    pub documents_skipped: i64,
    pub last_success_at: Option<i64>,
}

// Not derived: `{:?}` of a derived one prints the sealed secret, byte by byte, and its hint.
impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sealed = self
            .sealed_secret
            .as_ref()
            .map(|_| format_args!("[redacted]"));
        f.debug_struct("Settings")
            .field("enabled", &self.enabled)
            .field("paused", &self.paused)
            .field("url", &self.url)
            .field("auth_kind", &self.auth_kind)
            .field("username", &self.username)
            .field("sealed_secret", &sealed)
            .field("secret_hint", &format_args!("[redacted]"))
            .field("ca_pem", &self.ca_pem)
            .field("index_prefix", &self.index_prefix)
            .field("rotation", &self.rotation)
            .field("instance", &self.instance)
            .field("kinds", &self.kinds)
            .field("ship_existing", &self.ship_existing)
            .field("batch_documents", &self.batch_documents)
            .field("batch_bytes", &self.batch_bytes)
            .field("flush_seconds", &self.flush_seconds)
            .field("gzip", &self.gzip)
            .field("shards", &self.shards)
            .field("replicas", &self.replicas)
            .field("refresh_seconds", &self.refresh_seconds)
            .field("retention_days", &self.retention_days)
            .field("dashboards_url", &self.dashboards_url)
            .field("first_run_id", &self.first_run_id)
            .field("documents_shipped", &self.documents_shipped)
            .field("documents_skipped", &self.documents_skipped)
            .field("last_success_at", &self.last_success_at)
            .finish()
    }
}

impl Settings {
    /// The pattern of every index this prefix makes, whatever the rotation: the prefix, a dash
    /// and a year. Narrower than `<prefix>-*` on purpose, so that an index of someone else's whose
    /// name only starts with the prefix is not given this template or this retention policy.
    pub fn pattern(&self) -> String {
        format!("{}-2*", self.index_prefix)
    }

    pub fn template_name(&self) -> &str {
        &self.index_prefix
    }

    pub fn policy_name(&self) -> String {
        format!("{}-retention", self.index_prefix)
    }
}

/// What the settings form may change. Every field is optional: what is absent stays.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Form {
    pub url: Option<String>,
    pub auth_kind: Option<String>,
    pub username: Option<String>,
    /// `None` keeps the stored secret. An empty text removes it.
    pub secret: Option<String>,
    pub ca_pem: Option<String>,
    pub index_prefix: Option<String>,
    pub rotation: Option<String>,
    pub instance: Option<String>,
    pub ship_step_logs: Option<bool>,
    pub ship_audit_events: Option<bool>,
    pub ship_run_events: Option<bool>,
    pub ship_existing: Option<bool>,
    pub batch_documents: Option<i64>,
    pub batch_bytes: Option<i64>,
    pub flush_seconds: Option<i64>,
    pub gzip: Option<bool>,
    pub index_shards: Option<i64>,
    pub index_replicas: Option<i64>,
    pub refresh_seconds: Option<i64>,
    pub retention_days: Option<i64>,
    pub dashboards_url: Option<String>,
}

fn within(value: i64, low: i64, high: i64, what: &str) -> Result<i64, String> {
    if (low..=high).contains(&value) {
        Ok(value)
    } else {
        Err(format!("{what}: {low} to {high}"))
    }
}

impl Form {
    /// The settings after the change, and the new secret if one was given. Nothing is
    /// stored here, and nothing is changed if any field is wrong.
    pub fn apply(self, mut s: Settings) -> Result<(Settings, Option<String>), String> {
        let address = s.url.clone();
        if let Some(url) = self.url {
            s.url = if url.trim().is_empty() {
                String::new()
            } else {
                check_url(&url)?
            };
        }
        let before = s.auth_kind;
        if let Some(kind) = self.auth_kind {
            s.auth_kind = AuthKind::parse(&kind).ok_or("Authentication: none, basic or api_key")?;
        }
        if let Some(name) = self.username {
            if !name.is_empty() {
                check_username(&name)?;
            }
            s.username = name;
        }
        let mut secret = self.secret;
        // Whatever is typed is checked, even where it will not be used.
        if let Some(text) = &secret
            && !text.is_empty()
        {
            check_secret(text, "Password or key")?;
        }
        // Another kind of sign-in does not inherit the old secret.
        if s.auth_kind != before && secret.is_none() {
            secret = Some(String::new());
        }
        if s.auth_kind == AuthKind::None {
            s.username.clear();
            secret = Some(String::new());
        }
        // The stored password or key never goes to a new place on its own: whoever may change
        // the address could otherwise point it at a host of their own and read the secret there.
        if s.url != address && secret.is_none() && s.sealed_secret.is_some() {
            return Err(
                "Password or key: type it again when the address changes. The stored one is never sent to a new address."
                    .into(),
            );
        }
        if s.auth_kind == AuthKind::Basic && !s.username.is_empty() {
            check_username(&s.username)?;
        }
        if let Some(pem) = self.ca_pem {
            s.ca_pem = check_ca(&pem)?;
        }
        if let Some(prefix) = self.index_prefix {
            check_prefix(&prefix)?;
            s.index_prefix = prefix;
        }
        if let Some(rotation) = self.rotation {
            s.rotation = Rotation::parse(&rotation).ok_or("Rotation: daily, monthly or yearly")?;
        }
        if let Some(instance) = self.instance {
            check_instance(&instance)?;
            s.instance = instance;
        }
        s.kinds.step_logs = self.ship_step_logs.unwrap_or(s.kinds.step_logs);
        s.kinds.audit_events = self.ship_audit_events.unwrap_or(s.kinds.audit_events);
        s.kinds.run_events = self.ship_run_events.unwrap_or(s.kinds.run_events);
        s.ship_existing = self.ship_existing.unwrap_or(s.ship_existing);
        s.gzip = self.gzip.unwrap_or(s.gzip);
        if let Some(n) = self.batch_documents {
            s.batch_documents = within(n, 1, 5000, "Documents per batch")? as usize;
        }
        if let Some(n) = self.batch_bytes {
            s.batch_bytes = within(n, 16 * 1024, 10 * 1024 * 1024, "Bytes per batch")? as usize;
        }
        if let Some(n) = self.flush_seconds {
            s.flush_seconds = within(n, 1, 60, "Flush interval in seconds")? as u64;
        }
        if let Some(n) = self.index_shards {
            s.shards = within(n, 1, 20, "Shards")? as u32;
        }
        if let Some(n) = self.index_replicas {
            s.replicas = within(n, 0, 5, "Replicas")? as u32;
        }
        if let Some(n) = self.refresh_seconds {
            s.refresh_seconds = within(n, 1, 60, "Refresh interval in seconds")? as u32;
        }
        if let Some(n) = self.retention_days {
            s.retention_days = within(n, 1, 3650, "Retention in days")? as u32;
        }
        if let Some(url) = self.dashboards_url {
            s.dashboards_url = check_dashboards_url(&url)?;
        }
        Ok((s, secret))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sealed_secret_and_its_hint_are_not_printed() {
        let mut settings = crate::server::shipper::tests::settings_for("logs");
        settings.sealed_secret = Some(vec![251, 252, 253, 254]);
        settings.secret_hint = "hint-ab".into();
        let shown = format!("{settings:?}");
        assert!(
            shown.contains("[redacted]") && shown.contains("os.example"),
            "{shown}"
        );
        for secret in ["251, 252", "hint-ab"] {
            assert!(!shown.contains(secret), "{shown}");
        }
    }

    #[test]
    fn index_suffix_at_the_edges_of_a_day_a_month_and_a_year() {
        // 2025-12-31 23:59:59 and 2026-01-01 00:00:00 UTC.
        let (last, first) = (1_767_225_599, 1_767_225_600);
        let at = |r, t| suffix(r, t);
        assert_eq!(at(Rotation::Daily, last), "2025.12.31");
        assert_eq!(at(Rotation::Daily, first), "2026.01.01");
        assert_eq!(at(Rotation::Monthly, last), "2025.12");
        assert_eq!(at(Rotation::Monthly, first), "2026.01");
        assert_eq!(at(Rotation::Yearly, last), "2025");
        assert_eq!(at(Rotation::Yearly, first), "2026");
        // A leap day, its last second, and the day after. Before 1970 too.
        assert_eq!(at(Rotation::Daily, 1_709_164_800), "2024.02.29");
        assert_eq!(at(Rotation::Daily, 1_709_251_199), "2024.02.29");
        assert_eq!(at(Rotation::Daily, 1_709_251_200), "2024.03.01");
        assert_eq!(at(Rotation::Daily, 0), "1970.01.01");
        assert_eq!(at(Rotation::Daily, -1), "1969.12.31");
        assert_eq!(at(Rotation::Monthly, 1_709_251_199), "2024.02");
        assert_eq!(index_name("ci", Rotation::Monthly, first), "ci-2026.01");
    }

    #[test]
    fn timestamps_are_utc_rfc3339() {
        assert_eq!(rfc3339(1_767_225_599_999), "2025-12-31T23:59:59.999Z");
        assert_eq!(rfc3339(1_767_225_600_000), "2026-01-01T00:00:00.000Z");
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00.000Z");
    }

    #[test]
    fn the_longest_name_still_fits() {
        let prefix = "a".repeat(PREFIX_MAX);
        assert!(check_prefix(&prefix).is_ok());
        assert!(check_prefix(&"a".repeat(PREFIX_MAX + 1)).is_err());
        for rotation in [Rotation::Daily, Rotation::Monthly, Rotation::Yearly] {
            assert!(index_name(&prefix, rotation, 0).len() <= INDEX_NAME_MAX);
        }
        // The policy and the template carry the prefix too.
        assert!(format!("{prefix}-retention").len() <= INDEX_NAME_MAX);
    }

    #[test]
    fn prefixes_with_tricks_are_refused() {
        for bad in [
            "",
            "_x",
            "-x",
            "+x",
            ".x",
            "a..b",
            "Upper",
            "a/b",
            "a\\b",
            "a*",
            "a?",
            "a#",
            "a,b",
            "a b",
            "a\r\nb",
            "a%2fb",
            "a:b",
            "a\"b",
            "a|b",
            "a<b",
            "é",
            "a\0b",
            "a+b",
            "security",
            "security-auditlog",
            "opendistro-x",
            "opensearch-sap-log-types-config",
        ] {
            assert!(check_prefix(bad).is_err(), "{bad:?}");
        }
        for good in ["flowgrid", "acme-ci.prod", "a", "9lives", "a_b-c.d"] {
            assert!(check_prefix(good).is_ok(), "{good}");
        }
    }

    #[test]
    fn addresses_are_checked() {
        let ok = |s: &str| check_url(s);
        assert_eq!(
            ok("https://os.example:9200").as_deref(),
            Ok("https://os.example:9200")
        );
        assert_eq!(
            ok("https://os.example/").as_deref(),
            Ok("https://os.example")
        );
        assert_eq!(
            ok(" https://os.example/search/ ").as_deref(),
            Ok("https://os.example/search")
        );
        assert_eq!(
            ok("HTTPS://OS.Example").as_deref(),
            Ok("https://os.example")
        );
        assert!(ok("http://127.0.0.1:9200").is_ok());
        assert!(ok("http://localhost:9200").is_ok());
        assert!(ok("http://[::1]:9200").is_ok());
        for bad in [
            "",
            "http://os.example",
            "http://10.0.0.1:9200",
            "ftp://os.example",
            "file:///etc/passwd",
            "https://user@os.example",
            "https://user:pass@os.example",
            "https://os.example?x=1",
            "https://os.example/?",
            "https://os.example#x",
            "https://os.example/a/../b",
            "https://os.example/a/./b",
            "https://os.example//b",
            "https://os.example/a%2fb",
            "https://os.example/a\\b",
            "https://os.example/a b",
            "https://os.example/\r\nHost: x",
            "https://os.example/a\nb",
            "https://os\t.example",
            "https://",
            "https:os.example",
            "https://os.example/é",
            "https://os.example:99999",
            "https://os.example/a/b/c/d/e",
        ] {
            assert!(ok(bad).is_err(), "{bad:?} was accepted");
        }
        assert!(ok(&format!("https://{}.example", "a".repeat(300))).is_err());
        // A line break pasted after the address is trimmed, one inside is refused.
        assert_eq!(
            ok("https://os.example/\n").as_deref(),
            Ok("https://os.example")
        );
        // Tabs and line breaks inside, which a URL parser would drop.
        assert!(ok("https://os.exa\tmple").is_err());
        assert!(ok("https://os.exa\nmple").is_err());
    }

    #[test]
    fn dashboards_links_are_https_without_credentials() {
        assert!(check_dashboards_url("").is_ok());
        assert!(check_dashboards_url("https://dash.example/app/discover#/").is_ok());
        for bad in [
            "http://dash.example",
            "https://u:p@dash.example",
            "javascript:alert(1)",
            "https://d.example/ x",
        ] {
            assert!(check_dashboards_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_pasted_private_key_is_refused() {
        assert!(check_ca("-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----").is_err());
        assert!(check_ca("not a certificate").is_err());
        assert!(check_ca("").is_ok());
    }

    #[test]
    fn secrets_debug_as_redacted() {
        let auth = Auth::Basic {
            username: "w".into(),
            password: Secret("hunter2".into()),
        };
        assert!(!format!("{auth:?}").contains("hunter2"));
    }
}
