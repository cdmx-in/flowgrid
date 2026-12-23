//! What a host needs before it has MillGate: the runner packages, their checksums, and the
//! script that installs them. All of it is public and read-only, and holds no secret: the
//! registration token never reaches the server through these routes.
//!
//! The packages are files in one directory (`--package-dir`). The directory is listed, and the
//! listing kept for a few seconds. A file is served only if its name is in that listing, so a name
//! from outside is only ever compared with strings, never joined into a path. Of each format and
//! architecture exactly one version is offered, the newest, so that a host cannot be handed
//! an older one by accident.

use super::{App, Fail};
use aws_lc_rs::digest;
use axum::Extension;
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncReadExt;
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinHandle;

pub const DEFAULT_DIR: &str = "/usr/share/millgate/packages";

pub(super) const SCRIPT: &str = include_str!("install_runner.sh");
pub(super) const PLACEHOLDER: &str = "@MILLGATE_SERVER@";
/// Served instead of the installer while the server does not know its own address.
const NOT_CONFIGURED: &str = "#!/bin/sh\n\
    echo 'error: this MillGate server does not know its own address, so it cannot give out an install script.' >&2\n\
    echo 'An administrator must set MILLGATE_EXTERNAL_URL (or --external-url) to the https address that runners use, and restart the server.' >&2\n\
    exit 1\n";
/// Downloads at once, for everyone, and from one address. A runner host needs one file, once.
// ponytail: behind a proxy every client has the proxy's address and shares its two places.
// Count by `X-Forwarded-For` only if the server learns which proxies to trust.
const DOWNLOADS: usize = 8;
const PER_ADDRESS: u32 = 2;
/// A download that takes longer than this is cut off, and gives its place back.
const DEADLINE: Duration = Duration::from_secs(600);
/// How long a listing of the directory is trusted.
const LISTING_TTL: Duration = Duration::from_secs(3);
/// Directory entries looked at in one listing. A directory that someone filled with junk is not walked to its end.
const MAX_ENTRIES: usize = 512;
const MAX_NAME: usize = 128;
const CHUNK: usize = 64 * 1024;

#[derive(Clone, Copy, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Deb,
    Rpm,
    Tar,
}

#[derive(Clone, Serialize, Debug)]
struct File {
    kind: Kind,
    arch: &'static str,
    version: String,
    name: String,
    size: u64,
    sha256: String,
}

/// What was hashed, and for which size and time, so that a file is read once.
struct Seen {
    size: u64,
    modified: SystemTime,
    sha256: String,
}

/// A package found in the directory, before one version of each is chosen.
struct Candidate {
    kind: Kind,
    arch: &'static str,
    version: String,
    name: String,
    size: u64,
    modified: SystemTime,
}

pub struct Install {
    dir: PathBuf,
    ttl: Duration,
    deadline: Duration,
    downloads: Arc<Semaphore>,
    per_address: Arc<StdMutex<HashMap<IpAddr, u32>>>,
    /// The last listing and when it was made.
    listing: RwLock<Option<(Instant, Arc<Vec<File>>)>>,
    /// Held while the directory is read. What it holds is the hashes, by file name.
    seen: Mutex<HashMap<String, Seen>>,
}

/// A place among the few that downloads may take: the total, and one for the address.
struct Place {
    held: StdMutex<Option<Held>>,
}

struct Held {
    _total: OwnedSemaphorePermit,
    address: Option<IpAddr>,
    per_address: Arc<StdMutex<HashMap<IpAddr, u32>>>,
}

impl Drop for Held {
    fn drop(&mut self) {
        if let Some(address) = self.address
            && let Ok(mut counts) = self.per_address.lock()
        {
            let left = counts.get(&address).copied().unwrap_or(0).saturating_sub(1);
            if left == 0 {
                counts.remove(&address);
            } else {
                counts.insert(address, left);
            }
        }
    }
}

impl Place {
    fn release(&self) {
        if let Ok(mut held) = self.held.lock() {
            held.take();
        }
    }
}

/// Lives as long as the body of a download. When it ends, by finishing, by the client going away
/// or by the deadline, the place is given back.
struct Guard {
    place: Arc<Place>,
    watchdog: JoinHandle<()>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.place.release();
        self.watchdog.abort();
    }
}

enum Busy {
    Everyone,
    Address,
}

impl Install {
    pub fn new(dir: PathBuf) -> Self {
        Self::tuned(dir, LISTING_TTL, DEADLINE)
    }

    /// For tests, which need a listing that is never old and a deadline that comes soon.
    pub(super) fn tuned(dir: PathBuf, ttl: Duration, deadline: Duration) -> Self {
        Self {
            dir,
            ttl,
            deadline,
            downloads: Arc::new(Semaphore::new(DOWNLOADS)),
            per_address: Arc::default(),
            listing: RwLock::new(None),
            seen: Mutex::default(),
        }
    }

    fn take_place(&self, address: Option<IpAddr>) -> Result<Place, Busy> {
        let total = self
            .downloads
            .clone()
            .try_acquire_owned()
            .map_err(|_| Busy::Everyone)?;
        if let Some(address) = address
            && let Ok(mut counts) = self.per_address.lock()
        {
            let count = counts.entry(address).or_insert(0);
            if *count >= PER_ADDRESS {
                return Err(Busy::Address);
            }
            *count += 1;
        }
        Ok(Place {
            held: StdMutex::new(Some(Held {
                _total: total,
                address,
                per_address: self.per_address.clone(),
            })),
        })
    }

    fn fresh(&self) -> Option<Arc<Vec<File>>> {
        let cached = self.listing.read().ok()?;
        let (at, files) = cached.as_ref()?;
        (at.elapsed() < self.ttl).then(|| files.clone())
    }

    /// The packages on offer. A listing is reused for a few seconds, and only one request makes a
    /// new one: the others wait for it, or use the one it made.
    async fn files(&self) -> Arc<Vec<File>> {
        if let Some(files) = self.fresh() {
            return files;
        }
        let mut seen = self.seen.lock().await;
        if let Some(files) = self.fresh() {
            return files;
        }
        let files = Arc::new(self.list(&mut seen).await);
        if let Ok(mut cached) = self.listing.write() {
            *cached = Some((Instant::now(), files.clone()));
        }
        files
    }

    /// Reads the directory. A missing or empty one is no packages.
    async fn list(&self, seen: &mut HashMap<String, Seen>) -> Vec<File> {
        let mut candidates: Vec<Candidate> = Vec::new();
        if let Ok(mut entries) = tokio::fs::read_dir(&self.dir).await {
            let mut looked_at = 0;
            while looked_at < MAX_ENTRIES
                && let Ok(Some(entry)) = entries.next_entry().await
            {
                looked_at += 1;
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                let Some((kind, arch, version)) = classify(&name) else {
                    continue;
                };
                // A link could lead anywhere. Only a plain file that lies here is offered.
                let Ok(meta) = tokio::fs::symlink_metadata(entry.path()).await else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                candidates.push(Candidate {
                    kind,
                    arch,
                    version: version.map_or_else(|| env!("CARGO_PKG_VERSION").into(), String::from),
                    name,
                    size: meta.len(),
                    modified: meta.modified().unwrap_or(UNIX_EPOCH),
                });
            }
        }
        // One version of each format and architecture: the newest. Versions are compared as
        // dpkg does, so that 0.9.0 comes before 0.10.0. Of two that are equal, the later name.
        candidates.sort_by(|a, b| {
            (a.kind as u8, a.arch)
                .cmp(&(b.kind as u8, b.arch))
                .then_with(|| version_cmp(&a.version, &b.version))
                .then_with(|| a.name.cmp(&b.name))
        });
        let mut chosen: Vec<Candidate> = Vec::new();
        for candidate in candidates {
            if chosen
                .last()
                .is_some_and(|last| (last.kind, last.arch) == (candidate.kind, candidate.arch))
            {
                chosen.pop();
            }
            chosen.push(candidate);
        }
        let mut now_seen = HashMap::new();
        let mut found = Vec::new();
        for c in chosen {
            let sha256 = match seen.get(&c.name) {
                Some(s) if s.size == c.size && s.modified == c.modified => s.sha256.clone(),
                _ => {
                    let path = self.dir.join(&c.name);
                    match tokio::task::spawn_blocking(move || sha256_file(&path)).await {
                        Ok(Ok(sha256)) => sha256,
                        _ => {
                            tracing::warn!(file = c.name, "cannot read a package file");
                            continue;
                        }
                    }
                }
            };
            now_seen.insert(
                c.name.clone(),
                Seen {
                    size: c.size,
                    modified: c.modified,
                    sha256: sha256.clone(),
                },
            );
            found.push(File {
                kind: c.kind,
                arch: c.arch,
                version: c.version,
                name: c.name,
                size: c.size,
                sha256,
            });
        }
        *seen = now_seen;
        found.sort_by(|a, b| a.name.cmp(&b.name));
        found
    }
}

/// dpkg's order for versions: runs of letters and signs by character, with `~` before anything,
/// even the end, and runs of digits as numbers. So 0.9.0 < 0.10.0 < 0.10.1 and 1.0~rc1 < 1.0.
pub(super) fn version_cmp(a: &str, b: &str) -> Ordering {
    /// The digits that start at `from`, without leading zeros, and where they end.
    fn digits(s: &[u8], from: usize) -> (&[u8], usize) {
        let end = s[from..]
            .iter()
            .position(|c| !c.is_ascii_digit())
            .map_or(s.len(), |n| from + n);
        let run = &s[from..end];
        let first = run.iter().position(|&c| c != b'0').unwrap_or(run.len());
        (&run[first..], end)
    }
    fn order(c: Option<u8>) -> i32 {
        match c {
            None => 0,
            Some(c) if c.is_ascii_digit() => 0,
            Some(b'~') => -1,
            Some(c) if c.is_ascii_alphabetic() => i32::from(c),
            Some(c) => i32::from(c) + 256,
        }
    }
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        // The characters that are not digits.
        while (i < a.len() && !a[i].is_ascii_digit()) || (j < b.len() && !b[j].is_ascii_digit()) {
            let (x, y) = (order(a.get(i).copied()), order(b.get(j).copied()));
            if x != y {
                return x.cmp(&y);
            }
            i += 1;
            j += 1;
        }
        // The digits, as numbers of any length.
        let (x, next_i) = digits(a, i.min(a.len()));
        let (y, next_j) = digits(b, j.min(b.len()));
        let by_size = x.len().cmp(&y.len()).then_with(|| x.cmp(y));
        if by_size != Ordering::Equal {
            return by_size;
        }
        (i, j) = (next_i, next_j);
    }
    Ordering::Equal
}

fn sha256_file(path: &std::path::Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut context = digest::Context::new(&digest::SHA256);
    let mut buffer = vec![0u8; CHUNK];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            return Ok(crate::hash::hex(context.finish().as_ref()));
        }
        context.update(&buffer[..n]);
    }
}

/// A version starts with a digit, so that `latest` and `x` are not versions.
fn version(v: &str) -> Option<&str> {
    v.starts_with(|c: char| c.is_ascii_digit()).then_some(v)
}

/// The only names that are packages, and what each is. The version is `None` for the archive,
/// whose name has none: it is the server's own.
fn classify(name: &str) -> Option<(Kind, &'static str, Option<&str>)> {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"._+~-".contains(&b);
    if name.len() > MAX_NAME || !name.bytes().all(plain) {
        return None;
    }
    // Debian and the archive say amd64 and arm64, RPM says x86_64 and aarch64.
    let go = |a| match a {
        "amd64" => Some("amd64"),
        "arm64" => Some("arm64"),
        _ => None,
    };
    let rpm = |a| match a {
        "x86_64" => Some("amd64"),
        "aarch64" => Some("arm64"),
        _ => None,
    };
    if let Some(rest) = name.strip_prefix("millgate-runner_") {
        let (v, a) = rest.strip_suffix(".deb")?.split_once('_')?;
        return Some((Kind::Deb, go(a)?, Some(version(v)?)));
    }
    if let Some(rest) = name.strip_prefix("millgate-runner-") {
        let (version_release, a) = rest.strip_suffix(".rpm")?.rsplit_once('.')?;
        let (v, release) = version_release.rsplit_once('-')?;
        return (!release.is_empty()).then_some((Kind::Rpm, rpm(a)?, Some(version(v)?)));
    }
    let a = name
        .strip_prefix("millgate-linux-")?
        .strip_suffix(".tar.gz")?;
    Some((Kind::Tar, go(a)?, None))
}

#[derive(Serialize)]
struct Manifest<'a> {
    version: &'static str,
    protocol: u32,
    /// `null` while the server has not been told its address: the script then refuses.
    external_url: Option<&'a str>,
    files: &'a [File],
}

fn none() -> Fail {
    Fail::Status(StatusCode::NOT_FOUND, "no packages available")
}

fn etag(body: &[u8]) -> String {
    format!("\"{}\"", crate::hash::sha256_hex(body))
}

/// `If-None-Match` names this version already.
fn unchanged(request: &HeaderMap, etag: &str) -> bool {
    request
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',')
                .map(str::trim)
                .any(|t| t == "*" || t.strip_prefix("W/").unwrap_or(t) == etag)
        })
}

/// A small answer with a validator, so that it is fetched again only when it changed.
fn answer(request: &HeaderMap, kind: &'static str, body: String) -> Response {
    let etag = etag(body.as_bytes());
    let mut response = if unchanged(request, &etag) {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        ([(header::CONTENT_TYPE, kind)], body).into_response()
    };
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&etag) {
        headers.insert(header::ETAG, value);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response
}

pub async fn manifest(State(app): State<App>, headers: HeaderMap) -> Result<Response, Fail> {
    let files = app.install.files().await;
    if files.is_empty() {
        return Err(none());
    }
    let body = serde_json::to_string(&Manifest {
        version: env!("CARGO_PKG_VERSION"),
        protocol: crate::protocol::VERSION,
        external_url: app.external_url.as_deref(),
        files: &files,
    })?;
    Ok(answer(&headers, "application/json", body))
}

/// `sha256sum -c` takes this file as it is.
pub async fn sums(State(app): State<App>, headers: HeaderMap) -> Result<Response, Fail> {
    let files = app.install.files().await;
    if files.is_empty() {
        return Err(none());
    }
    let body = files
        .iter()
        .map(|f| format!("{}  {}\n", f.sha256, f.name))
        .collect();
    Ok(answer(&headers, "text/plain; charset=utf-8", body))
}

pub async fn package(
    State(app): State<App>,
    Path(name): Path<String>,
    headers: HeaderMap,
    from: Option<Extension<ConnectInfo<SocketAddr>>>,
) -> Result<Response, Fail> {
    let missing = || Fail::Status(StatusCode::NOT_FOUND, "not found");
    // A name that cannot be a package is answered at once, before the directory or any lock.
    if classify(&name).is_none() {
        return Err(missing());
    }
    let files = app.install.files().await;
    // The file's name comes from the directory listing, not from the request.
    let file = files.iter().find(|f| f.name == name).ok_or_else(missing)?;
    let etag = format!("\"{}\"", file.sha256);
    let mut response = if unchanged(&headers, &etag) {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        let place = match app
            .install
            .take_place(from.map(|Extension(ConnectInfo(a))| a.ip()))
        {
            Ok(place) => Arc::new(place),
            Err(busy) => {
                let why = match busy {
                    Busy::Everyone => "too many downloads, try again shortly",
                    Busy::Address => {
                        "this address has downloads running already, try again shortly"
                    }
                };
                return Ok((
                    StatusCode::SERVICE_UNAVAILABLE,
                    [(header::RETRY_AFTER, "5")],
                    axum::Json(serde_json::json!({ "error": why })),
                )
                    .into_response());
            }
        };
        let deadline = Instant::now() + app.install.deadline;
        // A client that neither reads nor leaves would keep its place for ever. The body ends
        // at the deadline when it is next asked for a piece, and this gives the place back.
        let watchdog = tokio::spawn({
            let place = place.clone();
            async move {
                tokio::time::sleep_until(deadline.into()).await;
                place.release();
            }
        });
        let guard = Guard { place, watchdog };
        let opened = tokio::fs::File::open(app.install.dir.join(&file.name)).await?;
        // Replaced since the listing: the length and the checksum would disagree.
        if opened.metadata().await?.len() != file.size {
            return Err(Fail::Status(
                StatusCode::CONFLICT,
                "the package changed, try again",
            ));
        }
        let kind = match file.kind {
            Kind::Deb => "application/vnd.debian.binary-package",
            Kind::Rpm => "application/x-rpm",
            Kind::Tar => "application/gzip",
        };
        let mut response = Response::new(stream(opened, file.size, guard, deadline));
        let headers = response.headers_mut();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(file.size));
        // The name has only letters, digits and . _ + ~ -, so it needs no quoting.
        if let Ok(value) = HeaderValue::from_str(&format!("attachment; filename=\"{}\"", file.name))
        {
            headers.insert(header::CONTENT_DISPOSITION, value);
        }
        response
    };
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&etag) {
        headers.insert(header::ETAG, value);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Ok(response)
}

/// The file in pieces. The guard lives as long as the body, so a client that goes away frees
/// its place.
fn stream(file: tokio::fs::File, size: u64, guard: Guard, deadline: Instant) -> Body {
    let state = (file, size, guard);
    Body::from_stream(futures_util::stream::unfold(
        state,
        move |(mut file, left, guard)| async move {
            if left == 0 {
                return None;
            }
            if Instant::now() >= deadline {
                let late = std::io::Error::new(std::io::ErrorKind::TimedOut, "took too long");
                return Some((Err(late), (file, 0, guard)));
            }
            let mut buffer = vec![0u8; usize::try_from(left).map_or(CHUNK, |l| l.min(CHUNK))];
            match file.read(&mut buffer).await {
                // Shorter than announced: end with an error, so that no one takes it for whole.
                Ok(0) => Some((
                    Err(std::io::ErrorKind::UnexpectedEof.into()),
                    (file, 0, guard),
                )),
                Ok(n) => {
                    buffer.truncate(n);
                    let left = left.saturating_sub(n as u64);
                    Some((Ok(Bytes::from(buffer)), (file, left, guard)))
                }
                Err(error) => Some((Err(error), (file, 0, guard))),
            }
        },
    ))
}

pub async fn script(State(app): State<App>, headers: HeaderMap) -> Response {
    answer(
        &headers,
        // Plain text, so that a browser shows it instead of saving it: it is meant to be read.
        "text/plain; charset=utf-8",
        render(app.external_url.as_deref()),
    )
}

/// The installer with the server's address in it. The address was checked at startup and is
/// checked again here: it is the one value that ends up inside a shell script.
pub(super) fn render(external_url: Option<&str>) -> String {
    match external_url.filter(|u| validate_external_url(u).is_ok_and(|v| v == *u)) {
        Some(url) => SCRIPT.replace(PLACEHOLDER, url),
        None => NOT_CONFIGURED.to_owned(),
    }
}

/// `http(s)://host[:port]`, nothing else. Returns it as a browser writes it in the `Origin` header,
/// which is what the origin check compares it with: no trailing slash, the host in lower case, no
/// port that is the scheme's own. Letters, digits, dots, hyphens and the colons of an IPv6
/// address: no quote, space, `$`, backslash, backtick, semicolon, newline, path, query or user
/// name can pass, so the address is safe inside a script and inside a URL.
pub fn validate_external_url(url: &str) -> anyhow::Result<String> {
    let url = url.trim_end_matches('/');
    let bad = |why: &str| {
        anyhow::anyhow!(
            "external URL {url:?}: {why}. It must look like https://millgate.example.internal or \
             https://192.0.2.7:8443: a scheme, a host name or address, and optionally a port"
        )
    };
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| bad("it does not start with http:// or https://"))?;
    if !matches!(scheme, "http" | "https") {
        return Err(bad("the scheme is not http or https"));
    }
    if rest.is_empty() || url.len() > 300 {
        return Err(bad("it is empty or too long"));
    }
    let (host, port) = if let Some(inner) = rest.strip_prefix('[') {
        let (address, after) = inner
            .split_once(']')
            .ok_or_else(|| bad("a bracketed address is not closed"))?;
        address
            .parse::<std::net::Ipv6Addr>()
            .map_err(|_| bad("the bracketed address is not IPv6"))?;
        let port = match after {
            "" => None,
            _ => Some(
                after
                    .strip_prefix(':')
                    .ok_or_else(|| bad("only a :port may follow the address"))?,
            ),
        };
        (format!("[{address}]"), port)
    } else {
        let (host, port) = match rest.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (rest, None),
        };
        let label = |l: &str| {
            (1..=63).contains(&l.len())
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !l.starts_with('-')
                && !l.ends_with('-')
        };
        if host.len() > 253 || !host.split('.').all(label) {
            return Err(bad(
                "the host name has characters that a host name cannot have",
            ));
        }
        (host.to_owned(), port)
    };
    let port = match port {
        None => None,
        Some(port) => {
            let number = match port.parse::<u16>() {
                Ok(n @ 1..) if port.len() <= 5 && port.bytes().all(|b| b.is_ascii_digit()) => n,
                _ => return Err(bad("the port is not a number from 1 to 65535")),
            };
            // The scheme's own port is not written by a browser, so it is not written here.
            let own = if scheme == "https" { 443 } else { 80 };
            (number != own).then_some(number)
        }
    };
    let port = port.map(|n| format!(":{n}")).unwrap_or_default();
    Ok(format!("{scheme}://{}{port}", host.to_ascii_lowercase()))
}
