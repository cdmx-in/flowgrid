//! WhatsApp: a template message through the WhatsApp Business Cloud API (Meta's Graph API).
//!
//! A message a business starts, outside the 24 hours after the person last wrote to it, may only
//! be an approved template. So a channel names a template, and Flowgrid fills in its body
//! parameters, always these four in this order (the admin registers a template with exactly
//! this text, `TEMPLATE_TEXT`, in Meta Business Manager):
//!
//! 1. the project name  2. the run number  3. what happened to the run, in words  4. the link
//!
//! The host is fixed (`graph.facebook.com`): the admin names no URL, so nothing else can be
//! reached through this feature. One request is made for each recipient, because the API takes one
//! `to`. A message that was sent to some recipients and failed for others is retried for the
//! others only (`notify_outbox_deliveries`), because Meta charges for each message.
//!
//! Nothing Meta answers is shown: of its error payload only `error.code` is read, and it is turned
//! into one of our own sentences. `error.message` is never read, since it can quote the number.
//! Phone numbers are personal data: they are not logged, and in a sentence they are masked.

use super::{Config, Event, Failure, Ledger, Secret, clean};
use crate::server::Inner;
use crate::server::auth::hash_token;
use crate::server::db;
use reqwest::Url;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use serde_json::{Value, json};
use std::collections::HashSet;

/// The only host this feature talks to.
pub const HOST: &str = "graph.facebook.com";
/// The Graph API version, the one place it is written. Meta supports a version for about two years
/// and answers a retired one with the oldest it still has: check Meta's changelog before raising it.
pub const GRAPH_VERSION: &str = "v23.0";
/// Most recipients of a channel: one request each.
pub const MAX_RECIPIENTS: usize = 20;
/// An answer is read up to this many bytes, to find its error code.
const MAX_ANSWER: usize = 16 * 1024;
/// The language a template is registered in, unless the admin says another.
pub const DEFAULT_LANGUAGE: &str = "en_US";

/// What each body parameter is, in order: `{{1}}` to `{{4}}`.
pub const PARAMETERS: [&str; 4] = [
    "project name",
    "run number",
    "what happened to the run, in words",
    "link to the run",
];

/// The body to register in Meta Business Manager, category Utility. The parameters are not at the
/// start or the end, which Meta does not allow, and the link stands on a line of its own. The page
/// shows it (`web/src/notifylogic.ts`, kept equal to this by a web test); the server only fills it.
#[cfg(test)]
pub const TEMPLATE_TEXT: &str = "Flowgrid: run {{2}} of {{1}} {{3}}.\n\nOpen the run: {{4}}\n\nSent by Flowgrid, your CI server.";

/// The number of the Cloud API's sending phone, as Meta shows it: digits only.
pub fn phone_number_id_ok(text: &str) -> bool {
    (5..=24).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}

/// A template name as Meta allows it: lower case letters, digits and underscores.
pub fn template_ok(text: &str) -> bool {
    (1..=512).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// A language code of Meta's list: `en`, `fil`, `en_US`, `pt_BR`.
pub fn language_ok(text: &str) -> bool {
    let (lang, region) = text
        .split_once('_')
        .map_or((text, None), |(l, r)| (l, Some(r)));
    (2..=3).contains(&lang.len())
        && lang.bytes().all(|b| b.is_ascii_lowercase())
        && region.is_none_or(|r| r.len() == 2 && r.bytes().all(|b| b.is_ascii_uppercase()))
}

/// A phone number in international form: a plus, then 8 to 15 digits, the first not 0.
pub fn phone_ok(text: &str) -> bool {
    text.strip_prefix('+').is_some_and(|digits| {
        (8..=15).contains(&digits.len())
            && digits.bytes().all(|b| b.is_ascii_digit())
            && !digits.starts_with('0')
    })
}

/// What goes in a header: visible ASCII only, so that no line break can ride along.
pub fn token_ok(text: &str) -> bool {
    (1..=1024).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_graphic())
}

/// `+91 ••••• 1234`: the first two digits and the last four, for a sentence an admin reads.
pub fn mask(number: &str) -> String {
    let digits: Vec<char> = number.chars().filter(char::is_ascii_digit).collect();
    if digits.len() < 8 {
        return "+•••••".to_owned();
    }
    let head: String = digits[..2].iter().collect();
    let tail: String = digits[digits.len() - 4..].iter().collect();
    format!("+{head} \u{2022}\u{2022}\u{2022}\u{2022}\u{2022} {tail}")
}

/// The four body parameters of the template, in order. A text parameter may not be empty.
pub fn parameters(event: &Event, link: Option<&str>) -> [String; 4] {
    let project = clean(&event.project, 60);
    let project = match (project.is_empty(), event.sample) {
        (true, _) => "(no name)".to_owned(),
        (false, true) => format!("{project} (test)"),
        (false, false) => project,
    };
    let link = link.filter(|l| l.len() <= 900).map_or_else(
        || "no link, the external URL is not set".to_owned(),
        str::to_owned,
    );
    [
        project,
        event.number.to_string(),
        event.outcome.verb().to_owned(),
        link,
    ]
}

/// The request body for one recipient.
pub fn payload(template: &str, language: &str, to: &str, params: &[String; 4]) -> Value {
    let parameters: Vec<Value> = params
        .iter()
        .map(|text| json!({ "type": "text", "text": text }))
        .collect();
    json!({
        "messaging_product": "whatsapp",
        "recipient_type": "individual",
        "to": to.trim_start_matches('+'),
        "type": "template",
        "template": {
            "name": template,
            "language": { "code": language },
            "components": [{ "type": "body", "parameters": parameters }],
        },
    })
}

/// The address of the messages of one sending number, on Meta's host and nowhere else. `None`:
/// not a number's ID.
pub fn address(phone_number_id: &str) -> Option<Url> {
    if !phone_number_id_ok(phone_number_id) {
        return None;
    }
    let url = Url::parse(&format!(
        "https://{HOST}/{GRAPH_VERSION}/{phone_number_id}/messages"
    ))
    .ok()?;
    (url.host_str() == Some(HOST) && url.scheme() == "https" && url.port().is_none()).then_some(url)
}

fn endpoint(app: &Inner, phone_number_id: &str) -> Option<Url> {
    let mut url = address(phone_number_id)?;
    if let Some(origin) = app.notify.graph_origin()
        && let Ok(origin) = Url::parse(&origin)
    {
        // Tests only: the fake endpoint takes the place of Meta.
        let _ = url.set_scheme(origin.scheme());
        let _ = url.set_host(origin.host_str());
        let _ = url.set_port(origin.port());
    }
    Some(url)
}

/// How one request went wrong: for the one recipient, or (`whole`) for the whole channel, in which
/// case the others are not tried.
struct Verdict {
    failure: Failure,
    whole: bool,
}

fn verdict(retry: bool, whole: bool, why: impl Into<String>) -> Verdict {
    Verdict {
        failure: Failure {
            retry,
            why: why.into(),
        },
        whole,
    }
}

/// Meta's answer in our words. Only the HTTP status and `error.code` decide, never the text Meta
/// wrote. `who` is the masked number the answer is about.
fn explain(status: u16, code: Option<i64>, who: &str) -> Verdict {
    let token = |code: i64| {
        verdict(
            false,
            true,
            format!(
                "Meta refused the access token ({code}): it is invalid, expired or revoked. Make a new token and enter it again"
            ),
        )
    };
    match code {
        Some(c @ (190 | 102)) => token(c),
        Some(c @ (10 | 200..=299)) => verdict(
            false,
            true,
            format!(
                "the token may not send WhatsApp messages ({c}): it needs the whatsapp_business_messaging permission on this WhatsApp Business account"
            ),
        ),
        Some(c @ (4 | 613 | 80007 | 130429)) => verdict(
            true,
            true,
            format!("Meta is limiting the rate of messages ({c})"),
        ),
        Some(c @ (1 | 2 | 131000 | 131016)) => verdict(
            true,
            true,
            format!("Meta could not take the message now ({c})"),
        ),
        Some(131056) => verdict(
            true,
            false,
            format!("too many messages to {who} from this number in a short time (131056)"),
        ),
        Some(131048) => verdict(
            false,
            true,
            "Meta is limiting this number because recipients reported or blocked its messages (131048)",
        ),
        Some(131030) => verdict(
            false,
            false,
            format!(
                "{who} is not in the list of allowed recipients (131030): while the app is in test mode, add the number in Meta's API setup"
            ),
        ),
        Some(131026) => verdict(
            false,
            false,
            format!(
                "the message cannot reach {who} (131026): the number may not be on WhatsApp, or the person has not accepted its terms"
            ),
        ),
        Some(131021) => verdict(
            false,
            false,
            format!("{who} is the sending number itself (131021)"),
        ),
        Some(131047) => verdict(
            false,
            false,
            format!(
                "{who} last wrote more than 24 hours ago (131047): only an approved template may start a conversation, so check the template"
            ),
        ),
        Some(c @ (131049 | 131050)) => verdict(
            false,
            false,
            format!(
                "Meta chose not to deliver to {who} ({c}): the person may have stopped marketing messages, or Meta limits messages that people ignore"
            ),
        ),
        Some(131009) => verdict(
            false,
            false,
            format!(
                "Meta rejected a value in the message to {who} (131009): check the number, the template and its language"
            ),
        ),
        Some(131031) => verdict(
            false,
            true,
            "Meta has locked this WhatsApp Business account (131031)",
        ),
        Some(131042) => verdict(
            false,
            true,
            "the WhatsApp Business account has a payment problem (131042): check its payment method in Meta Business settings",
        ),
        Some(c @ (131045 | 133010)) => verdict(
            false,
            true,
            format!(
                "the sending phone number is not registered for WhatsApp Business ({c}): check the phone number ID"
            ),
        ),
        Some(368) => verdict(
            false,
            true,
            "Meta has blocked this account for a policy violation (368)",
        ),
        Some(132000) => verdict(
            false,
            true,
            format!(
                "the template takes another number of parameters than Flowgrid sends (132000): it needs exactly four body parameters, {}",
                PARAMETERS
                    .iter()
                    .enumerate()
                    .map(|(i, what)| format!("{{{{{}}}}} {what}", i + 1))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ),
        Some(132001) => verdict(
            false,
            true,
            "the template does not exist, or not in this language (132001): check its name and language code, and that Meta approved it",
        ),
        Some(c @ (132012 | 132005 | 132007)) => verdict(
            false,
            true,
            format!(
                "Meta does not accept the template's parameters ({c}): register the text shown on this page, with four text parameters"
            ),
        ),
        Some(c @ (132015 | 132016)) => verdict(
            false,
            true,
            format!(
                "the template is paused or disabled ({c}): see its quality in Meta Business Manager"
            ),
        ),
        Some(100) => verdict(
            false,
            false,
            "Meta rejected the request (100): check the phone number ID, the template name and language, and the recipients' numbers",
        ),
        // Not a code of the list: the status says what kind of answer it was.
        _ => match status {
            401 | 403 => token(i64::from(status)),
            404 => verdict(
                false,
                true,
                "Meta does not know this phone number ID, or the token cannot see it (404)",
            ),
            429 => verdict(true, true, "Meta is limiting the rate of messages (429)"),
            408 | 500..=599 => verdict(
                true,
                true,
                format!("Meta could not take the message now ({status})"),
            ),
            300..=399 => verdict(
                false,
                true,
                format!("Meta answered with a redirect ({status}), which is not followed"),
            ),
            _ => verdict(
                false,
                true,
                match code {
                    Some(c) => format!("Meta refused the message ({status}, code {c})"),
                    None => format!("Meta refused the message ({status})"),
                },
            ),
        },
    }
}

/// `error.code` of an answer, if it is JSON of a size worth reading and has one.
async fn error_code(mut response: reqwest::Response) -> Option<i64> {
    let mut body = Vec::new();
    while let Ok(Some(chunk)) = response.chunk().await {
        if body.len() + chunk.len() > MAX_ANSWER {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice::<Value>(&body)
        .ok()?
        .get("error")?
        .get("code")?
        .as_i64()
}

/// One message, to one recipient.
async fn post_one(
    app: &Inner,
    url: &Url,
    token: &Secret,
    payload: &Value,
    who: &str,
) -> Result<(), Verdict> {
    let Ok(body) = serde_json::to_vec(payload) else {
        return Err(verdict(false, true, "the message could not be written"));
    };
    let Ok(mut auth) = HeaderValue::from_str(&format!("Bearer {}", token.expose())) else {
        return Err(verdict(
            false,
            true,
            "the stored access token is not usable",
        ));
    };
    auth.set_sensitive(true);
    let sent = app
        .notify
        .client()
        .post(url.clone())
        .header(AUTHORIZATION, auth)
        .header(CONTENT_TYPE, "application/json")
        .timeout(app.notify.tuning().timeout)
        .body(body)
        .send()
        .await;
    match sent {
        Ok(response) if response.status().is_success() => Ok(()),
        Ok(response) => {
            let status = response.status().as_u16();
            let code = error_code(response).await;
            Err(explain(status, code, who))
        }
        Err(e) if e.is_timeout() => Err(verdict(true, true, "Meta did not answer in time")),
        Err(e) if e.is_connect() => Err(verdict(true, true, "could not connect to Meta")),
        Err(e) if e.is_builder() => Err(verdict(false, true, "the request could not be made")),
        Err(_) => Err(verdict(true, true, "the request to Meta failed")),
    }
}

/// The message to every recipient it has not reached yet. `ledger` is the outbox row it is for, to
/// skip those it reached before and to write down those it reaches now; a test message has none.
pub async fn send(
    app: &Inner,
    config: &Config,
    token: &Secret,
    event: &Event,
    link: Option<&str>,
    ledger: Ledger<'_>,
) -> Result<(), Failure> {
    let Config::Whatsapp {
        phone_number_id,
        template,
        language,
        to,
    } = config
    else {
        return Err(Failure::refused("not a WhatsApp channel"));
    };
    // Checked again here: a row changed in the database must not send anywhere else, or say
    // something the form would not have let through.
    let Some(url) = endpoint(app, phone_number_id) else {
        return Err(Failure::refused("the stored phone number ID is not valid"));
    };
    if !template_ok(template)
        || !language_ok(language)
        || to.is_empty()
        || !token_ok(token.expose())
    {
        return Err(Failure::refused(
            "the stored WhatsApp settings are not valid",
        ));
    }
    let params = parameters(event, link);
    let done: HashSet<String> = match ledger {
        Some((id, access)) => db::notify::delivered_to(&app.store, access, id)
            .await
            .map_err(|_| Failure::retry("the queue could not be read"))?
            .into_iter()
            .collect(),
        None => HashSet::new(),
    };
    let mut later: Option<Failure> = None;
    let mut refused: Vec<String> = Vec::new();
    for number in to {
        let hash = hash_token(number);
        if done.contains(&hash) {
            continue;
        }
        if !phone_ok(number) {
            refused.push("a stored recipient is not a phone number".to_owned());
            continue;
        }
        let body = payload(template, language, number, &params);
        match post_one(app, &url, token, &body, &mask(number)).await {
            Ok(()) => {
                if let Some((id, access)) = ledger
                    && db::notify::mark_delivered(&app.store, access, id, &hash)
                        .await
                        .is_err()
                {
                    // A retry may send this one again: say so, without saying to whom.
                    tracing::warn!(outbox = id, "a WhatsApp delivery could not be written down");
                }
            }
            Err(v) if v.whole => return Err(v.failure),
            Err(v) if v.failure.retry => {
                later.get_or_insert(v.failure);
            }
            Err(v) => refused.push(v.failure.why),
        }
    }
    match (later, refused.first()) {
        (None, None) => Ok(()),
        (Some(f), None) => Err(f),
        (Some(f), Some(_)) => Err(Failure::retry(format!(
            "{}; {} refused",
            f.why,
            refused.len()
        ))),
        (None, Some(first)) if to.len() == 1 => Err(Failure::refused(first.clone())),
        (None, Some(first)) => Err(Failure::refused(format!(
            "{first}; refused for {} of {} recipients",
            refused.len(),
            to.len()
        ))),
    }
}
