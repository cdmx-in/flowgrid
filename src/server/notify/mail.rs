//! Email: the message, and the send over SMTP.
//!
//! The HTML is a 600 px table layout with every style inline, so that Outlook and Gmail draw it.
//! Two `<style>` blocks add only what inline style cannot say: the narrow-screen stacking, in
//! one of its own so that a client that drops the other keeps it, and the dark colours
//! (`prefers-color-scheme`). No image, no link tracking, no script. Colours are
//! those of `web/src/style.css`, light theme by default and the dark theme in dark mode.
//!
//! Every value that comes from a repository is escaped when it is put in. Headers are written
//! by `mail-builder`, which encodes them, and the addresses are checked before they get there.

use super::{Config, Event, Failure, Outcome, Secret, Tls, clean};
use crate::server::Inner;
use lettre::address::Envelope;
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Certificate, Tls as SmtpTls, TlsParameters};
use lettre::transport::smtp::extension::ClientId;
use lettre::{Address, AsyncSmtpTransport, AsyncTransport, Tokio1Executor};
use mail_builder::MessageBuilder;
use std::net::IpAddr;

/// A message larger than this is not sent. A real one is about 9 KB.
const MAX_BYTES: usize = 96 * 1024;

const SANS: &str = "'IBM Plex Sans','Segoe UI',-apple-system,BlinkMacSystemFont,Roboto,'Helvetica Neue',Arial,sans-serif";
const MONO: &str = "ui-monospace,SFMono-Regular,Menlo,Consolas,'Liberation Mono',monospace";

/// An address that may be a recipient or the sender. Letters, digits and the usual few signs:
/// nothing that is a quote, a space, a comma, an angle bracket or a line break.
pub fn address(text: &str) -> Option<Address> {
    let (user, domain) = text.split_once('@')?;
    let ok = text.len() <= 254
        && !user.is_empty()
        && user.len() <= 64
        && user
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._%+-'".contains(&b))
        && domain.contains('.')
        && !domain.starts_with(['.', '-'])
        && !domain.ends_with(['.', '-'])
        && !domain.contains("..")
        && domain
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    if !ok {
        return None;
    }
    text.parse().ok()
}

/// `::ffff:169.254.169.254` is the metadata address written another way: look at the IPv4
/// address inside.
fn canonical(ip: IpAddr) -> IpAddr {
    ip.to_canonical()
}

/// A host name or IP for the mail server. Not an address that is never right, such as the
/// cloud metadata service, however it is written. Names are not resolved here, so a name that
/// points there is not caught: the channel is an admin's to make. A name has to end in a label
/// that starts with a letter, so `0x7f.1` and its like, which a resolver reads as an address,
/// are not names.
pub fn host_ok(host: &str) -> bool {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return !(canonical(ip).is_unspecified()
            || canonical(ip).is_multicast()
            || match canonical(ip) {
                IpAddr::V4(v4) => v4.is_link_local() || v4.is_broadcast(),
                IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) == 0xfe80,
            });
    }
    !host.is_empty()
        && host.len() <= 253
        && host
            .rsplit('.')
            .next()
            .is_some_and(|last| last.starts_with(|c: char| c.is_ascii_alphabetic()))
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        && !host.eq_ignore_ascii_case("metadata.google.internal")
}

/// The only host that may be reached without TLS.
pub fn is_loopback(host: &str) -> bool {
    crate::net::is_loopback_host(host)
}

/// A pasted certificate authority: nothing, or one to five certificates and no key. It is
/// public, so it is kept and shown as it is.
pub fn ca_ok(pem: &str) -> bool {
    if pem.is_empty() {
        return true;
    }
    let certificates = pem.matches("-----BEGIN CERTIFICATE-----").count();
    pem.len() <= 16 * 1024
        && (1..=5).contains(&certificates)
        && !pem.contains("PRIVATE KEY")
        && Certificate::from_pem(pem.as_bytes()).is_ok()
}

fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

pub struct Rendered {
    pub subject: String,
    pub html: String,
    pub text: String,
}

/// The colours of the status band in the light theme.
struct Look {
    class: &'static str,
    light_bg: &'static str,
    light_fg: &'static str,
}

fn look(outcome: Outcome) -> Look {
    // The dark colours of each are in the style block.
    let (class, light_bg) = match outcome {
        Outcome::Success => ("s-success", "#146c43"),
        Outcome::Failure => ("s-failure", "#b4232a"),
        Outcome::Lost => ("s-lost", "#b4232a"),
        Outcome::TimedOut => ("s-timed_out", "#1b5fa8"),
        Outcome::Cancelled => ("s-cancelled", "#5c5f6a"),
    };
    Look {
        class,
        light_bg,
        light_fg: "#ffffff",
    }
}

fn blurb(event: &Event) -> &'static str {
    if event.sample {
        return "This is a test message from MillGate. The settings work.";
    }
    match event.outcome {
        Outcome::Success if event.recovered => "The first success after a failure.",
        Outcome::Success => "Every step passed.",
        Outcome::Failure => "A step failed. The run stopped there.",
        Outcome::Cancelled => "The run was stopped on request.",
        Outcome::TimedOut => "The run or one of its steps ran out of time.",
        Outcome::Lost => "The runner stopped responding, so the result is not known.",
    }
}

fn subject(event: &Event) -> String {
    clean(
        &format!(
            "{}[MillGate] {}: run {} {}",
            if event.sample { "Test: " } else { "" },
            clean(&event.project, 60),
            event.number,
            event.outcome.verb()
        ),
        120,
    )
}

/// The details, as label and value, in the order of the table.
fn details(event: &Event) -> Vec<(&'static str, String, Option<String>)> {
    let mut rows = vec![("Project", clean(&event.project, 80), None)];
    let (label, place) = event.place();
    rows.push((label, clean(&place, 100), None));
    if !event.sha.is_empty() {
        let short: String = event.sha.chars().take(7).collect();
        let subject = clean(&event.subject, 140);
        rows.push((
            "Commit",
            clean(&short, 12),
            (!subject.is_empty()).then_some(subject),
        ));
    }
    if let Some(duration) = event.duration() {
        rows.push(("Duration", duration, None));
    }
    if !event.runner.is_empty() {
        rows.push(("Runner", clean(&event.runner, 64), None));
    }
    if !event.step.is_empty() {
        let exit = event.step_exit.map(|c| format!("Exit code {c}"));
        rows.push((event.step_label(), clean(&event.step, 80), exit));
    }
    rows
}

pub fn render(event: &Event, link: Option<&str>) -> Rendered {
    let subject = subject(event);
    let title = format!("Run {} {}", event.number, event.outcome.verb());
    let look = look(event.outcome);
    let project = clean(&event.project, 80);
    let blurb = blurb(event);
    // The preview line, then enough empty space that the body does not run into it.
    let pre = clean(
        &format!(
            "{project} \u{00B7} {title}{}",
            if event.subject.is_empty() {
                String::new()
            } else {
                format!(" \u{00B7} {}", clean(&event.subject, 70))
            }
        ),
        110,
    );
    let filler = "&#847;&zwnj;&nbsp;".repeat(40);

    let mut rows = String::new();
    for (label, value, below) in details(event) {
        let value_html = if label == "Commit" {
            format!(
                "<span style=\"font-family:{MONO};font-size:13px;\">{}</span>",
                esc(&value)
            )
        } else {
            esc(&value)
        };
        let below_html = below.map_or_else(String::new, |b| {
            format!(
                "<br><span class=\"quiet\" style=\"font-size:13px;color:#5c5f6a;\">{}</span>",
                esc(&b)
            )
        });
        rows.push_str(&format!(
            "<tr>\
<td class=\"label quiet rule\" valign=\"top\" style=\"width:120px;padding:11px 12px 11px 0;border-top:1px solid #e4e1d5;font-size:13px;line-height:20px;color:#5c5f6a;\">{}</td>\
<td class=\"value ink rule\" valign=\"top\" style=\"padding:11px 0;border-top:1px solid #e4e1d5;font-size:14px;line-height:20px;color:#23242a;overflow-wrap:anywhere;word-break:break-word;\">{value_html}{below_html}</td>\
</tr>",
            esc(label)
        ));
    }

    let button = link.map_or_else(String::new, |url| {
        let href = esc(url);
        format!(
            "<tr><td class=\"pad\" style=\"padding:4px 32px 24px 32px;\">\
<!--[if mso]><v:roundrect xmlns:v=\"urn:schemas-microsoft-com:vml\" xmlns:w=\"urn:schemas-microsoft-com:office:word\" href=\"{href}\" style=\"height:44px;v-text-anchor:middle;width:150px;\" arcsize=\"18%\" stroke=\"f\" fillcolor=\"#8a5a00\"><w:anchorlock/><center style=\"color:#ffffff;font-family:Arial,sans-serif;font-size:15px;font-weight:bold;\">Open run</center></v:roundrect><![endif]-->\
<!--[if !mso]><!-->\
<table role=\"presentation\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\"><tr><td class=\"btn\" align=\"center\" bgcolor=\"#8a5a00\" style=\"border-radius:8px;background-color:#8a5a00;\">\
<a class=\"btn\" href=\"{href}\" target=\"_blank\" style=\"display:inline-block;padding:12px 28px;border:1px solid #8a5a00;border-radius:8px;background-color:#8a5a00;color:#ffffff;font-family:{SANS};font-size:15px;line-height:20px;font-weight:600;text-decoration:none;\">Open run</a>\
</td></tr></table>\
<!--<![endif]-->\
</td></tr>"
        )
    });

    let html = format!(
        r##"<!doctype html>
<html lang="en" xmlns="http://www.w3.org/1999/xhtml" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta http-equiv="X-UA-Compatible" content="IE=edge">
<meta name="x-apple-disable-message-reformatting">
<meta name="format-detection" content="telephone=no,address=no,email=no,date=no,url=no">
<meta name="color-scheme" content="light dark">
<meta name="supported-color-schemes" content="light dark">
<title>{subject_html}</title>
<!--[if mso]><noscript><xml><o:OfficeDocumentSettings><o:PixelsPerInch>96</o:PixelsPerInch></o:OfficeDocumentSettings></xml></noscript><![endif]-->
<style>
@media only screen and (max-width:620px){{
.outer{{padding:12px 8px!important}}
.box{{width:100%!important;max-width:100%!important}}
.pad{{padding-left:20px!important;padding-right:20px!important}}
.label{{display:block!important;width:auto!important;padding:11px 0 0 0!important;border-top:1px solid #e4e1d5!important}}
.value{{display:block!important;padding:2px 0 11px 0!important;border-top:0!important}}
}}
</style>
<style>
:root{{color-scheme:light dark;supported-color-schemes:light dark}}
body{{margin:0;padding:0;width:100%!important;-webkit-text-size-adjust:100%;-ms-text-size-adjust:100%}}
table,td{{mso-table-lspace:0;mso-table-rspace:0}}
@media (prefers-color-scheme:dark){{
body,.page,.outer{{background-color:#08090b!important}}
.box{{background-color:#101116!important;border-color:#2c2f3a!important}}
.ink{{color:#e6e7ee!important}}
.quiet{{color:#a2a5b2!important}}
.rule{{border-color:#2c2f3a!important}}
.s-success{{background-color:#0f2a1d!important;color:#5fe39c!important}}
.s-failure,.s-lost{{background-color:#3a1517!important;color:#ff8a8a!important}}
.s-timed_out{{background-color:#10243a!important;color:#6cb6ff!important}}
.s-cancelled{{background-color:#22242c!important;color:#b9bcc8!important}}
.btn{{background-color:#f5b34a!important;border-color:#f5b34a!important;color:#05060a!important}}
.mark{{background-color:#f5b34a!important}}
}}
[data-ogsc] .ink{{color:#e6e7ee!important}}
[data-ogsc] .quiet{{color:#a2a5b2!important}}
[data-ogsb] .box{{background-color:#101116!important}}
[data-ogsb] .page,[data-ogsb] .outer{{background-color:#08090b!important}}
</style>
</head>
<body class="page" style="margin:0;padding:0;background-color:#f5f4ee;">
<div style="display:none;max-height:0;overflow:hidden;mso-hide:all;font-size:1px;line-height:1px;opacity:0;color:#f5f4ee;">{pre_html}{filler}</div>
<table role="presentation" class="page" width="100%" cellpadding="0" cellspacing="0" border="0" style="background-color:#f5f4ee;"><tr><td class="outer" align="center" style="padding:28px 12px;">
<!--[if mso]><table role="presentation" width="600" align="center" cellpadding="0" cellspacing="0" border="0"><tr><td><![endif]-->
<table role="presentation" class="box" width="600" cellpadding="0" cellspacing="0" border="0" style="width:600px;max-width:600px;background-color:#fdfcf8;border:1px solid #dcd9cd;border-radius:10px;overflow:hidden;font-family:{SANS};">
<tr><td class="pad ink" style="padding:22px 32px 18px 32px;font-family:{SANS};font-size:15px;line-height:20px;font-weight:600;color:#23242a;"><span class="mark" style="display:inline-block;width:10px;height:10px;background-color:#8a5a00;border-radius:3px;">&nbsp;</span>&nbsp; MillGate</td></tr>
<tr><td class="pad {class}" style="padding:14px 32px;background-color:{light_bg};color:{light_fg};font-family:{SANS};font-size:16px;line-height:22px;font-weight:700;"><span aria-hidden="true">{glyph}</span> {word}</td></tr>
<tr><td class="pad" style="padding:26px 32px 6px 32px;">
<h1 class="ink" style="margin:0;font-family:{SANS};font-size:22px;line-height:28px;font-weight:700;color:#0c0d10;">{title_html}</h1>
<p class="quiet" style="margin:6px 0 0 0;font-family:{SANS};font-size:15px;line-height:22px;color:#5c5f6a;overflow-wrap:anywhere;">{project_html}</p>
<p class="ink" style="margin:12px 0 22px 0;font-family:{SANS};font-size:15px;line-height:22px;color:#23242a;">{blurb_html}</p>
</td></tr>
{button}
<tr><td class="pad" style="padding:0 32px 10px 32px;">
<table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0" style="font-family:{SANS};">{rows}</table>
</td></tr>
<tr><td class="pad quiet" style="padding:18px 32px 26px 32px;font-family:{SANS};font-size:12px;line-height:18px;color:#5c5f6a;">Sent by MillGate. A maintainer or an admin chooses who gets these messages, in the project&#39;s notification settings.</td></tr>
</table>
<!--[if mso]></td></tr></table><![endif]-->
</td></tr></table>
</body>
</html>
"##,
        subject_html = esc(&subject),
        pre_html = esc(&pre),
        class = look.class,
        light_bg = look.light_bg,
        light_fg = look.light_fg,
        glyph = event.outcome.glyph(),
        word = event.outcome.word(),
        title_html = esc(&title),
        project_html = esc(&project),
        blurb_html = esc(blurb),
    );

    let mut text = format!(
        "{} {}\n{}\n\n{blurb}\n\n",
        event.outcome.glyph(),
        event.outcome.word(),
        title
    );
    for (label, value, below) in details(event) {
        text.push_str(&format!("{label}: {value}\n"));
        if let Some(below) = below {
            text.push_str(&format!("  {below}\n"));
        }
    }
    if let Some(url) = link {
        text.push_str(&format!("\nOpen run: {url}\n"));
    }
    text.push_str("\n--\nSent by MillGate. A maintainer or an admin chooses who gets these messages, in the project's notification settings.\n");

    Rendered {
        subject,
        html,
        text,
    }
}

/// The whole message and who it goes to. `mail-builder` writes and encodes the headers: nothing
/// is joined by hand.
pub fn message(
    config: &Config,
    channel: i64,
    event: &Event,
    link: Option<&str>,
) -> Result<(Envelope, Vec<u8>), Failure> {
    let Config::Email {
        from, reply_to, to, ..
    } = config
    else {
        return Err(Failure::refused("not an email channel"));
    };
    let unusable = || Failure::refused("the sender or a recipient is not a usable address");
    let sender = address(from).ok_or_else(unusable)?;
    let recipients: Vec<Address> = to
        .iter()
        .map(|a| address(a).ok_or_else(unusable))
        .collect::<Result<_, _>>()?;
    if recipients.is_empty() {
        return Err(unusable());
    }
    let rendered = render(event, link);
    let id = if event.sample {
        // Every test is a message of its own: a receiver drops a second one with the same ID.
        let random = crate::server::auth::random_token("t")
            .map_err(|_| Failure::refused("no randomness for a message ID"))?;
        format!("millgate-test-{channel}-{random}@{}", sender.domain())
    } else {
        format!("millgate-{}-{channel}@{}", event.run_id, sender.domain())
    };
    let mut builder = MessageBuilder::new()
        .from(("MillGate", from.as_str()))
        .to(to.iter().map(String::as_str).collect::<Vec<_>>())
        .subject(rendered.subject)
        .message_id(id)
        .text_body(rendered.text)
        .html_body(rendered.html);
    if !reply_to.is_empty() {
        builder = builder.reply_to(address(reply_to).ok_or_else(unusable)?.to_string());
    }
    let bytes = builder
        .write_to_vec()
        .map_err(|_| Failure::refused("the message could not be written"))?;
    if bytes.len() > MAX_BYTES {
        return Err(Failure::refused("the message is larger than the limit"));
    }
    let envelope = Envelope::new(Some(sender), recipients).map_err(|_| unusable())?;
    Ok((envelope, bytes))
}

pub async fn send(
    app: &Inner,
    config: &Config,
    password: &Secret,
    channel: i64,
    event: &Event,
    link: Option<String>,
) -> Result<(), Failure> {
    let Config::Email {
        host,
        port,
        tls,
        username,
        ca_pem,
        ..
    } = config
    else {
        return Err(Failure::refused("not an email channel"));
    };
    let (envelope, bytes) = message(config, channel, event, link.as_deref())?;
    if !host_ok(host) || (*tls == Tls::None && !is_loopback(host)) {
        return Err(Failure::refused(
            "the mail host is not allowed: use TLS, or a relay on this host",
        ));
    }
    let timeout = app.notify.tuning().timeout;
    // The system's trusted roots, and the certificate authority pasted for this channel.
    let parameters = || -> Result<TlsParameters, Failure> {
        let mut builder = TlsParameters::builder(host.clone());
        if !ca_pem.is_empty() {
            let ca = Certificate::from_pem(ca_pem.as_bytes())
                .map_err(|_| Failure::refused("the pasted certificate cannot be read"))?;
            builder = builder.add_root_certificate(ca);
        }
        builder
            .build_rustls()
            .map_err(|_| Failure::refused("the mail host is not a valid name"))
    };
    let builder = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host.as_str());
    let builder = match tls {
        Tls::Implicit => builder.tls(SmtpTls::Wrapper(parameters()?)),
        Tls::Starttls => builder.tls(SmtpTls::Required(parameters()?)),
        Tls::None => builder,
    };
    let builder = builder
        .port(*port)
        .credentials(Credentials::new(
            username.clone(),
            password.expose().to_owned(),
        ))
        .timeout(Some(timeout))
        .hello_name(ClientId::Domain(helo(app)));
    let transport = builder.build();
    // A hard limit for the whole conversation, whatever the server does between commands.
    match tokio::time::timeout(timeout * 4, transport.send_raw(&envelope, &bytes)).await {
        Err(_) => Err(Failure::retry("the mail server did not answer in time")),
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) => Err(refusal(&e)),
    }
}

fn helo(app: &Inner) -> String {
    app.external_url
        .as_deref()
        .and_then(|u| reqwest::Url::parse(u).ok())
        .and_then(|u| u.domain().map(str::to_owned))
        .unwrap_or_else(|| "localhost".to_owned())
}

/// rustls reports a certificate it does not trust, or a server that does not speak TLS, as an
/// I/O error of kind `InvalidData` somewhere below lettre's own.
fn failed_handshake(e: &(dyn std::error::Error + 'static)) -> bool {
    let mut at = Some(e);
    while let Some(error) = at {
        if error
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::InvalidData)
        {
            return true;
        }
        at = error.source();
    }
    false
}

/// What the server said is not shown, only that and how it refused, with its three-digit code.
fn refusal(e: &lettre::transport::smtp::Error) -> Failure {
    let code = e.status().map(|c| c.to_string());
    let code = code.as_deref().unwrap_or("no code");
    if e.is_timeout() {
        Failure::retry("the mail server did not answer in time")
    } else if e.is_tls() || failed_handshake(e) {
        Failure::refused(
            "the secure connection to the mail server failed: check the host, the port, the encryption setting and that its certificate is trusted by this server",
        )
    } else if e.is_client() {
        // Raised on this side, before anything is sent: such as a server that offers no STARTTLS.
        Failure::refused(
            "the mail server does not offer what these settings need: check the encryption setting",
        )
    } else if matches!(code, "530" | "534" | "535" | "454") {
        Failure::refused(format!(
            "the mail server refused the username or password ({code})"
        ))
    } else if e.is_permanent() {
        Failure::refused(format!("the mail server refused the message ({code})"))
    } else if e.is_transient() {
        Failure::retry(format!("the mail server asked to try again later ({code})"))
    } else {
        Failure::retry("could not reach the mail server")
    }
}
