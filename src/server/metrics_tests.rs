//! The metrics page: who may read it, what it says, and what it costs.

use super::access_tests::{member, user};
use super::metrics::{self, Metrics, Page};
use super::tests::{form, log_in, page, test_app};
use super::*;
use anyhow::{Context, bail, ensure};
use axum::body::Body;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Instant;
use tower::ServiceExt;

const TOKEN: &str = "m3trics-t0ken-of-at-least-32-characters";

/// An app with `/metrics` on, and a page made afresh for every scrape.
async fn app_with(token: Option<&str>) -> anyhow::Result<(App, PathBuf)> {
    let (mut app, dir) = test_app().await?;
    let inner = Arc::get_mut(&mut app).context("shared")?;
    inner.metrics = Metrics::new(token)?;
    inner.metrics.ttl = Duration::ZERO;
    Ok((app, dir))
}

async fn send(app: &App, request: Request) -> anyhow::Result<(StatusCode, String, String)> {
    let response = router(app.clone()).oneshot(request).await?;
    let code = response.status();
    let kind = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let body = axum::body::to_bytes(response.into_body(), 1 << 22).await?;
    Ok((code, kind, String::from_utf8(body.to_vec())?))
}

fn scrape_request(cookie: &str, bearer: &str) -> Result<Request, axum::http::Error> {
    let mut request = Request::builder().uri("/metrics").header("cookie", cookie);
    if !bearer.is_empty() {
        request = request.header("authorization", bearer);
    }
    request.body(Body::empty())
}

async fn scrape(app: &App) -> anyhow::Result<String> {
    let (code, kind, body) = send(app, scrape_request("", &format!("Bearer {TOKEN}"))?).await?;
    ensure!(code == StatusCode::OK, "{code}: {body}");
    ensure!(kind == metrics::CONTENT_TYPE, "{kind}");
    Ok(body)
}

// --- a strict reader of the text format 0.0.4 ---

#[derive(Debug)]
struct Sample {
    name: String,
    labels: BTreeMap<String, String>,
    value: f64,
}

fn valid_name(name: &str, colons: bool) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || (colons && c == ':'))
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || (colons && c == ':'))
}

/// `{a="1",b="2"}` with the escapes `\\`, `\"` and `\n` only.
fn labels_of(text: &str) -> anyhow::Result<BTreeMap<String, String>> {
    let mut labels = BTreeMap::new();
    let mut rest = text;
    while !rest.is_empty() {
        let (key, after) = rest.split_once("=\"").context("label without a value")?;
        ensure!(
            valid_name(key, false) && !key.starts_with("__"),
            "label name {key:?}"
        );
        let mut value = String::new();
        let mut chars = after.char_indices();
        let end = loop {
            match chars.next().context("unterminated label value")? {
                (i, '"') => break i,
                (_, '\\') => match chars.next().map(|c| c.1) {
                    Some('\\') => value.push('\\'),
                    Some('"') => value.push('"'),
                    Some('n') => value.push('\n'),
                    other => bail!("bad escape {other:?}"),
                },
                (_, '\n') => bail!("raw newline in a label value"),
                (_, c) => value.push(c),
            }
        };
        ensure!(
            labels.insert(key.to_owned(), value).is_none(),
            "label {key} twice"
        );
        rest = &after[end + 1..];
        rest = rest.strip_prefix(',').unwrap_or(rest);
    }
    Ok(labels)
}

/// Every rule of the format that a scraper would hold against us, and the conventions on top:
/// HELP then TYPE then samples, one family at a time, no series twice, `_total` on counters
/// and on nothing else, histograms cumulative and complete, a `flowgrid_` prefix.
fn parse(text: &str) -> anyhow::Result<Vec<Sample>> {
    ensure!(
        text.ends_with('\n') && !text.contains("\n\n"),
        "line endings"
    );
    let mut samples: Vec<Sample> = Vec::new();
    let mut kinds: HashMap<String, String> = HashMap::new();
    let mut family: Option<(String, String)> = None;
    let mut helped: Option<String> = None;
    let mut seen = BTreeSet::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("# HELP ") {
            let (name, help) = rest.split_once(' ').context("HELP without text")?;
            ensure!(
                valid_name(name, true) && name.starts_with("flowgrid_"),
                "name {name}"
            );
            ensure!(!help.is_empty() && !help.contains('\n'), "HELP of {name}");
            ensure!(
                helped.is_none(),
                "HELP of {name} follows a HELP with no TYPE"
            );
            ensure!(!kinds.contains_key(name), "family {name} twice");
            helped = Some(name.to_owned());
        } else if let Some(rest) = line.strip_prefix("# TYPE ") {
            let (name, kind) = rest.split_once(' ').context("TYPE without a kind")?;
            ensure!(
                helped.as_deref() == Some(name),
                "TYPE of {name} without its HELP before"
            );
            ensure!(
                ["counter", "gauge", "histogram"].contains(&kind),
                "kind {kind}"
            );
            // A counter is named `_total`, and nothing else is.
            ensure!(
                name.ends_with("_total") == (kind == "counter"),
                "{name} is a {kind}"
            );
            for unit in [
                "_milliseconds",
                "_millis",
                "_minutes",
                "_hours",
                "_kilobytes",
                "_megabytes",
            ] {
                ensure!(
                    !name.contains(unit),
                    "{name}: base units are seconds and bytes"
                );
            }
            kinds.insert(name.to_owned(), kind.to_owned());
            family = Some((name.to_owned(), kind.to_owned()));
            helped = None;
        } else if line.starts_with('#') {
            bail!("a comment: {line}");
        } else {
            ensure!(helped.is_none(), "a sample between HELP and TYPE");
            let (series, value) = line.rsplit_once(' ').context("sample without a value")?;
            let (name, labels) = match series.split_once('{') {
                Some((name, rest)) => (name, labels_of(rest.strip_suffix('}').context("no }")?)?),
                None => (series, BTreeMap::new()),
            };
            let (head, kind) = family.clone().context("a sample before any family")?;
            let belongs = match kind.as_str() {
                "histogram" => ["_bucket", "_sum", "_count"]
                    .iter()
                    .any(|s| name == format!("{head}{s}")),
                _ => name == head,
            };
            ensure!(belongs, "{name} is not in the family {head}");
            ensure!(
                seen.insert(format!("{name}{labels:?}")),
                "series twice: {line}"
            );
            let value: f64 = match value {
                "+Inf" => f64::INFINITY,
                "NaN" => bail!("NaN in {line}"),
                v => v.parse().with_context(|| format!("value of {line}"))?,
            };
            samples.push(Sample {
                name: name.to_owned(),
                labels,
                value,
            });
        }
    }
    ensure!(helped.is_none(), "a HELP at the end");
    // Histograms: buckets in order, cumulative, ending in +Inf, which is also the count.
    for (head, kind) in &kinds {
        if kind != "histogram" {
            continue;
        }
        let buckets: Vec<_> = samples
            .iter()
            .filter(|s| s.name == format!("{head}_bucket"))
            .collect();
        let les: Vec<f64> = buckets
            .iter()
            .map(|s| match s.labels.get("le").map(String::as_str) {
                Some("+Inf") => Ok(f64::INFINITY),
                Some(le) => le.parse::<f64>().context("le"),
                None => bail!("a bucket without le"),
            })
            .collect::<anyhow::Result<_>>()?;
        ensure!(
            les.windows(2).all(|w| w[0] < w[1]),
            "{head}: bounds not increasing"
        );
        ensure!(les.last() == Some(&f64::INFINITY), "{head}: no +Inf bucket");
        ensure!(
            buckets.windows(2).all(|w| w[0].value <= w[1].value),
            "{head}: not cumulative"
        );
        let one = |suffix: &str| {
            let found: Vec<_> = samples
                .iter()
                .filter(|s| s.name == format!("{head}{suffix}"))
                .collect();
            ensure!(found.len() == 1, "{head}{suffix}: {} samples", found.len());
            anyhow::Ok(found[0].value)
        };
        ensure!(
            one("_count")? == buckets.last().map_or(-1.0, |b| b.value),
            "{head}: count is not +Inf"
        );
        ensure!(one("_sum")? >= 0.0, "{head}: negative sum");
    }
    ensure!(!samples.is_empty());
    Ok(samples)
}

fn value(samples: &[Sample], name: &str, labels: &[(&str, &str)]) -> f64 {
    let found: Vec<_> = samples
        .iter()
        .filter(|s| {
            s.name == name
                && labels
                    .iter()
                    .all(|(k, v)| s.labels.get(*k).is_some_and(|x| x == v))
                && s.labels.len() == labels.len()
        })
        .collect();
    assert_eq!(found.len(), 1, "{name}{labels:?}");
    found[0].value
}

/// What identifies the series, without what they say.
fn shape(samples: &[Sample]) -> BTreeSet<String> {
    samples
        .iter()
        .map(|s| format!("{}{:?}", s.name, s.labels))
        .collect()
}

#[test]
fn the_strict_reader_rejects_what_a_scraper_would() {
    let good =
        "# HELP flowgrid_a_total x\n# TYPE flowgrid_a_total counter\nflowgrid_a_total{k=\"v\"} 1\n";
    assert!(parse(good).is_ok());
    for bad in [
        "flowgrid_a 1\n",                                               // no family
        "# TYPE flowgrid_a gauge\n# HELP flowgrid_a x\nflowgrid_a 1\n", // order
        "# HELP flowgrid_a x\n# TYPE flowgrid_a gauge\nflowgrid_a 1\nflowgrid_a 2\n", // twice
        "# HELP flowgrid_a_total x\n# TYPE flowgrid_a_total gauge\nflowgrid_a_total 1\n", // name
        "# HELP flowgrid_a x\n# TYPE flowgrid_a counter\nflowgrid_a 1\n", // no _total
        "# HELP flowgrid_a x\n# TYPE flowgrid_a gauge\nflowgrid_a{k=\"a\\x\"} 1\n", // escape
        "# HELP flowgrid_a x\n# TYPE flowgrid_a gauge\nflowgrid_a{k=\"a\"} 1", // no newline
        "# HELP a x\n# TYPE a gauge\na 1\n",                            // prefix
        "# HELP flowgrid_h x\n# TYPE flowgrid_h histogram\nflowgrid_h_bucket{le=\"1\"} 2\nflowgrid_h_bucket{le=\"+Inf\"} 1\nflowgrid_h_sum 1\nflowgrid_h_count 1\n", // not cumulative
        "# HELP flowgrid_h x\n# TYPE flowgrid_h histogram\nflowgrid_h_bucket{le=\"1\"} 1\nflowgrid_h_sum 1\nflowgrid_h_count 1\n", // no +Inf
        "# HELP flowgrid_h x\n# TYPE flowgrid_h histogram\nflowgrid_h_bucket{le=\"1\"} 1\nflowgrid_h_bucket{le=\"+Inf\"} 2\nflowgrid_h_sum 1\nflowgrid_h_count 1\n", // count
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn label_values_are_escaped() -> anyhow::Result<()> {
    let mut p = Page(String::new());
    p.family("flowgrid_x", "gauge", "Help with a \\ and a\nnewline.");
    p.sample("flowgrid_x", &[("k", "a\"b\\c\nd")], 1);
    let samples = parse(&p.0)?;
    assert_eq!(samples[0].labels["k"], "a\"b\\c\nd");
    assert!(p.0.contains(r#"k="a\"b\\c\nd""#));
    assert_eq!(p.0.lines().count(), 3, "the newlines were escaped");
    Ok(())
}

// --- who may read it ---

#[tokio::test]
async fn without_a_token_metrics_do_not_exist() -> anyhow::Result<()> {
    let (app, dir) = app_with(None).await?;
    let (_, admin) = user(&app, "admin", true).await?;
    for (cookie, bearer) in [("", ""), ("", "Bearer anything"), (admin.as_str(), "")] {
        let (code, _, body) = send(&app, scrape_request(cookie, bearer)?).await?;
        assert_eq!(code, StatusCode::NOT_FOUND);
        assert!(!body.contains("flowgrid_"));
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn the_token_or_an_admin_opens_it_and_nobody_else() -> anyhow::Result<()> {
    let (app, dir) = app_with(Some(TOKEN)).await?;
    fixtures::project_with_id(&app.db, 1, "p", "https://h/r", "", "").await?;
    let (_, admin) = user(&app, "admin", true).await?;
    let (viewer, viewer_cookie) = user(&app, "viewer", false).await?;
    member(&app, viewer, 1, "viewer").await?;
    let (off, off_cookie) = user(&app, "off", true).await?;
    sqlx::query("UPDATE users SET disabled = 1 WHERE id = ?")
        .bind(off)
        .execute(&app.db)
        .await?;
    let right = format!("Bearer {TOKEN}");
    let basic = format!("Basic {TOKEN}");
    let cases: [(&str, &str, &str, StatusCode); 12] = [
        ("no credential", "", "", StatusCode::UNAUTHORIZED),
        (
            "a wrong token",
            "",
            "Bearer m3trics-t0ken-of-at-least-32-characterz",
            StatusCode::UNAUTHORIZED,
        ),
        (
            "a short prefix",
            "",
            "Bearer m3trics",
            StatusCode::UNAUTHORIZED,
        ),
        ("an empty token", "", "Bearer ", StatusCode::UNAUTHORIZED),
        ("another scheme", "", &basic, StatusCode::UNAUTHORIZED),
        (
            "a runner credential",
            "",
            "Bearer fgr_test",
            StatusCode::UNAUTHORIZED,
        ),
        (
            "a disabled admin",
            &off_cookie,
            "",
            StatusCode::UNAUTHORIZED,
        ),
        ("a viewer", &viewer_cookie, "", StatusCode::FORBIDDEN),
        (
            "a wrong token beside an admin's session",
            &admin,
            "Bearer wrong",
            StatusCode::UNAUTHORIZED,
        ),
        ("the token", "", &right, StatusCode::OK),
        ("an admin", &admin, "", StatusCode::OK),
        (
            "the token and a viewer's session",
            &viewer_cookie,
            &right,
            StatusCode::OK,
        ),
    ];
    for (who, cookie, bearer, expected) in cases {
        let (code, _, body) = send(&app, scrape_request(cookie, bearer)?).await?;
        assert_eq!(code, expected, "{who}");
        if expected != StatusCode::OK {
            assert!(!body.contains("flowgrid_"), "{who}: {body}");
        }
        assert!(!body.contains(TOKEN));
    }
    // It is a read: a POST has no route.
    let post = Request::builder()
        .method("POST")
        .uri("/metrics")
        .header("origin", "https://ci.example")
        .header("authorization", &right)
        .body(Body::empty())?;
    assert_eq!(send(&app, post).await?.0, StatusCode::METHOD_NOT_ALLOWED);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn a_short_or_odd_token_is_refused_without_being_quoted() {
    for bad in [
        "",
        "short",
        &"a".repeat(31),
        &format!("{} {}", "a".repeat(20), "b".repeat(20)),
        &"é".repeat(40),
        &"a".repeat(513),
    ] {
        let error = Metrics::new(Some(bad))
            .err()
            .map(|e| format!("{e:#}"))
            .unwrap_or_default();
        assert!(!error.is_empty(), "{bad:?} was accepted");
        assert!(
            bad.is_empty() || !error.contains(bad),
            "the error quotes the token: {error}"
        );
    }
    assert!(Metrics::new(Some(&"a".repeat(32))).is_ok());
    assert!(Metrics::new(None).is_ok());
    // Both given is a mistake, and so is a missing file.
    assert!(metrics::load_token(Some("x".into()), Some(std::path::Path::new("/nope"))).is_err());
    let error = metrics::load_token(None, Some(std::path::Path::new("/no/such/file"))).err();
    assert!(error.is_some_and(|e| !format!("{e:#}").contains("/no/such")));
}

#[test]
fn a_token_file_is_read_with_care() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/test-data")
        .join(format!("mg-token-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let write = |name: &str, bytes: &[u8], mode: u32| {
        let file = dir.join(name);
        // A file left read-only by the last round cannot be written again by anyone but root.
        let _ = std::fs::remove_file(&file);
        std::fs::write(&file, bytes).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
        file
    };
    // The newline an editor adds is dropped, and who may read the file is reported.
    let line = format!("{TOKEN}\n");
    for (mode, open) in [
        (0o600, false),
        (0o400, false),
        (0o640, true),
        (0o604, true),
        (0o644, true),
        (0o660, true),
    ] {
        let file = write("token", line.as_bytes(), mode);
        let (token, loose) = metrics::read_token_file(&file).unwrap();
        assert_eq!((token.as_str(), loose), (TOKEN, open), "mode {mode:o}");
    }
    assert_eq!(
        metrics::load_token(None, Some(&write("t2", line.as_bytes(), 0o600)))
            .unwrap()
            .as_deref(),
        Some(TOKEN)
    );
    // At most a kilobyte is read, and more is refused without quoting any of it.
    let long = write("long", &[b'a'; 5000], 0o600);
    let error = format!("{:#}", metrics::read_token_file(&long).unwrap_err());
    assert!(
        error.contains("longer than 1024 bytes") && !error.contains("aaaa"),
        "{error}"
    );
    let edge = write("edge", &[b'a'; 1024], 0o600);
    assert_eq!(metrics::read_token_file(&edge).unwrap().0.len(), 1024);
    let over = write("over", &[b'a'; 1025], 0o600);
    assert!(metrics::read_token_file(&over).is_err());
    // Not text.
    assert!(metrics::read_token_file(&write("bin", &[0xff, 0xfe, 0xfd], 0o600)).is_err());
    // A directory is not a token either.
    assert!(metrics::read_token_file(&dir).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn only_final_answers_are_counted() -> anyhow::Result<()> {
    let (app, dir) = app_with(Some(TOKEN)).await?;
    for code in [100, 101, 199, 600, 999] {
        app.metrics.answered("/", StatusCode::from_u16(code)?);
    }
    for code in [200, 204, 299, 301, 404, 500, 599] {
        app.metrics.answered("/", StatusCode::from_u16(code)?);
    }
    let m = parse(&scrape(&app).await?)?;
    let ui = |class| {
        value(
            &m,
            "flowgrid_http_requests_total",
            &[("group", "ui"), ("class", class)],
        )
    };
    assert_eq!(
        [ui("2xx"), ui("3xx"), ui("4xx"), ui("5xx")],
        [3.0, 1.0, 1.0, 2.0]
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// --- what it says ---

/// A run that is refused for want of a repository address ends at once: it keeps no step that
/// would wait for ever under a finished run, and it is counted as the failure it is.
#[tokio::test]
async fn a_run_refused_for_no_address_has_no_steps_and_is_counted() -> anyhow::Result<()> {
    let (app, dir) = app_with(Some(TOKEN)).await?;
    let steps = "steps: [{name: a, image: alpine, run: a}, {name: b, image: alpine, run: b}]";
    fixtures::project_with_id(&app.db, 1, "no-address", "", "", steps).await?;
    fixtures::project_with_id(&app.db, 2, "fine", "https://h/r", "", steps).await?;
    let (refused, _) = queue::create(&app, 1).await?.context("no run")?;
    let (queued, _) = queue::create(&app, 2).await?.context("no run")?;
    let state: String = sqlx::query_scalar("SELECT state FROM runs WHERE id = ?")
        .bind(refused)
        .fetch_one(&app.db)
        .await?;
    assert_eq!(state, "failure");
    let steps_of = |run: i64| {
        let db = app.db.clone();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM steps WHERE run_id = ?")
                .bind(run)
                .fetch_one(&db)
                .await
        }
    };
    assert_eq!(steps_of(refused).await?, 0);
    // The run that can run has its checkout and both steps.
    assert_eq!(steps_of(queued).await?, 3);
    let m = parse(&scrape(&app).await?)?;
    let finished = |state: &str| value(&m, "flowgrid_runs_finished_total", &[("state", state)]);
    assert_eq!((finished("failure"), finished("success")), (1.0, 0.0));
    assert_eq!(
        value(&m, "flowgrid_runs", &[("state", "queued")]),
        1.0,
        "only the run that can run waits"
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn the_page_follows_what_happened() -> anyhow::Result<()> {
    use crate::protocol::VERSION;
    let (app, dir) = app_with(Some(TOKEN)).await?;
    let time = now();
    let steps = "steps: [{name: a, image: alpine, run: a}, {name: b, image: alpine, run: b}]";
    fixtures::project_with_id(&app.db, 1, "p", "https://h/r", "", steps).await?;
    // Five runners: online with room for two, offline, paused, revoked, speaking another protocol.
    for (name, protocol, seen, paused, revoked, capacity) in [
        ("a", VERSION, time, 0, 0, 2),
        ("b", VERSION, time - 1000, 0, 0, 4),
        ("c", VERSION, time, 1, 0, 8),
        ("d", VERSION, time, 0, 1, 16),
        ("e", 1, time, 0, 0, 32),
    ] {
        sqlx::query(
            "INSERT INTO runners
               (name, capacity, credential_hash, protocol_version, last_seen_at, paused, revoked)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(name)
        .bind(capacity)
        .bind(auth::hash_token(&format!("fgr_{name}")))
        .bind(protocol)
        .bind(seen)
        .bind(paused)
        .bind(revoked)
        .execute(&app.db)
        .await?;
    }
    for _ in 0..5 {
        queue::create(&app, 1).await?.context("no run")?;
    }
    // Runner a takes two, and they end through the runner's own routes: the first passes, the
    // second fails in its second step.
    for id in [1, 2] {
        queue::claim(&app, 1).await?.context("nothing to claim")?;
        sqlx::query("UPDATE runs SET started_at = started_at - ? WHERE id = ?")
            .bind(if id == 1 { 45 } else { 400 })
            .bind(id)
            .execute(&app.db)
            .await?;
    }
    let runner = |uri: String, body: &str| {
        Request::builder()
            .method("POST")
            .uri(uri)
            .header("authorization", "Bearer fgr_a")
            .header("flowgrid-protocol", VERSION.to_string())
            .header("content-type", "application/json")
            .body(Body::from(body.to_owned()))
    };
    for (run, step, state) in [
        (1, 0, "success"),
        (1, 1, "success"),
        (1, 2, "success"),
        (2, 0, "success"),
        (2, 1, "failure"),
    ] {
        let body = format!(r#"{{"state":"{state}","exit_code":0}}"#);
        let (code, _, _) = send(
            &app,
            runner(format!("/api/v1/runner/runs/{run}/steps/{step}"), &body)?,
        )
        .await?;
        assert_eq!(code, StatusCode::OK);
    }
    for (run, state) in [(1, "success"), (2, "failure")] {
        let body = format!(r#"{{"state":"{state}","error":""}}"#);
        let (code, _, _) = send(
            &app,
            runner(format!("/api/v1/runner/runs/{run}/finish"), &body)?,
        )
        .await?;
        assert_eq!(code, StatusCode::OK);
    }
    // A third is running, a fourth was cancelled while it waited, a fifth waits.
    queue::claim(&app, 1).await?.context("third")?;
    queue::cancel(&app, 4).await?;
    sqlx::query("UPDATE runs SET created_at = created_at - 90 WHERE id = 5")
        .execute(&app.db)
        .await?;
    // Two logins with a wrong password, and then enough to be turned away.
    let login = || {
        form(
            "/api/v1/login",
            "",
            r#"{"email":"nobody","password":"wrong"}"#,
        )
    };
    for _ in 0..12 {
        send(&app, login()?).await?;
    }

    let text = scrape(&app).await?;
    let m = parse(&text)?;
    let v = |name: &str, labels: &[(&str, &str)]| value(&m, name, labels);
    assert_eq!(
        v(
            "flowgrid_build_info",
            &[("version", env!("CARGO_PKG_VERSION"))]
        ),
        1.0
    );
    for (state, n) in [
        ("queued", 1.0),
        ("awaiting_approval", 0.0),
        ("running", 1.0),
    ] {
        assert_eq!(v("flowgrid_runs", &[("state", state)]), n, "{state}");
    }
    let age = v("flowgrid_queue_oldest_age_seconds", &[]);
    assert!((90.0..=93.0).contains(&age), "{age}");
    for (state, n) in [
        ("success", 1.0),
        ("failure", 1.0),
        ("cancelled", 1.0),
        ("timed_out", 0.0),
        ("lost", 0.0),
        ("skipped", 0.0),
    ] {
        assert_eq!(
            v("flowgrid_runs_finished_total", &[("state", state)]),
            n,
            "{state}"
        );
    }
    // Steps: run 1 passed all three. Run 2: the first passed, the second failed, the third was
    // never reached. Run 4 was cancelled with its three still waiting.
    for (state, n) in [
        ("success", 4.0),
        ("failure", 1.0),
        ("skipped", 4.0),
        ("cancelled", 0.0),
    ] {
        assert_eq!(
            v("flowgrid_steps_finished_total", &[("state", state)]),
            n,
            "step {state}"
        );
    }
    // 45 s and 400 s, from the claim to the end.
    assert_eq!(v("flowgrid_run_duration_seconds_count", &[]), 2.0);
    let sum = v("flowgrid_run_duration_seconds_sum", &[]);
    assert!((445.0..=449.0).contains(&sum), "{sum}");
    for (le, n) in [
        ("30", 0.0),
        ("60", 1.0),
        ("300", 1.0),
        ("600", 2.0),
        ("+Inf", 2.0),
    ] {
        assert_eq!(
            v("flowgrid_run_duration_seconds_bucket", &[("le", le)]),
            n,
            "le {le}"
        );
    }
    for (state, n) in [
        ("online", 1.0),
        ("paused", 1.0),
        ("offline", 1.0),
        ("outdated", 1.0),
        ("revoked", 1.0),
    ] {
        assert_eq!(
            v("flowgrid_runners", &[("state", state)]),
            n,
            "runner {state}"
        );
    }
    assert_eq!(
        v("flowgrid_runner_capacity_slots", &[]),
        2.0,
        "the online runner that is not paused"
    );
    assert_eq!(v("flowgrid_runner_slots_in_use", &[]), 1.0);
    // Not revoked: a (now), b (1000 s), c, e. The newest and the oldest.
    assert!(v("flowgrid_runner_heartbeat_age_seconds", &[("stat", "min")]) <= 3.0);
    let oldest = v("flowgrid_runner_heartbeat_age_seconds", &[("stat", "max")]);
    assert!((1000.0..=1003.0).contains(&oldest), "{oldest}");
    // Ten wrong passwords, then two turned away. The runner routes were answered.
    assert_eq!(v("flowgrid_login_failures_total", &[]), 10.0);
    assert_eq!(v("flowgrid_login_lockouts_total", &[]), 2.0);
    assert!(
        v(
            "flowgrid_http_requests_total",
            &[("group", "runner"), ("class", "2xx")]
        ) >= 7.0
    );
    assert!(
        v(
            "flowgrid_http_requests_total",
            &[("group", "api"), ("class", "4xx")]
        ) >= 12.0
    );
    assert_eq!(v("flowgrid_password_hashing_permits_limit", &[]), 4.0);
    assert!(v("flowgrid_password_hashing_permits_in_use", &[]) <= 4.0);
    assert!(
        v("flowgrid_database_size_bytes", &[]) + v("flowgrid_database_wal_size_bytes", &[]) > 0.0
    );
    assert!(v("flowgrid_data_dir_filesystem_free_bytes", &[]) > 0.0);
    assert!(
        v("flowgrid_data_dir_filesystem_free_bytes", &[])
            <= v("flowgrid_data_dir_filesystem_size_bytes", &[])
    );
    assert_eq!(v("flowgrid_poll_cycles_total", &[("forge", "github")]), 0.0);
    assert_eq!(
        v(
            "flowgrid_forge_rate_limit_pause_seconds",
            &[("forge", "github")]
        ),
        0.0
    );
    assert!(v("flowgrid_process_start_time_seconds", &[]) > 1.7e9);
    assert!(
        cfg!(not(target_os = "linux")) || v("flowgrid_process_resident_memory_bytes", &[]) > 1e6
    );
    // Measured in the background, and not there before the first walk.
    assert!(!text.contains("flowgrid_log_stored_bytes"));
    let (all, logs) = metrics::walk(&dir);
    assert!(all > 0 && logs == 0);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn polling_is_counted_per_round() -> anyhow::Result<()> {
    let (app, dir) = app_with(Some(TOKEN)).await?;
    let before = parse(&scrape(&app).await?)?;
    assert_eq!(
        value(
            &before,
            "flowgrid_poll_last_success_timestamp_seconds",
            &[("forge", "github")]
        ),
        0.0
    );
    app.metrics
        .polled(Duration::from_millis(1500), true, Duration::from_secs(30));
    app.metrics
        .polled(Duration::from_millis(500), false, Duration::from_secs(30));
    let m = parse(&scrape(&app).await?)?;
    let f = [("forge", "github")];
    assert_eq!(value(&m, "flowgrid_poll_cycles_total", &f), 2.0);
    assert_eq!(value(&m, "flowgrid_poll_errors_total", &f), 1.0);
    assert_eq!(value(&m, "flowgrid_poll_duration_seconds", &f), 0.5);
    let good = value(&m, "flowgrid_poll_last_success_timestamp_seconds", &f);
    assert!((now() as f64 - good).abs() < 3.0);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn the_histogram_keeps_to_its_rules() -> anyhow::Result<()> {
    let (app, dir) = app_with(Some(TOKEN)).await?;
    for secs in [0, 1, 2, 5, 61, 7200, 7201, 1_000_000] {
        app.metrics.observe(secs);
    }
    let m = parse(&scrape(&app).await?)?;
    let bucket = |le: &str| value(&m, "flowgrid_run_duration_seconds_bucket", &[("le", le)]);
    assert_eq!(
        (
            bucket("1"),
            bucket("5"),
            bucket("120"),
            bucket("7200"),
            bucket("+Inf")
        ),
        (2.0, 4.0, 5.0, 6.0, 8.0)
    );
    assert_eq!(value(&m, "flowgrid_run_duration_seconds_count", &[]), 8.0);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// --- what it costs ---

#[tokio::test]
async fn the_number_of_series_does_not_grow_with_the_data() -> anyhow::Result<()> {
    let (app, dir) = app_with(Some(TOKEN)).await?;
    let before = shape(&parse(&scrape(&app).await?)?);
    assert!(before.len() > 60 && before.len() < 140, "{}", before.len());
    // 500 projects of their own names, and 2,000 runs in every state, with branch names.
    let mut tx = app.db.begin().await?;
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 500)
         INSERT INTO projects (name) SELECT 'project-' || i FROM n",
    )
    .execute(&mut *tx)
    .await?;
    // A trigger made each one's source row, empty.
    sqlx::query(
        "UPDATE project_url_sources
         SET repo_url = 'https://git.example/team-' || project_id || '/repo'",
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000)
         INSERT INTO runs (project_id, number, state, created_at, started_at, finished_at, branch, sha, author)
         SELECT 1 + i % 500, i,
                CASE i % 8 WHEN 0 THEN 'queued' WHEN 1 THEN 'running' WHEN 2 THEN 'success'
                  WHEN 3 THEN 'failure' WHEN 4 THEN 'cancelled' WHEN 5 THEN 'timed_out'
                  WHEN 6 THEN 'lost' ELSE 'skipped' END,
                1700000000 + i, 1700000000 + i, 1700000100 + i, 'feature/branch-' || i,
                printf('%040d', i), 'author-' || i
         FROM n",
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    for i in 0..30 {
        user(&app, &format!("person-{i}"), false).await?;
    }
    let after = parse(&scrape(&app).await?)?;
    assert_eq!(before, shape(&after), "the series changed with the data");
    assert_eq!(
        value(&after, "flowgrid_runs", &[("state", "queued")]),
        250.0,
        "the data is read"
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn the_page_holds_no_names_urls_or_tokens() -> anyhow::Result<()> {
    let (app, dir) = app_with(Some(TOKEN)).await?;
    let project = fixtures::github_project(&app.db, "secret-team/private-repo", 1, 1).await?;
    fixtures::project_labels(&app.db, project, "gpu,secret-label").await?;
    sqlx::query("UPDATE projects SET name = 'internal-codename' WHERE id = ?")
        .bind(project)
        .execute(&app.db)
        .await?;
    sqlx::query("UPDATE project_polls SET poll_error = ? WHERE project_id = ?")
        .bind("GitHub answered 500 for secret-team")
        .bind(project)
        .execute(&app.db)
        .await?;
    user(&app, "alice-the-admin", true).await?;
    let runner =
        fixtures::runner(&app.db, "builder-secret-host", "gpu", 1, "fgr_hash_secret").await?;
    sqlx::query("UPDATE runners SET last_seen_at = ? WHERE id = ?")
        .bind(now())
        .bind(runner)
        .execute(&app.db)
        .await?;
    sqlx::query(
        "INSERT INTO runs (project_id, number, state, created_at, branch, sha, author, message, ref_name)
         VALUES (1, (SELECT COALESCE(MAX(number), 0) + 1 FROM runs WHERE project_id = 1), 'queued', ?, 'release/secret-branch', 'deadbeefdeadbeef', 'bob@example.com', 'a secret message', 'v9-secret')",
    )
    .bind(now())
    .execute(&app.db)
    .await?;
    sqlx::query("INSERT INTO audit_entries (created_at, actor_kind, actor_name, action, category, note) VALUES (?, 'user', 'alice-the-admin', 'x', 'system', 'secret-detail')")
        .bind(now())
        .execute(&app.db)
        .await?;
    let text = scrape(&app).await?;
    parse(&text)?;
    let dir_name = dir.display().to_string();
    for secret in [
        "internal-codename",
        "secret-team",
        "private-repo",
        "secret-label",
        "alice",
        "builder-secret",
        "fgr_hash",
        "secret-branch",
        "deadbeef",
        "bob@",
        "example.com",
        "secret message",
        "v9-secret",
        "secret-detail",
        TOKEN,
        "mgs_",
        "master.key",
        &dir_name,
        "github.com",
    ] {
        assert!(!text.contains(secret), "{secret} is in the page");
    }
    // Every label is from the fixed lists.
    let allowed: BTreeSet<&str> = ["version", "state", "le", "stat", "forge", "group", "class"]
        .into_iter()
        .collect();
    for sample in parse(&text)? {
        assert!(
            sample.labels.keys().all(|k| allowed.contains(k.as_str())),
            "{:?}",
            sample.labels
        );
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn two_scrapes_in_the_window_cost_one_read() -> anyhow::Result<()> {
    let (mut app, dir) = app_with(Some(TOKEN)).await?;
    Arc::get_mut(&mut app).context("shared")?.metrics.ttl = Duration::from_millis(400);
    let reads = || {
        app.metrics
            .collections
            .load(std::sync::atomic::Ordering::Relaxed)
    };
    let first = scrape(&app).await?;
    let second = scrape(&app).await?;
    assert_eq!(
        (first, reads()),
        (second, 1),
        "the same page, from one read"
    );
    // Together, as Prometheus replicas might: still one.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let all = futures_util::future::join_all((0..10).map(|_| scrape(&app))).await;
    assert!(all.into_iter().all(|r| r.is_ok()));
    assert_eq!(reads(), 2);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_slow_database_ends_the_scrape_and_not_the_next_login() -> anyhow::Result<()> {
    let (mut app, dir) = app_with(Some(TOKEN)).await?;
    Arc::get_mut(&mut app).context("shared")?.metrics.timeout = Duration::from_millis(400);
    let cookie = log_in(&app, "").await?;
    // The one connection is busy for longer than a scrape may wait.
    let busy = app.db.acquire().await?;
    let began = Instant::now();
    let (code, _, body) = send(&app, scrape_request("", &format!("Bearer {TOKEN}"))?).await?;
    assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        body,
        r#"{"error":{"code":"error","message":"metrics are not available right now"}}"#
    );
    assert!(
        began.elapsed() < Duration::from_secs(3),
        "{:?}",
        began.elapsed()
    );
    // Gone again, the scrape leaves nothing behind that a login would wait for.
    drop(busy);
    let began = Instant::now();
    let (code, _, _) = send(
        &app,
        form(
            "/api/v1/login",
            "",
            r#"{"email":"admin@example.com","password":"correct horse battery"}"#,
        )?,
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    assert_eq!(
        send(&app, page("/api/v1/projects", &cookie)?).await?.0,
        StatusCode::OK
    );
    assert!(
        began.elapsed() < Duration::from_secs(2),
        "{:?}",
        began.elapsed()
    );
    // And the next scrape works: a failure is not cached.
    assert!(scrape(&app).await.is_ok());
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn the_page_says_when_the_server_is_not_ready() -> anyhow::Result<()> {
    let (mut app, dir) = app_with(Some(TOKEN)).await?;
    {
        let inner = Arc::get_mut(&mut app).context("shared")?;
        inner.metrics.ready.ttl = Duration::ZERO;
        // A data directory that is not there: the database still answers, the server is not ready.
        inner.data_dir = dir.join("gone");
    }
    let m = parse(&scrape(&app).await?)?;
    assert_eq!(value(&m, "flowgrid_ready", &[]), 0.0);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
