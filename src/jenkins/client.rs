//! A read-only client for the Jenkins JSON and XML API. It can only GET: the HTTP client is
//! private to this file and nothing here takes a method. Everything that comes back is
//! hostile until read: size-capped, bounded in count and depth, and cleaned of control
//! characters before anyone sees it.

use super::findings::clean;
use crate::net::is_loopback;
use reqwest::{Certificate, Url, redirect};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// An API token. Printing it, in any way, says `[redacted]`, and every copy is overwritten
/// with zeros when it is dropped.
#[derive(Clone)]
pub struct Secret(zeroize::Zeroizing<String>);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Secret(zeroize::Zeroizing::new(value.into()))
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

impl std::fmt::Display for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

#[derive(Clone, Debug)]
pub struct Limits {
    pub request_timeout: Duration,
    /// Bytes of one answer.
    pub body: usize,
    pub jobs: usize,
    /// Folders followed. Each is a request and a queue entry, so a Jenkins cannot make the
    /// listing grow without end by answering with folders.
    pub folders: usize,
    pub folder_depth: usize,
    /// Requests in the life of one client.
    pub requests: usize,
    /// Wait between two requests, so that a big Jenkins is not hammered.
    pub pause: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            request_timeout: Duration::from_secs(30),
            body: 5 * 1024 * 1024,
            jobs: 5000,
            folders: 5000,
            folder_depth: 10,
            requests: 12_000,
            pause: Duration::from_millis(20),
        }
    }
}

pub struct Config {
    pub url: String,
    pub user: String,
    pub token: Secret,
    /// PEM, for a private CA. There is no way to skip verification.
    pub ca_pem: Option<String>,
    /// The admin ticked "allow plain http, credentials are sent unencrypted".
    pub allow_plain_http: bool,
    pub limits: Limits,
}

/// What went wrong, without the address, the user name or the token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The configuration is not acceptable.
    Config(&'static str),
    Status(u16),
    /// Jenkins answered with a redirect that leads off its own address.
    Redirected,
    TooLarge,
    Budget,
    Cancelled,
    Timeout,
    Certificate,
    Connect,
    /// An answer that is not what the API sends.
    Format(&'static str),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Config(why) => f.write_str(why),
            Error::Status(401) => f.write_str("Jenkins refused the user name or token (401)"),
            Error::Status(403) => {
                f.write_str("Jenkins refused access (403): the user may not read this")
            }
            Error::Status(404) => f.write_str("not found (404): is the address the Jenkins root?"),
            Error::Status(code) => write!(f, "Jenkins answered with status {code}"),
            Error::Redirected => {
                f.write_str("Jenkins redirected somewhere else, which is never followed")
            }
            Error::TooLarge => f.write_str("an answer was larger than the size limit"),
            Error::Budget => f.write_str("the request budget for one scan is used up"),
            Error::Cancelled => f.write_str("cancelled by an admin"),
            Error::Timeout => f.write_str("Jenkins did not answer in time"),
            Error::Certificate => {
                f.write_str("the certificate is not trusted: add the CA that signed it")
            }
            Error::Connect => f.write_str("cannot connect to Jenkins"),
            Error::Format(why) => write!(f, "Jenkins sent something unexpected: {why}"),
        }
    }
}

impl std::error::Error for Error {}

pub struct Client {
    http: reqwest::Client,
    /// Set from outside to stop the scan at the next request.
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    base: Url,
    user: String,
    token: Secret,
    limits: Limits,
    used: AtomicUsize,
}

/// A job as the listing names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRef {
    /// Folder names and the job's own, with `/` between.
    pub path: String,
    pub class: String,
}

#[derive(Debug, Default)]
pub struct Discovered {
    pub jobs: Vec<JobRef>,
    pub folders: Vec<String>,
    /// A cap was hit: not everything was listed.
    pub truncated: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plugin {
    pub name: String,
    pub version: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub name: String,
    pub labels: Vec<String>,
    pub executors: u32,
    pub online: bool,
}

#[derive(Debug)]
pub struct Identity {
    pub version: String,
    pub name: String,
    pub full_name: String,
    pub anonymous: bool,
}

fn host_refused(url: &Url) -> bool {
    use std::net::IpAddr;
    let Some(host) = url.host_str() else {
        return true;
    };
    let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() else {
        return false;
    };
    // The cloud metadata service and its kin: never a Jenkins.
    match ip {
        IpAddr::V4(v4) => v4.is_link_local() || v4.is_unspecified() || v4.is_broadcast(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            // `::ffff:169.254.169.254` is the same address as the IPv4 one.
            Some(v4) => v4.is_link_local() || v4.is_unspecified() || v4.is_broadcast(),
            None => v6.is_unspecified() || (v6.segments()[0] & 0xffc0) == 0xfe80,
        },
    }
}

/// The address of a Jenkins, checked. `https` unless the plain-http box was ticked.
pub fn check_url(text: &str, allow_plain_http: bool) -> Result<Url, Error> {
    let url = Url::parse(text.trim()).map_err(|_| Error::Config("the address is not a URL"))?;
    match url.scheme() {
        "https" => {}
        "http" if allow_plain_http => {}
        "http" => {
            return Err(Error::Config(
                "the address must be https (or tick the plain http box)",
            ));
        }
        _ => return Err(Error::Config("the address must be https")),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Error::Config(
            "the address must not hold a user name or password",
        ));
    }
    if url.query().is_some() || url.fragment().is_some() || url.host_str().is_none() {
        return Err(Error::Config(
            "the address is the root of Jenkins: no query or fragment",
        ));
    }
    if host_refused(&url) {
        return Err(Error::Config("that address is not one a Jenkins can have"));
    }
    if text.len() > 512 {
        return Err(Error::Config("the address is too long"));
    }
    Ok(url)
}

/// One path segment of a job, safe to put in a URL.
fn segment_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.contains('/')
        && !name.chars().any(char::is_control)
        && name != "."
        && name != ".."
}

fn encode(segment: &str) -> String {
    let mut out = String::new();
    for b in segment.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn map_error(e: &reqwest::Error) -> Error {
    if e.is_timeout() {
        return Error::Timeout;
    }
    let mut chain = String::new();
    let mut source: Option<&dyn std::error::Error> = Some(e);
    while let Some(s) = source {
        chain.push_str(&s.to_string().to_lowercase());
        chain.push(' ');
        source = s.source();
    }
    if chain.contains("certificate")
        || chain.contains("unknownissuer")
        || chain.contains("invalid peer")
    {
        Error::Certificate
    } else if e.is_connect() || e.is_request() {
        Error::Connect
    } else {
        Error::Format("the connection broke")
    }
}

impl Client {
    pub fn new(config: Config) -> Result<Self, Error> {
        let mut base = check_url(&config.url, config.allow_plain_http)?;
        let path = base.path().trim_end_matches('/').to_owned();
        base.set_path(&path);
        let origin = base.origin();
        let mut builder = reqwest::Client::builder()
            .user_agent(concat!(
                "millgate/",
                env!("CARGO_PKG_VERSION"),
                " (migration, read-only)"
            ))
            .timeout(config.limits.request_timeout)
            .https_only(!config.allow_plain_http)
            // Only to itself, and not far: a redirect to another host never gets a request.
            .redirect(redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() < 3 && attempt.url().origin() == origin {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }));
        if is_loopback(&base) {
            builder = builder.no_proxy();
        }
        if let Some(pem) = config.ca_pem.as_deref().filter(|p| !p.trim().is_empty()) {
            let certs = Certificate::from_pem_bundle(pem.as_bytes())
                .map_err(|_| Error::Config("the CA certificate is not PEM"))?;
            if certs.is_empty() || certs.len() > 8 {
                return Err(Error::Config(
                    "the CA certificate: one to eight PEM certificates",
                ));
            }
            builder = builder.tls_certs_merge(certs);
        }
        Ok(Client {
            http: builder
                .build()
                .map_err(|_| Error::Config("the HTTP client could not be made"))?,
            base,
            user: config.user,
            token: config.token,
            limits: config.limits,
            used: AtomicUsize::new(0),
            cancel: None,
        })
    }

    /// A client that stops, with `Error::Cancelled`, as soon as `flag` is set.
    pub fn with_cancel(mut self, flag: std::sync::Arc<std::sync::atomic::AtomicBool>) -> Self {
        self.cancel = Some(flag);
        self
    }

    pub fn requests_used(&self) -> usize {
        self.used.load(Ordering::Relaxed)
    }

    /// `path` below the root, as segments that are already encoded.
    fn url(&self, segments: &str, query: &[(&str, &str)]) -> Url {
        let mut url = self.base.clone();
        let path = format!("{}{segments}", self.base.path());
        url.set_path(&path);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        url
    }

    fn job_segments(path: &str) -> Result<String, Error> {
        let mut out = String::new();
        for part in path.split('/') {
            if !segment_ok(part) {
                return Err(Error::Format("a job name is not usable"));
            }
            out.push_str("/job/");
            out.push_str(&encode(part));
        }
        Ok(out)
    }

    /// The only request there is: a GET, counted against the budget, size-capped.
    async fn get(&self, url: Url) -> Result<(Vec<u8>, Option<String>), Error> {
        if self
            .cancel
            .as_ref()
            .is_some_and(|c| c.load(Ordering::Relaxed))
        {
            return Err(Error::Cancelled);
        }
        if self.used.fetch_add(1, Ordering::Relaxed) >= self.limits.requests {
            return Err(Error::Budget);
        }
        tokio::time::sleep(self.limits.pause).await;
        let mut response = self
            .http
            .get(url)
            .basic_auth(&self.user, Some(self.token.expose()))
            .header("accept", "application/json, application/xml, text/xml")
            .send()
            .await
            .map_err(|e| map_error(&e))?;
        let status = response.status();
        if status.is_redirection() {
            return Err(Error::Redirected);
        }
        if !status.is_success() {
            return Err(Error::Status(status.as_u16()));
        }
        let version = response
            .headers()
            .get("x-jenkins")
            .and_then(|v| v.to_str().ok())
            .filter(|v| {
                v.len() <= 32
                    && v.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            })
            .map(str::to_owned);
        if response
            .content_length()
            .is_some_and(|n| n > self.limits.body as u64)
        {
            return Err(Error::TooLarge);
        }
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| map_error(&e))? {
            if data.len() + chunk.len() > self.limits.body {
                return Err(Error::TooLarge);
            }
            data.extend_from_slice(&chunk);
        }
        Ok((data, version))
    }

    async fn json(
        &self,
        segments: &str,
        query: &[(&str, &str)],
    ) -> Result<(Value, Option<String>), Error> {
        let (data, version) = self.get(self.url(segments, query)).await?;
        let value = serde_json::from_slice(&data).map_err(|_| Error::Format("not JSON"))?;
        Ok((value, version))
    }

    /// One job's `config.xml`.
    pub async fn config_xml(&self, path: &str) -> Result<Vec<u8>, Error> {
        let segments = format!("{}/config.xml", Self::job_segments(path)?);
        Ok(self.get(self.url(&segments, &[])).await?.0)
    }

    /// Who the token belongs to, and the Jenkins version.
    pub async fn identity(&self) -> Result<Identity, Error> {
        let (who, version) = self.json("/whoAmI/api/json", &[]).await?;
        let text = |key: &str| {
            who.get(key)
                .and_then(Value::as_str)
                .map(clean)
                .unwrap_or_default()
        };
        let anonymous = who
            .get("anonymous")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || !who
                .get("authenticated")
                .and_then(Value::as_bool)
                .unwrap_or(true);
        let version = match version {
            Some(v) => v,
            None => self
                .json("/api/json", &[("tree", "mode")])
                .await?
                .1
                .unwrap_or_default(),
        };
        let name = text("name");
        // A display name is a courtesy: where the user may not read it, it stays empty.
        let full_name = match self.json("/me/api/json", &[("tree", "fullName")]).await {
            Ok((me, _)) => me
                .get("fullName")
                .and_then(Value::as_str)
                .map(clean)
                .unwrap_or_default(),
            Err(_) => String::new(),
        };
        Ok(Identity {
            version,
            name,
            full_name,
            anonymous,
        })
    }

    /// Every job below the root, folders followed, in order of discovery.
    pub async fn discover(&self) -> Result<Discovered, Error> {
        let mut found = Discovered::default();
        let mut queue: VecDeque<(String, usize)> = VecDeque::from([(String::new(), 0)]);
        while let Some((folder, depth)) = queue.pop_front() {
            let segments = if folder.is_empty() {
                String::new()
            } else {
                Self::job_segments(&folder)?
            };
            let listing = self
                .json(
                    &format!("{segments}/api/json"),
                    &[("tree", "jobs[name,_class]")],
                )
                .await;
            let (value, _) = match listing {
                Ok(v) => v,
                // The root must list; a folder the user may not read is skipped, not fatal.
                Err(Error::Status(403 | 404)) if !folder.is_empty() => {
                    // Its jobs exist, but were not listed: they must not look deleted.
                    found.truncated =
                        Some("a folder could not be read, so its jobs were not listed");
                    continue;
                }
                Err(e) => return Err(e),
            };
            let entries = value
                .get("jobs")
                .and_then(Value::as_array)
                .ok_or(Error::Format("no job list"))?;
            for entry in entries {
                let Some(name) = entry
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|n| segment_ok(n))
                else {
                    continue;
                };
                let class: String = entry
                    .get("_class")
                    .and_then(Value::as_str)
                    .map(clean)
                    .unwrap_or_default();
                let path = if folder.is_empty() {
                    name.to_owned()
                } else {
                    format!("{folder}/{name}")
                };
                if class.ends_with(".Folder") || class.ends_with("OrganizationFolder") {
                    if found.folders.len() >= self.limits.folders {
                        found.truncated =
                            Some("more folders than the limit: the rest were not entered");
                        continue;
                    }
                    found.folders.push(path.clone());
                    if depth + 1 > self.limits.folder_depth {
                        found.truncated =
                            Some("folders nested deeper than the limit were not entered");
                    } else {
                        queue.push_back((path, depth + 1));
                    }
                } else if found.jobs.len() >= self.limits.jobs {
                    found.truncated = Some("more jobs than the limit: the rest were not listed");
                } else {
                    found.jobs.push(JobRef { path, class });
                }
            }
        }
        Ok(found)
    }

    /// Whether the user may list jobs at all.
    pub async fn jobs_visible(&self) -> Result<(), Error> {
        self.json("/api/json", &[("tree", "jobs[name]")])
            .await
            .map(|_| ())
    }

    pub async fn plugins(&self) -> Result<Vec<Plugin>, Error> {
        let (value, _) = self
            .json(
                "/pluginManager/api/json",
                &[
                    ("tree", "plugins[shortName,version,enabled]"),
                    ("depth", "1"),
                ],
            )
            .await?;
        let list = value
            .get("plugins")
            .and_then(Value::as_array)
            .ok_or(Error::Format("no plugin list"))?;
        Ok(list
            .iter()
            .take(2000)
            .filter_map(|p| {
                Some(Plugin {
                    name: clean(p.get("shortName")?.as_str()?),
                    version: p
                        .get("version")
                        .and_then(Value::as_str)
                        .map(clean)
                        .unwrap_or_default(),
                    enabled: p.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                })
            })
            .collect())
    }

    pub async fn nodes(&self) -> Result<Vec<Node>, Error> {
        let tree = "computer[displayName,offline,numExecutors,assignedLabels[name]]";
        let (value, _) = self.json("/computer/api/json", &[("tree", tree)]).await?;
        let list = value
            .get("computer")
            .and_then(Value::as_array)
            .ok_or(Error::Format("no node list"))?;
        Ok(list
            .iter()
            .take(1000)
            .filter_map(|c| {
                let name = clean(c.get("displayName")?.as_str()?);
                let labels = c
                    .get("assignedLabels")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|l| l.get("name").and_then(Value::as_str))
                            // A node's own name is a label too; it says nothing.
                            .filter(|l| *l != name)
                            .map(clean)
                            .take(64)
                            .collect()
                    })
                    .unwrap_or_default();
                Some(Node {
                    name,
                    labels,
                    executors: c
                        .get("numExecutors")
                        .and_then(Value::as_u64)
                        .map_or(0, |n| u32::try_from(n).unwrap_or(0)),
                    online: !c.get("offline").and_then(Value::as_bool).unwrap_or(false),
                })
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_rules() {
        assert!(check_url("https://ci.example.com", false).is_ok());
        assert!(check_url("https://ci.example.com:8443/jenkins/", false).is_ok());
        assert!(check_url("http://ci.example.com", true).is_ok());
        for (url, plain) in [
            ("http://ci.example.com", false),
            ("ftp://x", true),
            ("file:///etc", true),
            ("https://user:pw@ci.example.com", false),
            ("https://ci.example.com/?a=b", false),
            ("https://ci.example.com/#x", false),
            ("https://169.254.169.254/latest", false),
            ("http://0.0.0.0:8080", true),
            ("https://[fe80::1]/", false),
            ("https://[::ffff:169.254.169.254]/", false),
            ("https://[::ffff:a9fe:a9fe]/", false),
            ("not a url", false),
            ("", false),
        ] {
            assert!(check_url(url, plain).is_err(), "{url}");
        }
    }

    #[test]
    fn job_paths_become_safe_segments() {
        assert_eq!(Client::job_segments("a/b c").unwrap(), "/job/a/job/b%20c");
        assert_eq!(
            Client::job_segments("é?#%").unwrap(),
            "/job/%C3%A9%3F%23%25"
        );
        for bad in ["", "a//b", "../x", "a/..", "a/\n", "/a", "a/"] {
            assert!(Client::job_segments(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_token_does_not_print() {
        let token = Secret::new("sekrit-token-value");
        assert!(!format!("{token:?} {token}").contains("sekrit"));
        let error = Error::Status(401).to_string();
        assert!(!error.contains("token value"));
    }
}
