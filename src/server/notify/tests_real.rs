//! Against a real mail server. Ignored: it needs one, and it sends mail to it.
//! `tests/mail/run.sh` starts a throwaway Postfix, runs this and reads the mailbox.

use super::*;
use crate::server::tests::test_app;

#[tokio::test]
#[ignore = "needs a real mail server: tests/mail/run.sh"]
async fn real_mail() -> anyhow::Result<()> {
    let var = |name: &str| {
        std::env::var(name).map_err(|_| anyhow::anyhow!("set {name}: see tests/mail/run.sh"))
    };
    let ca = std::fs::read_to_string(var("FLOWGRID_REAL_SMTP_CA")?)?;
    let starttls: u16 = var("FLOWGRID_REAL_SMTP_STARTTLS")?.parse()?;
    let implicit: u16 = var("FLOWGRID_REAL_SMTP_TLS")?.parse()?;
    let password = Secret::new(var("FLOWGRID_REAL_SMTP_PASSWORD")?);
    let (app, _dir) = test_app().await?;

    let config = |tls: Tls, port: u16, ca_pem: &str| Config::Email {
        host: "localhost".into(),
        port,
        tls,
        username: "flowgrid".into(),
        from: "ci@flowgrid.test".into(),
        reply_to: String::new(),
        to: vec!["dev@flowgrid.test".into()],
        ca_pem: ca_pem.to_owned(),
    };
    let event = Event {
        sample: true,
        run_id: 42,
        number: 17,
        outcome: Outcome::Success,
        recovered: false,
        project: "billing-api".into(),
        kind: "branch".into(),
        reference: "main".into(),
        branch: "main".into(),
        sha: "3f9c2ab81d".into(),
        subject: "Fix rounding in invoice totals".into(),
        duration_secs: Some(192),
        runner: "runner-eu-1".into(),
        step: String::new(),
        step_exit: None,
    };
    let send = async |config: Config, password: &Secret, channel: i64| {
        mail::send(&app, &config, password, channel, &event, None).await
    };

    // The channel number ends up in the Message-ID, which is what the script looks for.
    for (tls, port, channel) in [(Tls::Starttls, starttls, 1), (Tls::Implicit, implicit, 2)] {
        if let Err(e) = send(config(tls, port, &ca), &password, channel).await {
            anyhow::bail!("channel {channel}: {}", e.why);
        }
    }

    // A wrong password, and a certificate nothing here trusts: refused for good, not retried.
    let wrong = Secret::new("not-the-password".into());
    let refused = send(config(Tls::Starttls, starttls, &ca), &wrong, 3)
        .await
        .err()
        .ok_or_else(|| anyhow::anyhow!("a wrong password was accepted"))?;
    anyhow::ensure!(!refused.retry, "{}", refused.why);
    for (tls, port) in [(Tls::Starttls, starttls), (Tls::Implicit, implicit)] {
        let refused = send(config(tls, port, ""), &password, 4)
            .await
            .err()
            .ok_or_else(|| anyhow::anyhow!("an untrusted certificate was accepted"))?;
        anyhow::ensure!(
            !refused.retry && refused.why.contains("secure connection"),
            "{}",
            refused.why
        );
    }
    Ok(())
}
