//! The client against the fake Jenkins: what it sends, what it refuses, and what it does when
//! Jenkins misbehaves.

use super::client::{Client, Config, Error, Limits, Secret};
use super::migrate;
use std::time::Duration;

use crate::jenkins::fake_jenkins as fake;

use fake::{Fake, Fault};

const SENTINEL: &str = "tok-SENTINEL-4f9a1c-never-print";

fn config(fake: &Fake) -> Config {
    Config {
        url: fake.url.clone(),
        user: fake::USER.into(),
        token: Secret::new(fake.token()),
        ca_pem: None,
        allow_plain_http: true,
        limits: Limits {
            pause: Duration::ZERO,
            ..Limits::default()
        },
    }
}

async fn seeded() -> anyhow::Result<Fake> {
    let fake = fake::start_with(fake::USER, SENTINEL).await?;
    fake.with_golden_samples();
    Ok(fake)
}

#[tokio::test]
async fn a_whole_scan_uses_nothing_but_get_and_the_token_only_as_basic_auth() -> anyhow::Result<()>
{
    let fake = seeded().await?;
    let client = Client::new(config(&fake))?;
    let scan = migrate::scan(&client, |_| {}).await?;
    assert!(scan.jobs.len() >= 40, "{}", scan.jobs.len());
    assert!(scan.folders >= 2);
    assert_eq!(scan.version, "2.452.3");
    assert_eq!(scan.plugins.len(), 3);
    assert_eq!(scan.nodes.len(), 3);
    assert!(
        scan.nodes[1].labels.contains(&"docker".to_owned())
            && !scan.nodes[1].labels.contains(&"agent-linux-1".to_owned())
    );
    let methods = fake.methods();
    assert!(methods.len() > 40);
    assert!(methods.iter().all(|m| m == "GET"), "{methods:?}");
    // The token went out as Basic credentials and nowhere else: not in a path, not in a query.
    assert!(fake.paths().iter().all(|p| !p.contains(SENTINEL)));
    let expected = {
        use base64::Engine;
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("{}:{SENTINEL}", fake::USER))
        )
    };
    assert!(
        fake.data
            .lock()
            .unwrap()
            .auth
            .iter()
            .all(|a| *a == expected)
    );
    // Nothing the scan produced holds the token either.
    let all = format!(
        "{:?}",
        scan.jobs
            .iter()
            .map(|j| (&j.path, &j.analysis.findings, &j.analysis.facts))
            .collect::<Vec<_>>()
    );
    assert!(!all.contains(SENTINEL));
    Ok(())
}

#[tokio::test]
async fn bad_credentials_are_a_clear_refusal_that_does_not_echo_them() -> anyhow::Result<()> {
    let fake = seeded().await?;
    let mut bad = config(&fake);
    bad.token = Secret::new("not-the-token-0123");
    let client = Client::new(bad)?;
    let error = migrate::scan(&client, |_| {}).await.err().unwrap();
    assert_eq!(error, Error::Status(401));
    let text = format!("{error} {error:?}");
    assert!(
        !text.contains("not-the-token") && !text.contains(SENTINEL) && !text.contains(fake::USER)
    );
    // Only the one request: no retry loop.
    assert_eq!(fake.methods().len(), 1);
    Ok(())
}

#[tokio::test]
async fn plain_http_needs_the_acknowledgement_and_is_refused_before_any_request()
-> anyhow::Result<()> {
    let fake = seeded().await?;
    let mut plain = config(&fake);
    plain.allow_plain_http = false;
    assert!(matches!(Client::new(plain), Err(Error::Config(_))));
    assert!(fake.methods().is_empty());
    assert!(Client::new(config(&fake)).is_ok());
    Ok(())
}

#[tokio::test]
async fn a_redirect_to_another_host_is_never_followed() -> anyhow::Result<()> {
    let elsewhere = fake::start().await?;
    let fake = seeded().await?;
    fake.fault(
        "whoAmI",
        Fault::Redirect(format!("{}/whoAmI/api/json", elsewhere.url)),
    );
    let client = Client::new(config(&fake))?;
    assert_eq!(client.identity().await.err(), Some(Error::Redirected));
    assert!(
        elsewhere.methods().is_empty(),
        "the other host was contacted"
    );
    Ok(())
}

#[tokio::test]
async fn the_caps_hold() -> anyhow::Result<()> {
    // The size of one answer.
    let fake = seeded().await?;
    fake.fault("config.xml", Fault::Huge(6 * 1024 * 1024));
    let client = Client::new(config(&fake))?;
    assert_eq!(
        client.config_xml("freestyle_basic").await.err(),
        Some(Error::TooLarge)
    );
    // Not even read into memory when it announces its size first: the same, through the body.
    fake.fault("api/json", Fault::Huge(6 * 1024 * 1024));
    assert_eq!(client.discover().await.err(), Some(Error::TooLarge));

    // The number of jobs, the depth of folders, the request budget.
    let fake = seeded().await?;
    let mut limited = config(&fake);
    limited.limits.jobs = 5;
    let found = Client::new(limited)?.discover().await?;
    assert_eq!(found.jobs.len(), 5);
    assert!(found.truncated.is_some());

    let fake = fake::start().await?;
    for path in ["a", "a/b", "a/b/c", "a/b/c/d"] {
        fake.add(path, "<com.cloudbees.hudson.plugins.folder.Folder/>");
    }
    fake.add("a/b/c/d/deep", "<project/>");
    fake.add("top", "<project/>");
    let mut shallow = config(&fake);
    shallow.limits.folder_depth = 2;
    let found = Client::new(shallow)?.discover().await?;
    assert_eq!(
        found
            .jobs
            .iter()
            .map(|j| j.path.as_str())
            .collect::<Vec<_>>(),
        vec!["top"]
    );
    assert!(found.truncated.is_some());
    let found = Client::new(config(&fake))?.discover().await?;
    assert!(found.jobs.iter().any(|j| j.path == "a/b/c/d/deep"));

    // A Jenkins with more folders than the limit is not followed into all of them: each one is a
    // request, a place in the queue and a path in memory, and its answer was written by its owner.
    let fake = fake::start().await?;
    for i in 0..40 {
        fake.add(
            &format!("f{i}"),
            "<com.cloudbees.hudson.plugins.folder.Folder/>",
        );
    }
    let mut many = config(&fake);
    many.limits.folders = 8;
    let found = Client::new(many)?.discover().await?;
    assert_eq!(found.folders.len(), 8);
    assert!(found.truncated.is_some());

    let fake = seeded().await?;
    let mut tight = config(&fake);
    tight.limits.requests = 4;
    let scan = migrate::scan(&Client::new(tight)?, |_| {}).await;
    // The listing needs more than four requests: it stops with a clear reason.
    assert_eq!(scan.err(), Some(Error::Budget));
    assert!(fake.methods().len() <= 4);
    Ok(())
}

#[tokio::test]
async fn slow_broken_and_hostile_answers_are_errors_not_hangs() -> anyhow::Result<()> {
    let fake = seeded().await?;
    let mut quick = config(&fake);
    quick.limits.request_timeout = Duration::from_millis(300);
    fake.fault("whoAmI", Fault::Delay(Duration::from_secs(3)));
    let started = std::time::Instant::now();
    assert_eq!(
        Client::new(quick)?.identity().await.err(),
        Some(Error::Timeout)
    );
    assert!(started.elapsed() < Duration::from_secs(2));

    for (fault, expected) in [
        (Fault::Status(403), Error::Status(403)),
        (Fault::Status(500), Error::Status(500)),
        (Fault::Status(404), Error::Status(404)),
        (
            Fault::Body(b"{ not json".to_vec()),
            Error::Format("not JSON"),
        ),
        (
            Fault::Body(b"[1,2,3]".to_vec()),
            Error::Format("no job list"),
        ),
        (
            Fault::Body(format!("{}1{}", "[".repeat(500), "]".repeat(500)).into_bytes()),
            Error::Format("not JSON"),
        ),
    ] {
        let fake = seeded().await?;
        fake.fault("api/json", fault);
        let client = Client::new(config(&fake))?;
        assert_eq!(client.discover().await.err(), Some(expected));
    }

    // Names that would walk out of the path, or break a URL, are not requested.
    let fake = seeded().await?;
    let listing = serde_json::json!({"jobs": [
        {"name": "../../etc/passwd", "_class": "x"}, {"name": "a/b", "_class": "x"}, {"name": "", "_class": "x"},
        {"name": "new\nline", "_class": "x"}, {"name": "x".repeat(300), "_class": "x"}, {"name": "..", "_class": "x"},
        {"name": "fine job", "_class": "hudson.model.FreeStyleProject"}
    ]});
    fake.fault("/api/json", Fault::Body(listing.to_string().into_bytes()));
    let found = Client::new(config(&fake))?.discover().await?;
    assert_eq!(
        found
            .jobs
            .iter()
            .map(|j| j.path.as_str())
            .collect::<Vec<_>>(),
        vec!["fine job"]
    );

    // A folder that cannot be read is skipped, the root must be readable.
    let fake = fake::start().await?;
    fake.add("secret", "<com.cloudbees.hudson.plugins.folder.Folder/>");
    fake.add("open", "<project/>");
    fake.fault("/job/secret/", Fault::Status(403));
    let found = Client::new(config(&fake))?.discover().await?;
    assert_eq!(found.jobs.len(), 1);
    // Its jobs were not listed, which must not read as "deleted".
    assert!(found.truncated.is_some());
    Ok(())
}

#[tokio::test]
async fn one_unreadable_job_does_not_stop_the_scan() -> anyhow::Result<()> {
    let fake = seeded().await?;
    fake.fault("freestyle_basic/config.xml", Fault::Status(500));
    let scan = migrate::scan(&Client::new(config(&fake))?, |_| {}).await?;
    let job = scan
        .jobs
        .iter()
        .find(|j| j.path.ends_with("freestyle_basic"))
        .unwrap();
    assert_eq!(job.analysis.class(), super::findings::Class::Manual);
    assert_eq!(job.analysis.findings[0].name(), "config_unreadable");
    assert!(scan.jobs.len() > 30);
    Ok(())
}

#[tokio::test]
async fn plugin_and_node_lists_that_are_forbidden_are_only_noted() -> anyhow::Result<()> {
    let fake = seeded().await?;
    fake.data.lock().unwrap().forbid = vec!["plugins", "nodes"];
    let scan = migrate::scan(&Client::new(config(&fake))?, |_| {}).await?;
    assert!(scan.plugins.is_empty() && scan.nodes.is_empty());
    assert_eq!(scan.notes.len(), 2);
    Ok(())
}

fn authority() -> anyhow::Result<(String, rcgen::Issuer<'static, rcgen::KeyPair>, String)> {
    let ca_key = rcgen::KeyPair::generate()?;
    let mut params = rcgen::CertificateParams::new(Vec::new())?;
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "jenkins test CA");
    let ca = params.self_signed(&ca_key)?;
    let pem = ca.pem();
    Ok((pem.clone(), rcgen::Issuer::new(params, ca_key), pem))
}

#[tokio::test]
async fn https_needs_a_trusted_ca_and_a_private_one_can_be_pasted() -> anyhow::Result<()> {
    let (ca_pem, issuer, _) = authority()?;
    let key = rcgen::KeyPair::generate()?;
    let cert =
        rcgen::CertificateParams::new(vec!["127.0.0.1".to_owned()])?.signed_by(&key, &issuer)?;
    let fake = fake::start_tls(fake::USER, SENTINEL, &cert.pem(), &key.serialize_pem()).await?;
    fake.with_golden_samples();
    let mut secure = config(&fake);
    secure.allow_plain_http = false;
    // Without the CA: refused, and said so. There is no switch that skips the check.
    let error = Client::new(Config {
        ca_pem: None,
        ..clone(&secure)
    })?
    .identity()
    .await
    .err();
    assert_eq!(error, Some(Error::Certificate), "{error:?}");
    // With it: works.
    let client = Client::new(Config {
        ca_pem: Some(ca_pem),
        ..clone(&secure)
    })?;
    assert_eq!(client.identity().await?.name, fake::USER);
    // Not a certificate.
    let junk = Config {
        ca_pem: Some("-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n".into()),
        ..clone(&secure)
    };
    assert!(matches!(Client::new(junk), Err(Error::Config(_))));
    let other = Config {
        ca_pem: Some("hello".into()),
        ..clone(&secure)
    };
    assert!(matches!(Client::new(other), Err(Error::Config(_))));
    Ok(())
}

fn clone(c: &Config) -> Config {
    Config {
        url: c.url.clone(),
        user: c.user.clone(),
        token: c.token.clone(),
        ca_pem: c.ca_pem.clone(),
        allow_plain_http: c.allow_plain_http,
        limits: c.limits.clone(),
    }
}
