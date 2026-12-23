//! Google Chat: which webhook addresses are accepted, the Cards v2 message, and the post.
//!
//! Field names follow Google's Cards reference (read 2026-12-22): `cardsV2[].card.header`,
//! `sections[].widgets[]` with `decoratedText` and `buttonList`, `knownIcon`, `openLink`.

use super::{Event, Failure, Outcome, clean};
use crate::server::Inner;
use reqwest::{StatusCode, Url};
use serde_json::{Value, json};

/// The only host a webhook may name. Nothing else can be reached through this feature.
pub const HOST: &str = "chat.googleapis.com";
const MAX_URL: usize = 512;
/// Chat refuses a card over 32 KB.
const MAX_BYTES: usize = 32_000;

/// The one shape of address Chat hands out: `https://chat.googleapis.com/v1/spaces/ID/messages
/// ?key=KEY&token=TOKEN`. The host is compared after parsing, so `...@evil.example`, a trailing
/// dot, a lookalike or another port are all different hosts. The result is what is sent to.
pub fn parse_webhook(text: &str) -> Option<Url> {
    if text.len() > MAX_URL || !text.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    let url = Url::parse(text).ok()?;
    let segments: Vec<&str> = url.path_segments()?.collect();
    let space_ok = |s: &&str| {
        !s.is_empty()
            && s.len() <= 64
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    let pairs: Vec<_> = url.query_pairs().collect();
    let has = |name: &str| pairs.iter().any(|(k, v)| k == name && !v.is_empty());
    let ok = url.scheme() == "https"
        && url.host_str() == Some(HOST)
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.fragment().is_none()
        && matches!(segments.as_slice(), ["v1", "spaces", space, "messages"] if space_ok(space))
        && pairs.len() == 2
        && has("key")
        && has("token");
    ok.then_some(url)
}

/// The last four characters of the token: enough to tell two webhooks apart.
pub fn hint(url: &Url) -> String {
    let token = url
        .query_pairs()
        .find(|(k, _)| k == "token")
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default();
    if token.chars().count() < 12 {
        return String::new();
    }
    let tail: Vec<char> = token.chars().rev().take(4).collect();
    format!("\u{2026}{}", tail.into_iter().rev().collect::<String>())
}

/// For a plain `fallbackText` and the card header, where Chat reads `<users/all>` as a mention
/// of everyone and `<https://x|y>` as a link: brackets become look-alikes.
fn safe(text: &str, max: usize) -> String {
    clean(text, max)
        .replace('<', "\u{2039}")
        .replace('>', "\u{203A}")
}

/// For the card text that Chat reads as HTML (`text` and `bottomLabel` of a decorated text):
/// `&`, `<` and `>` are escaped, so that a name like `&lt;b&gt;` shows as typed and not as a
/// tag. Cut first, so that the escapes are never cut in two.
fn html(text: &str, max: usize) -> String {
    clean(text, max)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn colour(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Success => "#1e8e3e",
        Outcome::Failure | Outcome::Lost => "#d93025",
        Outcome::TimedOut => "#1a73e8",
        Outcome::Cancelled => "#80868b",
    }
}

fn note(event: &Event) -> &'static str {
    if event.sample {
        return "This is a test message from Flowgrid.";
    }
    match event.outcome {
        Outcome::Success if event.recovered => "The first success after a failure.",
        Outcome::Success => "Every step passed.",
        Outcome::Failure => "A step failed.",
        Outcome::Cancelled => "Stopped on request.",
        Outcome::TimedOut => "The run or a step ran out of time.",
        Outcome::Lost => "The runner stopped responding.",
    }
}

fn row(label: &str, text: &str, icon: &str, below: Option<&str>) -> Value {
    let mut widget = json!({
        "topLabel": label,
        "text": text,
        "wrapText": true,
        "startIcon": { "knownIcon": icon },
    });
    if let Some(below) = below {
        widget["bottomLabel"] = json!(below);
    }
    json!({ "decoratedText": widget })
}

/// The message: a plain fallback, and a card with a header, a status, the details and a button.
pub fn payload(event: &Event, link: Option<&str>) -> Value {
    let outcome = event.outcome;
    let project = safe(&event.project, 60);
    let fallback = format!(
        "{}Flowgrid: run {} of {} {}.",
        if event.sample { "Test. " } else { "" },
        event.number,
        project,
        outcome.verb()
    );
    let subtitle = if event.sample {
        format!("Test notification \u{00B7} {project}")
    } else {
        project.clone()
    };
    let mut details = vec![row("Project", &html(&event.project, 60), "BOOKMARK", None)];
    let (label, place) = event.place();
    details.push(row(label, &html(&place, 100), "MAP_PIN", None));
    if !event.sha.is_empty() {
        let subject = html(&event.subject, 120);
        let below = (!subject.is_empty()).then_some(subject);
        let short: String = event.sha.chars().take(7).collect();
        details.push(row(
            "Commit",
            &html(&short, 12),
            "DESCRIPTION",
            below.as_deref(),
        ));
    }
    if let Some(duration) = event.duration() {
        details.push(row("Duration", &duration, "CLOCK", None));
    }
    if !event.runner.is_empty() {
        details.push(row("Runner", &html(&event.runner, 64), "TRAIN", None));
    }
    if !event.step.is_empty() {
        let exit = event.step_exit.map(|c| format!("Exit code {c}"));
        details.push(row(
            event.step_label(),
            &html(&event.step, 80),
            "TICKET",
            exit.as_deref(),
        ));
    }
    let status = json!({ "decoratedText": {
        "topLabel": "Status",
        "text": format!(
            "<b><font color=\"{}\">{} {}</font></b>",
            colour(outcome), outcome.glyph(), outcome.word()
        ),
        "wrapText": true,
        "bottomLabel": note(event),
    }});
    let mut sections = vec![
        json!({ "widgets": [status] }),
        json!({ "header": "Details", "widgets": details }),
    ];
    if let Some(link) = link {
        // The brand's dark amber. Chat turns the text of a coloured button to a contrasting
        // colour, which is white on this one.
        sections.push(json!({ "widgets": [{ "buttonList": { "buttons": [{
            "text": "Open run",
            "altText": format!("Opens run {} in Flowgrid", event.number),
            "color": { "red": 0.5412, "green": 0.3529, "blue": 0.0 },
            "onClick": { "openLink": { "url": link } },
        }]}}]}));
    }
    let id = if event.sample {
        "flowgrid-test".to_owned()
    } else {
        format!("flowgrid-run-{}", event.run_id)
    };
    json!({
        "fallbackText": fallback,
        "cardsV2": [{
            "cardId": id,
            "card": {
                "header": {
                    "title": format!("{} Run {} {}", outcome.glyph(), event.number, outcome.verb()),
                    "subtitle": subtitle,
                },
                "sections": sections,
            },
        }],
    })
}

/// Posts to the webhook and says why it did not work, if it did not. The answer's body is not
/// read, so that nothing Google sends can reach a user. No redirect is followed.
pub async fn post(app: &Inner, webhook: &str, payload: &Value) -> Result<(), Failure> {
    // Checked again here: a row changed in the database must not send anywhere else.
    let Some(mut url) = parse_webhook(webhook) else {
        return Err(Failure::refused(
            "the stored webhook address is not a Google Chat address",
        ));
    };
    if let Some(origin) = app.notify.chat_origin()
        && let Ok(origin) = Url::parse(&origin)
    {
        // Tests only: the fake endpoint takes the place of Google.
        let _ = url.set_scheme(origin.scheme());
        let _ = url.set_host(origin.host_str());
        let _ = url.set_port(origin.port());
    }
    let Ok(body) = serde_json::to_vec(payload) else {
        return Err(Failure::refused("the card could not be written"));
    };
    if body.len() > MAX_BYTES {
        return Err(Failure::refused("the card is larger than Chat accepts"));
    }
    let sent = app
        .notify
        .client()
        .post(url)
        .header("content-type", "application/json; charset=UTF-8")
        .timeout(app.notify.tuning().timeout)
        .body(body)
        .send()
        .await;
    match sent {
        Ok(response) => answer(response.status()),
        Err(e) if e.is_timeout() => Err(Failure::retry("Google Chat did not answer in time")),
        Err(e) if e.is_connect() => Err(Failure::retry("could not connect to Google Chat")),
        Err(e) if e.is_builder() => Err(Failure::refused("the request could not be made")),
        Err(_) => Err(Failure::retry("the request to Google Chat failed")),
    }
}

/// A timeout, the rate limit and a server error may pass. Any other answer will not.
fn answer(status: StatusCode) -> Result<(), Failure> {
    let code = status.as_u16();
    match code {
        200..=299 => Ok(()),
        429 => Err(Failure::retry(
            "Google Chat is limiting the rate of messages (429)",
        )),
        408 | 500..=599 => Err(Failure::retry(format!(
            "Google Chat could not take the message now ({code})"
        ))),
        300..=399 => Err(Failure::refused(format!(
            "Google Chat answered with a redirect ({code}), which is not followed"
        ))),
        // What Google answered to a made-up key, when this was tried (2026-12-22).
        400 => Err(Failure::refused(
            "Google Chat refused the request (400): check the webhook address, and if it is right, Flowgrid's message was not accepted",
        )),
        401 | 403 | 404 => Err(Failure::refused(format!(
            "Google Chat refused the webhook ({code}): it may have been deleted, or its key or token changed"
        ))),
        _ => Err(Failure::refused(format!(
            "Google Chat refused the message ({code})"
        ))),
    }
}
