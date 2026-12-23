//! The install endpoints: what they list, what they refuse, and what can reach the script.

use super::tests::test_app;
use super::*;
use crate::protocol;
use anyhow::Context;
use axum::body::Body;
use serde_json::Value;
use std::path::Path;
use tower::ServiceExt;

const DEB: &str = "flowgrid-runner_0.0.0_amd64.deb";
const DEB_ARM: &str = "flowgrid-runner_0.0.0_arm64.deb";
const RPM: &str = "flowgrid-runner-0.0.0-1.x86_64.rpm";
const TAR: &str = "flowgrid-linux-amd64.tar.gz";

fn sha256(bytes: &[u8]) -> String {
    crate::hash::sha256_hex(bytes)
}

/// A server whose package directory holds `files`.
async fn app_with(files: &[(&str, &[u8])]) -> anyhow::Result<(App, PathBuf)> {
    let (mut app, dir) = test_app().await?;
    let packages = dir.join("packages");
    std::fs::create_dir_all(&packages)?;
    for (name, bytes) in files {
        std::fs::write(packages.join(name), bytes)?;
    }
    // A listing that is never old: the files above are there for the next request.
    Arc::get_mut(&mut app).context("the app is shared")?.install =
        install::Install::tuned(packages, Duration::ZERO, Duration::from_secs(600));
    Ok((app, dir))
}

async fn get(app: &App, uri: &str, headers: &[(&str, &str)]) -> anyhow::Result<Response> {
    let mut request = Request::builder().uri(uri);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    Ok(router(app.clone())
        .oneshot(request.body(Body::empty())?)
        .await?)
}

async fn text(response: Response) -> anyhow::Result<String> {
    let bytes = axum::body::to_bytes(response.into_body(), 16 << 20).await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn header<'a>(response: &'a Response, name: &str) -> &'a str {
    response
        .headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
}

/// The answers every public file shares with the rest of the server.
fn assert_standard_headers(response: &Response) {
    assert_eq!(header(response, "x-content-type-options"), "nosniff");
    assert!(header(response, "content-security-policy").contains("default-src 'self'"));
    assert_eq!(header(response, "cache-control"), "no-cache");
    assert!(header(response, "etag").starts_with('"'));
}

#[tokio::test]
async fn the_manifest_matches_the_files_and_their_checksums() -> anyhow::Result<()> {
    let big = vec![7u8; 200_000];
    let (app, dir) = app_with(&[
        (DEB, b"deb amd64"),
        (DEB_ARM, b"deb arm64"),
        (RPM, b"rpm"),
        (TAR, &big),
        // Not packages: another name, an unknown architecture, a version that is not one,
        // the checksum file itself and a hidden file.
        ("SHA256SUMS", b"old"),
        ("notes.txt", b"x"),
        ("flowgrid-runner_0.0.0_i386.deb", b"x"),
        ("flowgrid-runner_latest_amd64.deb", b"x"),
        ("flowgrid-runner_0.0.0_amd64.deb.sig", b"x"),
        (".flowgrid-runner_0.0.0_amd64.deb", b"x"),
    ])
    .await?;
    let packages = dir.join("packages");
    // A directory and a link, both named like packages.
    std::fs::create_dir(packages.join("flowgrid-runner_9.9.9_amd64.deb"))?;
    std::fs::write(dir.join("elsewhere"), b"outside")?;
    std::os::unix::fs::symlink(
        dir.join("elsewhere"),
        packages.join("flowgrid-runner_8.8.8_amd64.deb"),
    )?;

    let response = get(&app, "/install/manifest.json", &[]).await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header(&response, "content-type"), "application/json");
    assert_standard_headers(&response);
    let manifest: Value = serde_json::from_str(&text(response).await?)?;
    assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(manifest["protocol"], protocol::VERSION);
    assert_eq!(manifest["external_url"], "https://ci.example");
    let files = manifest["files"].as_array().context("files")?;
    let names: Vec<_> = files.iter().filter_map(|f| f["name"].as_str()).collect();
    // Sorted by name.
    assert_eq!(names, [TAR, RPM, DEB, DEB_ARM].map(str::to_owned));
    for (file, (kind, arch, bytes)) in files.iter().zip([
        ("tar", "amd64", big.clone()),
        ("rpm", "amd64", b"rpm".to_vec()),
        ("deb", "amd64", b"deb amd64".to_vec()),
        ("deb", "arm64", b"deb arm64".to_vec()),
    ]) {
        assert_eq!(file["kind"], kind);
        assert_eq!(file["arch"], arch);
        assert_eq!(file["version"], "0.0.0");
        assert_eq!(file["size"], bytes.len());
        assert_eq!(file["sha256"], sha256(&bytes));
    }

    // The checksum file is made from the same listing, in the format `sha256sum -c` reads.
    let response = get(&app, "/install/SHA256SUMS", &[]).await?;
    assert_eq!(
        header(&response, "content-type"),
        "text/plain; charset=utf-8"
    );
    assert_standard_headers(&response);
    let sums = text(response).await?;
    assert_eq!(
        sums,
        format!(
            "{}  {TAR}\n{}  {RPM}\n{}  {DEB}\n{}  {DEB_ARM}\n",
            sha256(&big),
            sha256(b"rpm"),
            sha256(b"deb amd64"),
            sha256(b"deb arm64")
        )
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_changed_file_is_listed_with_its_new_checksum() -> anyhow::Result<()> {
    let (app, dir) = app_with(&[(DEB, b"one")]).await?;
    let sums = |app: App| async move { text(get(&app, "/install/SHA256SUMS", &[]).await?).await };
    assert!(sums(app.clone()).await?.starts_with(&sha256(b"one")));
    std::fs::write(dir.join("packages").join(DEB), b"another")?;
    assert!(sums(app.clone()).await?.starts_with(&sha256(b"another")));
    std::fs::remove_file(dir.join("packages").join(DEB))?;
    let gone = get(&app, "/install/SHA256SUMS", &[]).await?;
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_package_is_streamed_whole_with_its_headers() -> anyhow::Result<()> {
    // More than one chunk, so that the stream is exercised.
    let big: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    let (app, dir) = app_with(&[(TAR, &big), (DEB, b"deb"), (RPM, b"rpm")]).await?;
    let response = get(&app, &format!("/install/packages/{TAR}"), &[]).await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header(&response, "content-length"), "300000");
    assert_eq!(header(&response, "content-type"), "application/gzip");
    assert_eq!(
        header(&response, "content-disposition"),
        format!("attachment; filename=\"{TAR}\"")
    );
    assert_eq!(header(&response, "etag"), format!("\"{}\"", sha256(&big)));
    assert_standard_headers(&response);
    let body = axum::body::to_bytes(response.into_body(), 1 << 20).await?;
    assert_eq!(body.as_ref(), big.as_slice());

    for (name, kind) in [
        (DEB, "application/vnd.debian.binary-package"),
        (RPM, "application/x-rpm"),
    ] {
        let response = get(&app, &format!("/install/packages/{name}"), &[]).await?;
        assert_eq!(header(&response, "content-type"), kind);
    }

    // A client that has the file asks only whether it changed.
    let etag = format!("\"{}\"", sha256(b"deb"));
    for validator in [etag.as_str(), "*", &format!("\"x\", W/{etag}")] {
        let response = get(
            &app,
            &format!("/install/packages/{DEB}"),
            &[("if-none-match", validator)],
        )
        .await?;
        assert_eq!(response.status(), StatusCode::NOT_MODIFIED, "{validator}");
        assert_eq!(header(&response, "etag"), etag);
        assert!(text(response).await?.is_empty());
    }
    let response = get(
        &app,
        &format!("/install/packages/{DEB}"),
        &[("if-none-match", "\"other\"")],
    )
    .await?;
    assert_eq!(response.status(), StatusCode::OK);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn names_outside_the_listing_are_not_found_and_leave_the_directory_alone()
-> anyhow::Result<()> {
    let (app, dir) = app_with(&[(DEB, b"deb"), ("SHA256SUMS", b"x"), ("notes.txt", b"x")]).await?;
    let packages = dir.join("packages");
    // Files a path trick would reach: a package-shaped file beside the directory, a
    // directory and a link inside it.
    std::fs::write(dir.join(DEB_ARM), b"the secret outside")?;
    std::fs::create_dir(packages.join("flowgrid-runner_9.9.9_amd64.deb"))?;
    std::os::unix::fs::symlink(dir.join(DEB_ARM), packages.join(RPM))?;
    let inside = packages.join(DEB).display().to_string().replace('/', "%2F");
    let long = "a".repeat(5000);
    let long_valid = format!("flowgrid-runner_{}_amd64.deb", "1".repeat(5000));
    let hostile = [
        format!("..%2F{DEB_ARM}"),
        format!("%2e%2e%2f{DEB_ARM}"),
        format!("%2E%2E/{DEB_ARM}"),
        format!("..%252F{DEB_ARM}"),
        format!("..%5C{DEB_ARM}"),
        format!("....%2F%2F{DEB_ARM}"),
        format!("{DEB}%2F..%2F..%2F{DEB_ARM}"),
        format!("%2F{inside}"),
        inside.clone(),
        "%2Fetc%2Fpasswd".into(),
        "etc%2Fpasswd".into(),
        format!("{DEB}%00"),
        format!("%00{DEB}"),
        format!("{DEB}%20"),
        format!("{DEB}%0A"),
        DEB.to_uppercase(),
        "..".into(),
        ".".into(),
        "%2e%2e".into(),
        "SHA256SUMS".into(),
        "notes.txt".into(),
        // A directory, and a link, each named as a package.
        "flowgrid-runner_9.9.9_amd64.deb".into(),
        RPM.into(),
        long,
        long_valid,
        "nothing.deb".into(),
        "%E2%80%AE".into(),
        "%ff%fe".into(),
    ];
    for name in &hostile {
        let response = get(&app, &format!("/install/packages/{name}"), &[]).await?;
        let code = response.status();
        let body = text(response).await?;
        // Bytes that are not text are refused by the router, before any lookup.
        let refused = code == StatusCode::NOT_FOUND
            || (name.starts_with("%ff") && code == StatusCode::BAD_REQUEST);
        assert!(refused, "{name} answered {code}");
        assert!(!body.contains("secret"), "{name}");
    }
    // A slash makes it another route, which does not exist.
    for path in [
        format!("/install/packages/{DEB}/"),
        format!("/install/packages/x/{DEB}"),
        "/install/packages/".into(),
        "/install/packages".into(),
        format!("/install/../{DEB_ARM}"),
    ] {
        let code = get(&app, &path, &[]).await?.status();
        assert_ne!(code, StatusCode::OK, "{path}");
    }
    // The real one still works, and the directory is as it was.
    assert_eq!(
        get(&app, &format!("/install/packages/{DEB}"), &[])
            .await?
            .status(),
        StatusCode::OK
    );
    assert_eq!(std::fs::read(dir.join(DEB_ARM))?, b"the secret outside");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn no_packages_is_an_answer_and_not_a_failure() -> anyhow::Result<()> {
    // The directory does not exist, then it exists and is empty, then it holds only others.
    let (app, dir) = test_app().await?;
    for stage in 0..3 {
        if stage > 0 {
            std::fs::create_dir_all(dir.join("packages"))?;
        }
        if stage > 1 {
            std::fs::write(dir.join("packages").join("README"), b"x")?;
        }
        for path in [
            "/install/manifest.json".to_owned(),
            "/install/SHA256SUMS".to_owned(),
            format!("/install/packages/{DEB}"),
        ] {
            let response = get(&app, &path, &[]).await?;
            assert_eq!(
                response.status(),
                StatusCode::NOT_FOUND,
                "{path} at {stage}"
            );
            assert_eq!(header(&response, "x-content-type-options"), "nosniff");
            if !path.contains("packages") {
                let body: Value = serde_json::from_str(&text(response).await?)?;
                assert_eq!(body["error"]["message"], "no packages available");
            }
        }
        // The script is still given: it says what the server lacks when it runs.
        let response = get(&app, "/install/runner.sh", &[]).await?;
        assert_eq!(response.status(), StatusCode::OK);
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn only_a_few_downloads_run_at_once() -> anyhow::Result<()> {
    let (app, dir) = app_with(&[(DEB, &vec![1u8; 100_000])]).await?;
    let uri = format!("/install/packages/{DEB}");
    let mut open = Vec::new();
    for _ in 0..8 {
        let response = get(&app, &uri, &[]).await?;
        assert_eq!(response.status(), StatusCode::OK);
        // Unread: the body, and with it the place, stays taken.
        open.push(response);
    }
    let response = get(&app, &uri, &[]).await?;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(header(&response, "retry-after"), "5");
    // The listings do not count against it.
    assert_eq!(
        get(&app, "/install/SHA256SUMS", &[]).await?.status(),
        StatusCode::OK
    );
    // A client that goes away gives its place back.
    drop(open.pop());
    let response = get(&app, &uri, &[]).await?;
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 1 << 20).await?;
    assert_eq!(body.len(), 100_000);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn the_script_carries_the_configured_address_and_no_other() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    // Whatever the request says about itself.
    let headers = [
        ("host", "evil.example"),
        ("x-forwarded-host", "evil.example"),
        ("x-forwarded-proto", "http"),
        ("forwarded", "host=evil.example;proto=http"),
        ("origin", "https://evil.example"),
    ];
    let response = get(&app, "/install/runner.sh", &headers).await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header(&response, "content-type"),
        "text/plain; charset=utf-8"
    );
    assert_standard_headers(&response);
    let script = text(response).await?;
    assert!(script.starts_with("#!/bin/sh\n"));
    assert!(script.contains("\nSERVER='https://ci.example'\n"));
    assert!(!script.contains("evil.example"));
    assert!(!script.contains(install::PLACEHOLDER));
    assert!(script.contains("\nset -eu\n"));
    assert!(script.trim_end().ends_with("main \"$@\""));
    assert!(!script.contains('\r'));
    // The address appears only where it is assigned, so nothing else can be changed by it.
    assert_eq!(script.matches("https://ci.example").count(), 1);

    // A validator makes a repeat free, and a new address is a new version.
    let etag = header(&get(&app, "/install/runner.sh", &[]).await?, "etag").to_owned();
    let again = get(&app, "/install/runner.sh", &[("if-none-match", &etag)]).await?;
    assert_eq!(again.status(), StatusCode::NOT_MODIFIED);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn without_an_external_url_the_script_says_so_and_fails() -> anyhow::Result<()> {
    let (mut app, dir) = test_app().await?;
    Arc::get_mut(&mut app).context("shared")?.external_url = None;
    let response = get(&app, "/install/runner.sh", &[("host", "evil.example")]).await?;
    assert_eq!(response.status(), StatusCode::OK);
    let script = text(response).await?;
    assert!(script.contains("FLOWGRID_EXTERNAL_URL"));
    assert!(!script.contains("evil.example"));
    // `curl | sh` shows the message and the pipeline fails, instead of doing nothing.
    let file = dir.join("not-configured.sh");
    std::fs::write(&file, &script)?;
    let run = std::process::Command::new("sh").arg(&file).output()?;
    assert_eq!(run.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&run.stderr).contains("FLOWGRID_EXTERNAL_URL"));
    // The manifest says so too, for the page.
    std::fs::create_dir_all(dir.join("packages"))?;
    std::fs::write(dir.join("packages").join(DEB), b"x")?;
    let manifest = get(&app, "/install/manifest.json", &[]).await?;
    let manifest: Value = serde_json::from_str(&text(manifest).await?)?;
    assert_eq!(manifest["external_url"], Value::Null);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// What a person might put in a setting by mistake, or an attacker on purpose.
fn hostile_addresses() -> Vec<String> {
    let mut all: Vec<String> = [
        "",
        "ci.example",
        "//ci.example",
        "ftp://ci.example",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "https://",
        "https:///",
        "https://ci.example/path",
        "https://ci.example/a/b",
        "https://ci.example?x=1",
        "https://ci.example#x",
        "https://user@ci.example",
        "https://user:password@ci.example",
        "https://ci.example:",
        "https://ci.example:0",
        "https://ci.example:65536",
        "https://ci.example:99999999",
        "https://ci.example:80a",
        "https://ci.example:80:80",
        "https://ci.example.",
        "https://.ci.example",
        "https://ci..example",
        "https://-ci.example",
        "https://ci-.example",
        "https://ci_example",
        "https://ci example",
        "https://ci.example ",
        " https://ci.example",
        "https://ci.example\nrm -rf /",
        "https://ci.example\r\nx",
        "https://ci.example'; rm -rf /; '",
        "https://ci.example\"; rm -rf /; \"",
        "https://ci.example$(id)",
        "https://ci.example`id`",
        "https://ci.example${IFS}id",
        "https://ci.example;id",
        "https://ci.example&&id",
        "https://ci.example|id",
        "https://ci.example>x",
        "https://ci.example\\x",
        "https://ci.example%00",
        "https://ci.example\u{0}",
        "https://ci.example\u{202e}",
        "https://bücher.example",
        "https://ci.example*",
        "https://[::1",
        "https://[::1]x",
        "https://[::1]:",
        "https://[not-an-address]",
        "https://[::1]'",
        "http://[;id]",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    all.push(format!("https://{}.example", "a".repeat(64)));
    all.push(format!("https://{}", "a.".repeat(200)));
    // Each unsafe character in each position of an address that is fine without it.
    for bad in "'\"$`;&|<>()*?[]{}\\!#%@ ^~\n\r\t\u{0}\u{7f}é".chars() {
        for at in [
            "https://",
            "https://ci",
            "https://ci.example",
            "https://ci.example:8080",
        ] {
            all.push(format!("{at}{bad}"));
            all.push(format!("{at}{bad}{bad}x"));
        }
        all.push(format!("https://{bad}ci.example"));
        all.push(format!("https://ci.example:80{bad}"));
    }
    all
}

#[test]
fn hostile_external_urls_are_refused_and_never_reach_the_script() {
    for hostile in hostile_addresses() {
        assert!(
            install::validate_external_url(&hostile).is_err(),
            "accepted {hostile:?}"
        );
        // Even if one slipped past the startup check, the script would not take it.
        let script = install::render(Some(&hostile));
        assert!(script.contains("FLOWGRID_EXTERNAL_URL"), "{hostile:?}");
        assert!(!script.contains("main \"$@\""), "{hostile:?}");
        for dangerous in ["'; ", "$(", "`id`", "rm -rf"] {
            assert!(!script.contains(dangerous), "{hostile:?}");
        }
    }
}

#[test]
fn ordinary_external_urls_are_accepted_as_they_are() {
    for (given, kept) in [
        (
            "https://flowgrid.example.internal",
            "https://flowgrid.example.internal",
        ),
        (
            "https://flowgrid.example.internal/",
            "https://flowgrid.example.internal",
        ),
        ("http://localhost:5184", "http://localhost:5184"),
        ("http://192.168.1.20:8080", "http://192.168.1.20:8080"),
        ("https://ci.example:8443", "https://ci.example:8443"),
        ("https://[2001:db8::7]:8443", "https://[2001:db8::7]:8443"),
        ("http://[::1]", "http://[::1]"),
        (
            "https://xn--bcher-kva.example",
            "https://xn--bcher-kva.example",
        ),
        ("https://CI.Example.com", "https://ci.example.com"),
        ("https://ci.example:443", "https://ci.example"),
        ("http://ci.example:80/", "http://ci.example"),
        ("http://ci.example:443", "http://ci.example:443"),
        ("https://ci.example:80", "https://ci.example:80"),
        ("https://ci.example:0443", "https://ci.example"),
        ("https://[2001:DB8::7]:8443", "https://[2001:db8::7]:8443"),
    ] {
        assert_eq!(
            install::validate_external_url(given).ok().as_deref(),
            Some(kept),
            "{given}"
        );
        let script = install::render(Some(kept));
        assert!(script.contains(&format!("\nSERVER='{kept}'\n")), "{given}");
    }
}

#[tokio::test]
async fn the_server_does_not_start_with_a_hostile_external_url() -> anyhow::Result<()> {
    use clap::{Args, FromArgMatches};
    // If the check were missing the server would start and run for ever, so it gets seconds, and a
    // data directory of its own that the test removes.
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/test-data")
        .join(auth::random_token("start")?);
    for hostile in [
        "https://ci.example'; id; '",
        "https://ci.example/x",
        "ci.example",
    ] {
        let command = Options::augment_args(clap::Command::new("test"));
        let matches = command.try_get_matches_from([
            "test",
            "--external-url",
            hostile,
            "--listen",
            "127.0.0.1:0",
            "--data-dir",
            &dir.display().to_string(),
        ])?;
        let options = Options::from_arg_matches(&matches)?;
        let result = tokio::time::timeout(Duration::from_secs(5), run(options)).await;
        let error = result
            .context("the server started with it")?
            .err()
            .context("the server ran and ended without an error")?;
        assert!(format!("{error:#}").contains("external URL"), "{error:#}");
    }
    // It stopped before it made anything.
    assert!(!dir.exists());
    Ok(())
}

#[tokio::test]
async fn the_script_is_valid_shell_and_clean_under_shellcheck() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let script = text(get(&app, "/install/runner.sh", &[]).await?).await?;
    let file = dir.join("runner.sh");
    std::fs::write(&file, &script)?;
    let check = std::process::Command::new("sh")
        .arg("-n")
        .arg(&file)
        .output()?;
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    // The template has the address once, and the placeholder is a valid shell word.
    assert_eq!(install::SCRIPT.matches(install::PLACEHOLDER).count(), 1);
    // shellcheck runs when this host has it. CI does, and a missing one is no failure here.
    if let Ok(run) = std::process::Command::new("shellcheck")
        .args(["--shell=sh", "--severity=style"])
        .arg(&file)
        .output()
    {
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stdout)
        );
    }
    assert!(Path::new(&file).exists());
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// A server whose package directory holds `files`, with its own listing time and deadline.
async fn app_tuned(
    files: &[&str],
    ttl: Duration,
    deadline: Duration,
) -> anyhow::Result<(App, PathBuf)> {
    let (mut app, dir) = test_app().await?;
    let packages = dir.join("packages");
    std::fs::create_dir_all(&packages)?;
    for name in files {
        std::fs::write(packages.join(name), name.as_bytes().repeat(1000))?;
    }
    Arc::get_mut(&mut app).context("the app is shared")?.install =
        install::Install::tuned(packages, ttl, deadline);
    Ok((app, dir))
}

async fn get_from(app: &App, uri: &str, address: &str) -> anyhow::Result<Response> {
    let from: SocketAddr = format!("{address}:40000").parse()?;
    let request = Request::builder()
        .uri(uri)
        .extension(axum::extract::ConnectInfo(from))
        .body(Body::empty())?;
    Ok(router(app.clone()).oneshot(request).await?)
}

#[test]
fn versions_are_ordered_as_dpkg_orders_them() {
    use std::cmp::Ordering::{Equal, Greater, Less};
    for (a, b, order) in [
        ("0.9.0", "0.10.0", Less),
        ("0.10.0", "0.10.1", Less),
        ("0.9.0", "0.10.1", Less),
        ("1.2", "1.10", Less),
        ("2.0.0", "10.0.0", Less),
        ("1.0", "1.0.1", Less),
        ("1.0~rc1", "1.0", Less),
        ("0.0.0~git1700000000.abc1234", "0.0.0", Less),
        (
            "0.0.0~git1700000000.abc1234",
            "0.0.0~git1700000100.abc1234",
            Less,
        ),
        ("0.0.0~git99.abc", "0.0.0~git100.abc", Less),
        ("1.0", "1.0", Equal),
        ("1.00", "1.0", Equal),
        ("1.0a", "1.0", Greater),
        ("0.10.0", "0.9.0", Greater),
    ] {
        assert_eq!(install::version_cmp(a, b), order, "{a} against {b}");
        assert_eq!(
            install::version_cmp(b, a),
            order.reverse(),
            "{b} against {a}"
        );
    }
}

#[tokio::test]
async fn only_the_newest_version_of_each_format_is_offered() -> anyhow::Result<()> {
    let names = [
        "flowgrid-runner_0.9.0_amd64.deb",
        "flowgrid-runner_0.10.0_amd64.deb",
        "flowgrid-runner_0.10.1_amd64.deb",
        "flowgrid-runner_0.10.1~git1.abc_amd64.deb",
        "flowgrid-runner_0.9.0_arm64.deb",
        "flowgrid-runner-0.9.0-1.x86_64.rpm",
        "flowgrid-runner-0.10.1-1.x86_64.rpm",
        "flowgrid-runner-0.10.0-1.x86_64.rpm",
        "flowgrid-linux-amd64.tar.gz",
    ];
    let (app, dir) = app_tuned(&names, Duration::ZERO, Duration::from_secs(60)).await?;
    let manifest = get(&app, "/install/manifest.json", &[]).await?;
    let manifest: Value = serde_json::from_str(&text(manifest).await?)?;
    let listed: Vec<_> = manifest["files"]
        .as_array()
        .context("files")?
        .iter()
        .filter_map(|f| f["name"].as_str())
        .collect();
    // 0.10.1 is newer than 0.9.0 and than 0.10.0, though "0.9.0" sorts after "0.10.0" as text,
    // and the build with a tilde is older than the release it leads up to.
    assert_eq!(
        listed,
        [
            "flowgrid-linux-amd64.tar.gz",
            "flowgrid-runner-0.10.1-1.x86_64.rpm",
            "flowgrid-runner_0.10.1_amd64.deb",
            "flowgrid-runner_0.9.0_arm64.deb",
        ]
    );
    let sums = text(get(&app, "/install/SHA256SUMS", &[]).await?).await?;
    assert_eq!(sums.lines().count(), 4);
    // The others are not served by name either.
    for older in [
        "flowgrid-runner_0.9.0_amd64.deb",
        "flowgrid-runner-0.10.0-1.x86_64.rpm",
    ] {
        let code = get(&app, &format!("/install/packages/{older}"), &[])
            .await?
            .status();
        assert_eq!(code, StatusCode::NOT_FOUND, "{older}");
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn one_address_gets_two_downloads_at_once() -> anyhow::Result<()> {
    let (app, dir) = app_tuned(
        &["flowgrid-linux-amd64.tar.gz"],
        Duration::ZERO,
        Duration::from_secs(60),
    )
    .await?;
    let uri = "/install/packages/flowgrid-linux-amd64.tar.gz";
    let first = get_from(&app, uri, "192.0.2.1").await?;
    let second = get_from(&app, uri, "192.0.2.1").await?;
    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(second.status(), StatusCode::OK);
    let third = get_from(&app, uri, "192.0.2.1").await?;
    assert_eq!(third.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(text(third).await?.contains("this address"));
    // Another address has its own two, within the total of eight.
    let other = get_from(&app, uri, "192.0.2.2").await?;
    assert_eq!(other.status(), StatusCode::OK);
    // A place comes back when a download ends, and the count with it.
    drop(first);
    let again = get_from(&app, uri, "192.0.2.1").await?;
    assert_eq!(again.status(), StatusCode::OK);
    drop((second, other, again));
    let fresh = get_from(&app, uri, "192.0.2.1").await?;
    assert_eq!(fresh.status(), StatusCode::OK);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_download_that_takes_too_long_ends_and_gives_its_place_back() -> anyhow::Result<()> {
    let (app, dir) = app_tuned(
        &["flowgrid-linux-amd64.tar.gz"],
        Duration::ZERO,
        Duration::from_millis(150),
    )
    .await?;
    let uri = "/install/packages/flowgrid-linux-amd64.tar.gz";
    let slow_a = get_from(&app, uri, "192.0.2.1").await?;
    let slow_b = get_from(&app, uri, "192.0.2.1").await?;
    assert_eq!(
        get_from(&app, uri, "192.0.2.1").await?.status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    // Neither is read. At the deadline the places are free again, though the bodies are not.
    tokio::time::sleep(Duration::from_millis(400)).await;
    let next = get_from(&app, uri, "192.0.2.1").await?;
    assert_eq!(next.status(), StatusCode::OK);
    // And a body asked for after the deadline ends with an error instead of going on.
    assert!(
        axum::body::to_bytes(slow_a.into_body(), 1 << 20)
            .await
            .is_err()
    );
    drop((slow_b, next));
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn the_listing_is_kept_for_a_while_and_junk_does_not_look_at_the_directory()
-> anyhow::Result<()> {
    let (app, dir) = app_tuned(
        &["flowgrid-linux-amd64.tar.gz"],
        Duration::from_millis(700),
        Duration::from_secs(60),
    )
    .await?;
    assert_eq!(
        get(&app, "/install/SHA256SUMS", &[]).await?.status(),
        StatusCode::OK
    );
    // A package that appears now is not in the listing yet, and asking for it, or for names that are
    // no package at all, does not make a new one.
    std::fs::write(
        dir.join("packages").join("flowgrid-linux-arm64.tar.gz"),
        b"x",
    )?;
    let sums = text(get(&app, "/install/SHA256SUMS", &[]).await?).await?;
    assert_eq!(sums.lines().count(), 1);
    for junk in [
        "..%2Fx",
        "a%00b",
        "flowgrid-linux-arm64.tar.gz",
        "x".repeat(300).as_str(),
    ] {
        let code = get(&app, &format!("/install/packages/{junk}"), &[])
            .await?
            .status();
        assert_ne!(code, StatusCode::OK, "{junk}");
    }
    tokio::time::sleep(Duration::from_millis(800)).await;
    let sums = text(get(&app, "/install/SHA256SUMS", &[]).await?).await?;
    assert_eq!(sums.lines().count(), 2);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_directory_full_of_junk_is_not_walked_to_its_end() -> anyhow::Result<()> {
    let (app, dir) = app_tuned(&[], Duration::ZERO, Duration::from_secs(60)).await?;
    let packages = dir.join("packages");
    for i in 0..2000 {
        std::fs::write(packages.join(format!("junk-{i:04}")), b"")?;
    }
    // The package is in the directory too, among two thousand others. Whether it is among the first
    // 512 entries read is up to the file system, so the test asks only that this ends, quickly.
    std::fs::write(packages.join("flowgrid-linux-amd64.tar.gz"), b"x")?;
    let started = std::time::Instant::now();
    let _ = get(&app, "/install/manifest.json", &[]).await?;
    assert!(started.elapsed() < Duration::from_secs(5));
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
