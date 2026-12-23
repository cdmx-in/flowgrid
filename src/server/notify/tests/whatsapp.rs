//! WhatsApp, against a fake Graph API endpoint in this process (the Chat fake of the parent
//! module, which answers whatever it is asked). Nothing here, or anywhere, reaches Meta: there is
//! no real token, and what Meta really answers is only what the code was written to expect from
//! its documentation.

use super::*;
use crate::server::notify::whatsapp::{self, GRAPH_VERSION};

const WA_TOKEN: &str = "EAAGwaTOKEN0123456789abcdefXYZ";
/// Other tokens, plainly placeholders: a scanner must not take a test string for a key.
const SECOND_TOKEN: &str = "placeholder-two";
const THIRD_TOKEN: &str = "placeholder-three";
const FOURTH_TOKEN: &str = "placeholder-four";
const WA_ID: &str = "109876543210987";
const NUMBERS: [&str; 3] = ["+919876541234", "+14155552671", "+447911123456"];

fn wa_body(name: &str) -> Value {
    json!({
        "name": name, "kind": "whatsapp", "phone_number_id": WA_ID, "access_token": WA_TOKEN,
        "template": "millgate_run_finished", "language": "en_US", "to": NUMBERS,
    })
}

async fn wa_channel_to(env: &Env, name: &str, fake: &FakeChat, to: &[&str]) -> anyhow::Result<i64> {
    env.app.notify.point_whatsapp_at(&fake.origin)?;
    let mut body = wa_body(name);
    body["to"] = json!(to);
    let (code, answer) = post(&env.app, &env.admin, "/api/v1/channels", &body).await?;
    assert_eq!(code, StatusCode::OK, "{answer}");
    Ok(serde_json::from_str::<Value>(&answer)?["id"]
        .as_i64()
        .unwrap())
}

async fn wa_channel(env: &Env, name: &str, fake: &FakeChat) -> anyhow::Result<i64> {
    wa_channel_to(env, name, fake, &NUMBERS).await
}

/// What Meta answers to a refused message: the code, and words that quote the numbers.
fn graph(status: u16, code: i64) -> Reply {
    Reply::Json(
        status,
        json!({"error": {
            "message": format!("({code}) {CANARY} +919876541234 +14155552671"),
            "type": "OAuthException", "code": code, "fbtrace_id": "AbCdEf",
        }})
        .to_string(),
    )
}

/// The recipients, in order, that the fake was asked to message.
fn recipients(fake: &FakeChat) -> Vec<String> {
    fake.state
        .seen
        .lock()
        .unwrap()
        .iter()
        .map(|s| s.body["to"].as_str().unwrap_or_default().to_owned())
        .collect()
}

fn digits(number: &str) -> &str {
    number.trim_start_matches('+')
}

/// The test button: whether it worked, the error and the note.
async fn press(env: &Env, channel: i64, outcome: &str) -> anyhow::Result<(bool, String, String)> {
    let (code, body) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{channel}/test"),
        &json!({"outcome": outcome}),
    )
    .await?;
    assert_eq!(code, StatusCode::OK, "{body}");
    let answer: Value = serde_json::from_str(&body)?;
    Ok((
        answer["ok"].as_bool().unwrap(),
        answer["error"].as_str().unwrap().to_owned(),
        answer["note"].as_str().unwrap().to_owned(),
    ))
}

async fn stored(app: &App) -> anyhow::Result<String> {
    text(app, STORED).await
}

#[tokio::test]
async fn a_message_is_the_template_with_four_parameters_for_each_number() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let channel = wa_channel(&env, "phones", &fake).await?;
    for outcome in Outcome::ALL {
        fake.state.seen.lock().unwrap().clear();
        let (ok, error, note) = press(&env, channel, outcome.as_str()).await?;
        assert!(ok, "{outcome:?}: {error}");
        assert!(note.contains("3 recipients"), "{note}");
        let seen = fake.state.seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        for (request, number) in seen.iter().zip(NUMBERS) {
            // Meta's host is fixed in the code: the fake takes its place only in a test.
            assert_eq!(request.uri, format!("/{GRAPH_VERSION}/{WA_ID}/messages"));
            assert_eq!(request.content_type, "application/json");
            assert_eq!(request.authorization, format!("Bearer {WA_TOKEN}"));
            let body = &request.body;
            assert_eq!(body["messaging_product"], "whatsapp");
            assert_eq!(body["type"], "template");
            assert_eq!(body["to"], digits(number));
            assert_eq!(body["template"]["name"], "millgate_run_finished");
            assert_eq!(body["template"]["language"]["code"], "en_US");
            let component = &body["template"]["components"][0];
            assert_eq!(component["type"], "body");
            let given: Vec<(&str, &str)> = component["parameters"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| (p["type"].as_str().unwrap(), p["text"].as_str().unwrap()))
                .collect();
            // The order is the contract with the template: project, number, outcome, link.
            assert_eq!(
                given,
                [
                    ("text", "Sample project (test)"),
                    ("text", "42"),
                    ("text", outcome.verb()),
                    ("text", "https://ci.example/settings/integrations"),
                ]
            );
        }
    }
    // A run that ends is sent the same way, and written down as sent to each number, as a hash.
    fake.state.seen.lock().unwrap().clear();
    let project = add_project(&env.app, "api").await?;
    subscribe(&env, project, channel, "all").await?;
    let id = run(&env.app, project, "main", "abc").await?;
    assert!(end(&env.app, id, "failure").await?);
    flush(&env.app).await?;
    assert_eq!(
        recipients(&fake),
        NUMBERS.map(digits).map(str::to_owned).to_vec()
    );
    let number: i64 = sqlx::query_scalar("SELECT number FROM runs WHERE id = ?")
        .bind(id)
        .fetch_one(&env.app.db)
        .await?;
    {
        let seen = fake.state.seen.lock().unwrap();
        let params: Vec<&str> = seen[0].body["template"]["components"][0]["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["text"].as_str().unwrap())
            .collect();
        assert_eq!(
            params,
            [
                "api",
                &number.to_string(),
                "failed",
                &format!("https://ci.example/runs/{id}")
            ]
        );
    }
    assert_eq!(
        text(&env.app, "SELECT state FROM notify_outbox").await?,
        "sent"
    );
    let hashes: Vec<String> = sqlx::query_scalar(
        "SELECT recipient_hash FROM notify_outbox_deliveries ORDER BY recipient_hash",
    )
    .fetch_all(&env.app.db)
    .await?;
    let mut want: Vec<String> = NUMBERS
        .iter()
        .map(|n| crate::server::auth::hash_token(n))
        .collect();
    want.sort();
    assert_eq!(hashes, want);
    assert!(hashes.iter().all(|h| !h.contains("919876541234")));
    done(env.dir)
}

#[tokio::test]
async fn without_an_external_url_the_message_says_there_is_no_link() -> anyhow::Result<()> {
    let mut env = env().await?;
    let fake = FakeChat::start().await?;
    let channel = wa_channel_to(&env, "phones", &fake, &NUMBERS[..1]).await?;
    Arc::get_mut(&mut env.app).unwrap().external_url = None;
    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/v1/channels/{channel}/test"))
        .header("sec-fetch-site", "same-origin")
        .header("cookie", &env.admin)
        .header("content-type", "application/json")
        .body(Body::from("{}"))?;
    let (code, body) = call(&env.app, request).await?;
    assert_eq!(code, StatusCode::OK, "{body}");
    let answer: Value = serde_json::from_str(&body)?;
    assert_eq!(answer["ok"], true, "{answer}");
    let note = answer["note"].as_str().unwrap();
    assert!(note.contains("MILLGATE_EXTERNAL_URL"), "{note}");
    let sent = fake.last().to_string();
    assert!(
        sent.contains("no link, the external URL is not set"),
        "{sent}"
    );
    // Meta refuses an empty parameter: every one has text.
    assert!(!sent.contains("\"text\":\"\""), "{sent}");
    done(env.dir)
}

#[test]
fn the_parameters_are_one_line_cut_and_never_empty() {
    let event = Event {
        sample: false,
        ..hostile()
    };
    let params = whatsapp::parameters(&event, Some("https://ci.example/runs/9"));
    for p in &params {
        assert!(!p.is_empty());
        assert!(!p.contains(['\n', '\r', '\t', '\u{202E}']), "{p:?}");
        assert!(!p.contains("    "), "{p:?}");
    }
    // Cut at 60, and the ellipsis that says so.
    // (Spaces are not counted: a run of them is one.)
    assert!(
        params[0].chars().filter(|c| !c.is_whitespace()).count() <= 61,
        "{:?}",
        params[0]
    );
    assert_eq!(params[1], "17");
    assert_eq!(params[2], "failed");
    let nameless = Event {
        project: "\r\n\u{200B}".into(),
        ..fixture(Outcome::Success)
    };
    assert_eq!(
        whatsapp::parameters(&nameless, None)[0],
        "(no name)",
        "an empty text parameter is refused by Meta"
    );
    let words: Vec<String> = Outcome::ALL
        .iter()
        .map(|o| whatsapp::parameters(&fixture(*o), None)[2].clone())
        .collect();
    assert_eq!(
        words,
        [
            "succeeded",
            "failed",
            "was cancelled",
            "timed out",
            "was lost"
        ]
    );
}

#[test]
fn the_template_text_has_the_four_parameters_inside_it_and_the_docs_show_it() {
    let text = whatsapp::TEMPLATE_TEXT;
    let mut at = Vec::new();
    for n in 1..=4 {
        let marker = format!("{{{{{n}}}}}");
        assert_eq!(text.matches(&marker).count(), 1, "{marker} once");
        at.push(text.find(&marker).unwrap());
    }
    // Meta refuses a template that starts or ends with a parameter.
    assert!(!text.starts_with("{{") && !text.ends_with("}}"));
    assert!(text.ends_with('.'));
    // The order of what MillGate sends is the order of the numbers.
    assert_eq!(whatsapp::PARAMETERS.len(), 4);
    let docs = include_str!("../../../../docs/INTEGRATIONS.md");
    assert!(
        docs.contains(text),
        "docs/INTEGRATIONS.md must show the template text exactly"
    );
}

#[test]
fn what_a_number_a_template_and_a_token_may_be() {
    for ok in [
        "+919876541234",
        "+14155552671",
        "+12345678",
        "+123456789012345",
    ] {
        assert!(whatsapp::phone_ok(ok), "{ok}");
    }
    for bad in [
        "919876541234",
        "+0123456789",
        "+1234567",
        "+1234567890123456",
        "+91 98765 41234",
        "+91-9876541234",
        "+9198765x1234",
        "++919876541234",
        "+\u{661}\u{662}\u{663}\u{664}\u{665}\u{666}\u{667}\u{668}",
        "",
        "+",
        "+1234567\n",
    ] {
        assert!(!whatsapp::phone_ok(bad), "{bad:?}");
    }
    assert!(whatsapp::phone_number_id_ok("109876543210987"));
    for bad in [
        "",
        "1234",
        "12 345",
        "1234a",
        "\u{FF11}\u{FF12}\u{FF13}\u{FF14}\u{FF15}",
        &"1".repeat(25),
    ] {
        assert!(!whatsapp::phone_number_id_ok(bad), "{bad:?}");
    }
    for ok in ["millgate_run_finished", "a", "run_2"] {
        assert!(whatsapp::template_ok(ok), "{ok}");
    }
    for bad in [
        "",
        "Millgate",
        "run finished",
        "run-finished",
        "run\n",
        &"a".repeat(513),
    ] {
        assert!(!whatsapp::template_ok(bad), "{bad:?}");
    }
    for ok in ["en", "en_US", "pt_BR", "fil", "zh_CN"] {
        assert!(whatsapp::language_ok(ok), "{ok}");
    }
    for bad in [
        "", "e", "english", "en_us", "EN_US", "en-US", "en_USA", "en_", "_US", "en_US\n",
    ] {
        assert!(!whatsapp::language_ok(bad), "{bad:?}");
    }
    assert!(whatsapp::token_ok(WA_TOKEN));
    for bad in [
        "",
        "two words",
        "line\nbreak",
        "tab\t",
        "caf\u{e9}",
        &"x".repeat(1025),
    ] {
        assert!(!whatsapp::token_ok(bad), "{bad:?}");
    }
    // A number in a sentence is masked: the first two digits and the last four.
    assert_eq!(
        whatsapp::mask("+919876541234"),
        "+91 \u{2022}\u{2022}\u{2022}\u{2022}\u{2022} 1234"
    );
    assert_eq!(
        whatsapp::mask("+1234567"),
        "+\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}"
    );
    assert!(!whatsapp::mask("+447911123456").contains("7911"));
}

#[test]
fn the_host_is_fixed_whatever_the_stored_id_says() {
    let url = whatsapp::address(WA_ID).unwrap();
    assert_eq!(
        url.as_str(),
        format!("https://graph.facebook.com/{GRAPH_VERSION}/{WA_ID}/messages")
    );
    for hostile in [
        "1234@evil.example",
        "12345@evil.example/x",
        "12345/../../v1",
        "12345?x=1",
        "12345#x",
        "12345\n",
        "..",
        "12345.evil.example",
        "evil.example",
        "",
        "\u{FF11}\u{FF12}\u{FF13}\u{FF14}\u{FF15}",
    ] {
        assert!(whatsapp::address(hostile).is_none(), "{hostile:?}");
    }
}

#[tokio::test]
async fn meta_errors_become_short_sentences_and_nothing_else() -> anyhow::Result<()> {
    let env = env().await?;
    let mask = "+91 \u{2022}\u{2022}\u{2022}\u{2022}\u{2022} 1234";
    let huge = || Reply::Json(500, "x".repeat(100_000));
    let beyond_the_cap = || {
        // The code is there, but after more bytes than are read: the status decides.
        let padding = " ".repeat(40_000);
        Reply::Json(
            400,
            format!("{padding}{{\"error\":{{\"code\":190,\"message\":\"{CANARY}\"}}}}"),
        )
    };
    let not_allowed = format!("{mask} is not in the list of allowed recipients (131030)");
    let cannot_reach = format!("cannot reach {mask} (131026)");
    let not_delivered = format!("chose not to deliver to {mask}");
    let too_many = format!("too many messages to {mask}");
    let cases: Vec<(Reply, &str)> = vec![
        (
            graph(401, 190),
            "the access token (190): it is invalid, expired or revoked",
        ),
        (graph(400, 10), "whatsapp_business_messaging"),
        (graph(403, 200), "whatsapp_business_messaging"),
        (graph(400, 131030), &not_allowed),
        (graph(400, 131026), &cannot_reach),
        (
            graph(400, 131047),
            "last wrote more than 24 hours ago (131047)",
        ),
        (graph(400, 131049), &not_delivered),
        (
            graph(400, 132000),
            "exactly four body parameters, {{1}} project name, {{2}} run number",
        ),
        (
            graph(404, 132001),
            "does not exist, or not in this language (132001)",
        ),
        (
            graph(400, 132012),
            "does not accept the template's parameters (132012)",
        ),
        (graph(400, 132015), "paused or disabled (132015)"),
        (
            graph(400, 131031),
            "locked this WhatsApp Business account (131031)",
        ),
        (graph(400, 131042), "payment problem (131042)"),
        (
            graph(400, 133010),
            "not registered for WhatsApp Business (133010)",
        ),
        (
            graph(400, 100),
            "check the phone number ID, the template name and language",
        ),
        (graph(429, 130429), "limiting the rate of messages (130429)"),
        (graph(400, 131056), &too_many),
        (graph(500, 2), "could not take the message now (2)"),
        (
            graph(400, 999_999),
            "refused the message (400, code 999999)",
        ),
        (
            Reply::Json(500, "<html>Bad gateway</html>".into()),
            "could not take the message now (500)",
        ),
        (
            Reply::Json(403, String::new()),
            "refused the access token (403)",
        ),
        (
            Reply::Json(404, "{}".into()),
            "does not know this phone number ID",
        ),
        (
            Reply::Json(429, "[]".into()),
            "limiting the rate of messages (429)",
        ),
        (huge(), "could not take the message now (500)"),
        (beyond_the_cap(), "refused the message (400)"),
        (Reply::Hang, "Meta did not answer in time"),
    ];
    env.app.notify.tune(Tuning {
        timeout: Duration::from_millis(150),
        ..fast()
    });
    for (n, (reply, want)) in cases.into_iter().enumerate() {
        let fake = FakeChat::start().await?;
        fake.always(reply);
        let channel = wa_channel_to(&env, &format!("phones {n}"), &fake, &NUMBERS[..1]).await?;
        let (ok, error, _) = press(&env, channel, "failure").await?;
        assert!(!ok, "{want}");
        assert!(error.contains(want), "{want}: {error}");
        // Never what Meta wrote, the token, the number, or where it was sent.
        for secret in [
            CANARY,
            WA_TOKEN,
            "919876541234",
            "14155552671",
            "facebook",
            "fbtrace",
            "OAuth",
        ] {
            assert!(!error.contains(secret), "{secret} in {error}");
        }
        assert!(error.len() < 400, "{error}");
        assert_eq!(fake.count(), 1, "one recipient, one request: {error}");
    }
    // A redirect is not followed, and says so.
    let behind = FakeChat::start().await?;
    let fake = FakeChat::start().await?;
    fake.always(Reply::Redirect(format!("{}/steal", behind.origin)));
    let channel = wa_channel_to(&env, "redirected", &fake, &NUMBERS[..1]).await?;
    let (ok, error, _) = press(&env, channel, "success").await?;
    assert!(
        !ok && error.contains("redirect (302), which is not followed"),
        "{error}"
    );
    assert_eq!(behind.count(), 0);
    done(env.dir)
}

#[tokio::test]
async fn a_retry_sends_only_to_who_has_not_been_sent_to() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let project = add_project(&env.app, "api").await?;
    let channel = wa_channel(&env, "phones", &fake).await?;
    subscribe(&env, project, channel, "all").await?;
    // The first number gets it, and Meta is busy for the second: the third is not tried yet.
    fake.then(&[Reply::Ok, Reply::Status(503)]);
    let id = run(&env.app, project, "main", "abc").await?;
    assert!(end(&env.app, id, "failure").await?);
    flush(&env.app).await?;
    assert_eq!(
        recipients(&fake),
        [NUMBERS[0], NUMBERS[1], NUMBERS[1], NUMBERS[2]].map(|n| digits(n).to_owned()),
        "the first number is not messaged again"
    );
    let row: (String, i64) =
        sqlx::query_as("SELECT state, attempts FROM notify_outbox WHERE run_id = ?")
            .bind(id)
            .fetch_one(&env.app.db)
            .await?;
    assert_eq!(row, ("sent".to_owned(), 2));
    assert_eq!(
        scalar(&env.app, "SELECT COUNT(*) FROM notify_outbox_deliveries").await?,
        3
    );
    // Sent is sent: nothing more goes on another pass.
    flush(&env.app).await?;
    assert_eq!(fake.count(), 4);
    // A message that went to nobody before the failure is tried at every number again.
    let second = run(&env.app, project, "main", "def").await?;
    fake.then(&[Reply::Status(500)]);
    assert!(end(&env.app, second, "failure").await?);
    flush(&env.app).await?;
    assert_eq!(fake.count(), 4 + 1 + 3);
    done(env.dir)
}

#[tokio::test]
async fn a_refused_number_does_not_stop_the_others_and_is_not_retried() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let project = add_project(&env.app, "api").await?;
    let channel = wa_channel(&env, "phones", &fake).await?;
    subscribe(&env, project, channel, "all").await?;
    fake.then(&[Reply::Ok, graph(400, 131030), Reply::Ok]);
    let id = run(&env.app, project, "main", "abc").await?;
    assert!(end(&env.app, id, "failure").await?);
    flush(&env.app).await?;
    assert_eq!(fake.count(), 3);
    let row: (String, String, i64) =
        sqlx::query_as("SELECT state, error, attempts FROM notify_outbox WHERE run_id = ?")
            .bind(id)
            .fetch_one(&env.app.db)
            .await?;
    assert_eq!(row.0, "failed");
    assert_eq!(row.2, 1, "a refusal is not retried");
    assert!(
        row.1.starts_with("+14 \u{2022}\u{2022}\u{2022}\u{2022}\u{2022} 2671 is not in the list of allowed recipients (131030)"),
        "{}",
        row.1
    );
    assert!(
        row.1.ends_with("refused for 1 of 3 recipients"),
        "{}",
        row.1
    );
    for secret in [
        CANARY,
        WA_TOKEN,
        "14155552671",
        "919876541234",
        "447911123456",
    ] {
        assert!(!row.1.contains(secret), "{secret} in {}", row.1);
    }
    // The other two were written down: the channel shows the failure and what it was.
    assert_eq!(
        scalar(&env.app, "SELECT COUNT(*) FROM notify_outbox_deliveries").await?,
        2
    );
    let (_, listed) = get(&env.app, &env.admin, "/api/v1/channels").await?;
    let listed: Value = serde_json::from_str(&listed)?;
    assert_eq!(listed[0]["failed"], 1);
    assert!(
        listed[0]["last_error"]
            .as_str()
            .unwrap()
            .contains("(131030)")
    );
    done(env.dir)
}

#[tokio::test]
async fn retries_are_bounded_and_a_failing_channel_holds_up_nothing_else() -> anyhow::Result<()> {
    let env = env().await?;
    let wa = FakeChat::start().await?;
    let chat = FakeChat::start().await?;
    let project = add_project(&env.app, "api").await?;
    wa.always(Reply::Hang);
    let phones = wa_channel(&env, "phones", &wa).await?;
    let room = chat_channel(&env, "room", &chat).await?;
    env.app.notify.tune(Tuning {
        timeout: Duration::from_millis(150),
        ..fast()
    });
    subscribe(&env, project, phones, "all").await?;
    subscribe(&env, project, room, "all").await?;
    let id = run(&env.app, project, "main", "abc").await?;
    assert!(end(&env.app, id, "failure").await?);
    flush(&env.app).await?;
    // Chat got its message while WhatsApp hung, five times, one request each: a timeout is the
    // whole channel's, so the other numbers are not tried.
    assert_eq!(chat.count(), 1);
    assert_eq!(wa.count(), 5);
    assert_eq!(recipients(&wa), vec![digits(NUMBERS[0]).to_owned(); 5]);
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT state, error FROM notify_outbox WHERE notify_channel_id = ?")
            .bind(phones)
            .fetch_all(&env.app.db)
            .await?;
    assert_eq!(
        rows,
        [(
            "failed".to_owned(),
            "gave up after 5 tries: Meta did not answer in time".to_owned()
        )]
    );
    assert_eq!(
        text(
            &env.app,
            "SELECT state FROM runs WHERE id = (SELECT MAX(id) FROM runs)"
        )
        .await?,
        "failure"
    );
    done(env.dir)
}

#[tokio::test]
async fn a_template_that_is_wrong_is_wrong_for_every_number_and_is_asked_once() -> anyhow::Result<()>
{
    let env = env().await?;
    let project = add_project(&env.app, "api").await?;
    let fake = FakeChat::start().await?;
    fake.always(graph(400, 132001));
    let missing = wa_channel(&env, "missing template", &fake).await?;
    subscribe(&env, project, missing, "all").await?;
    let id = run(&env.app, project, "main", "def").await?;
    assert!(end(&env.app, id, "failure").await?);
    flush(&env.app).await?;
    assert_eq!(
        fake.count(),
        1,
        "three numbers, one request: the answer is the channel's"
    );
    let row: (String, String, i64) =
        sqlx::query_as("SELECT state, error, attempts FROM notify_outbox WHERE run_id = ?")
            .bind(id)
            .fetch_one(&env.app.db)
            .await?;
    assert_eq!(row.0, "failed");
    assert_eq!(row.2, 1, "a refusal is not retried");
    assert!(row.1.contains("(132001)"), "{}", row.1);
    done(env.dir)
}

#[tokio::test]
async fn the_rule_of_a_project_decides_what_a_whatsapp_channel_hears() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let project = add_project(&env.app, "api").await?;
    let channel = wa_channel_to(&env, "phones", &fake, &NUMBERS[..1]).await?;
    // A maintainer sees the channel only when an admin opened it to the project, with its kind.
    let (maintainer, cookie) = user(&env.app, "maria", false).await?;
    member(&env.app, maintainer, project, "maintainer").await?;
    let path = format!("/api/v1/projects/{project}/notifications");
    let (_, seen) = get(&env.app, &cookie, &path).await?;
    assert_eq!(seen, "[]");
    let (code, _) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{channel}"),
        &json!({"projects": [project]}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let (_, seen) = get(&env.app, &cookie, &path).await?;
    let seen: Value = serde_json::from_str(&seen)?;
    assert_eq!(seen[0]["kind"], "whatsapp");
    assert_eq!(seen[0]["name"], "phones");
    // Names and kinds only: nothing about where it sends.
    let raw = seen.to_string();
    for hidden in [
        WA_ID,
        WA_TOKEN,
        "millgate_run_finished",
        "919876541234",
        "en_US",
    ] {
        assert!(!raw.contains(hidden), "{hidden} in {raw}");
    }
    let (code, body) = post(
        &env.app,
        &cookie,
        &path,
        &json!({"channel_id": channel, "rule": "failures"}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT, "{body}");
    let ok = run(&env.app, project, "main", "one").await?;
    assert!(end(&env.app, ok, "success").await?);
    flush(&env.app).await?;
    assert_eq!(fake.count(), 0, "failures only: a success sends nothing");
    let bad = run(&env.app, project, "main", "two").await?;
    assert!(end(&env.app, bad, "failure").await?);
    flush(&env.app).await?;
    assert_eq!(fake.count(), 1);
    // Disabled: nothing is queued for it.
    let (code, _) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{channel}"),
        &json!({"enabled": false}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let again = run(&env.app, project, "main", "three").await?;
    assert!(end(&env.app, again, "failure").await?);
    flush(&env.app).await?;
    assert_eq!(fake.count(), 1);
    done(env.dir)
}

#[tokio::test]
async fn only_an_admin_manages_a_whatsapp_channel() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let project = add_project(&env.app, "api").await?;
    let channel = wa_channel(&env, "phones", &fake).await?;
    let before = stored(&env.app).await?;
    let audits = scalar(
        &env.app,
        "SELECT COUNT(*) FROM audit_entries WHERE action != 'access.denied'",
    )
    .await?;
    for (name, role) in [
        ("outsider", None),
        ("viewer", Some("viewer")),
        ("operator", Some("operator")),
        ("maintainer", Some("maintainer")),
    ] {
        let (id, cookie) = user(&env.app, name, false).await?;
        if let Some(role) = role {
            member(&env.app, id, project, role).await?;
        }
        for (path, body) in [
            ("/api/v1/channels".to_owned(), wa_body("mine")),
            (
                format!("/api/v1/channels/{channel}"),
                json!({"to": ["+919999999999"]}),
            ),
            (
                format!("/api/v1/channels/{channel}"),
                json!({"access_token": "placeholder-stolen"}),
            ),
            (format!("/api/v1/channels/{channel}/test"), json!({})),
            (format!("/api/v1/channels/{channel}/delete"), json!({})),
        ] {
            let (code, answer) = post(&env.app, &cookie, &path, &body).await?;
            assert!(
                code == StatusCode::FORBIDDEN || code == StatusCode::NOT_FOUND,
                "{name} {path}: {code} {answer}"
            );
            for secret in [WA_TOKEN, "919876541234"] {
                assert!(!answer.contains(secret), "{name}: {answer}");
            }
        }
        let (code, answer) = get(&env.app, &cookie, "/api/v1/channels").await?;
        assert!(
            code == StatusCode::FORBIDDEN || code == StatusCode::NOT_FOUND,
            "{name}: {code}"
        );
        assert!(!answer.contains("919876541234"), "{answer}");
    }
    assert_eq!(stored(&env.app).await?, before, "nothing was changed");
    assert_eq!(fake.count(), 0, "nothing was sent");
    assert_eq!(
        scalar(
            &env.app,
            "SELECT COUNT(*) FROM audit_entries WHERE action != 'access.denied'"
        )
        .await?,
        audits,
        "nothing was recorded"
    );
    done(env.dir)
}

#[tokio::test]
async fn a_whatsapp_channel_is_checked_when_it_is_made_and_when_it_is_changed() -> anyhow::Result<()>
{
    let env = env().await?;
    let fake = FakeChat::start().await?;
    env.app.notify.point_whatsapp_at(&fake.origin)?;
    let twenty: Vec<String> = (0..20).map(|i| format!("+1415555{i:04}")).collect();
    let twenty_one: Vec<String> = (0..21).map(|i| format!("+1415555{i:04}")).collect();
    let edit = |f: &dyn Fn(&mut Value)| {
        let mut b = wa_body("new");
        f(&mut b);
        b
    };
    let refused: Vec<(&str, Value)> = vec![
        (
            "no token",
            edit(&|b| {
                b.as_object_mut().unwrap().remove("access_token");
            }),
        ),
        (
            "no template",
            edit(&|b| {
                b.as_object_mut().unwrap().remove("template");
            }),
        ),
        (
            "no number id",
            edit(&|b| {
                b.as_object_mut().unwrap().remove("phone_number_id");
            }),
        ),
        ("no recipients", edit(&|b| b["to"] = json!([]))),
        (
            "no recipients key",
            edit(&|b| {
                b.as_object_mut().unwrap().remove("to");
            }),
        ),
        (
            "letters in the id",
            edit(&|b| b["phone_number_id"] = json!("12ab5")),
        ),
        ("short id", edit(&|b| b["phone_number_id"] = json!("1234"))),
        (
            "an id that is a path",
            edit(&|b| b["phone_number_id"] = json!("12345/../x")),
        ),
        (
            "upper case template",
            edit(&|b| b["template"] = json!("Millgate")),
        ),
        (
            "a template with a space",
            edit(&|b| b["template"] = json!("run finished")),
        ),
        (
            "a long language",
            edit(&|b| b["language"] = json!("english")),
        ),
        (
            "a lower case region",
            edit(&|b| b["language"] = json!("en_us")),
        ),
        ("no plus", edit(&|b| b["to"] = json!(["919876541234"]))),
        (
            "a leading zero",
            edit(&|b| b["to"] = json!(["+0123456789"])),
        ),
        ("too short", edit(&|b| b["to"] = json!(["+1234567"]))),
        (
            "too long",
            edit(&|b| b["to"] = json!(["+1234567890123456"])),
        ),
        (
            "spaces in a number",
            edit(&|b| b["to"] = json!(["+91 98765 41234"])),
        ),
        (
            "one bad among good",
            edit(&|b| b["to"] = json!([NUMBERS[0], "+1"])),
        ),
        ("twenty-one", edit(&|b| b["to"] = json!(twenty_one))),
        (
            "a token with a space",
            edit(&|b| b["access_token"] = json!("two words")),
        ),
        (
            "a token with a line break",
            edit(&|b| b["access_token"] = json!("one\nline")),
        ),
        (
            "a huge token",
            edit(&|b| b["access_token"] = json!("x".repeat(1025))),
        ),
        (
            "a mail field",
            edit(&|b| b["host"] = json!("smtp.example.com")),
        ),
        (
            "a password",
            edit(&|b| b["password"] = json!("hunter2-smtp-pass-XYZ")),
        ),
        ("a chat address", edit(&|b| b["webhook_url"] = json!(HOOK))),
        (
            "an unknown field",
            edit(&|b| b["url"] = json!("https://evil.example")),
        ),
        ("an unknown kind", edit(&|b| b["kind"] = json!("sms"))),
        (
            "no kind",
            edit(&|b| {
                b.as_object_mut().unwrap().remove("kind");
            }),
        ),
    ];
    for (what, body) in refused {
        let (code, answer) = post(&env.app, &env.admin, "/api/v1/channels", &body).await?;
        // A field the form does not have is refused by the parser, the rest by the checks.
        assert!(
            code == StatusCode::BAD_REQUEST || code == StatusCode::UNPROCESSABLE_ENTITY,
            "{what}: {code} {answer}"
        );
        // What was refused is not repeated in the answer.
        for secret in [WA_TOKEN, "919876541234", "evil.example", "hunter2", "12ab5"] {
            assert!(!answer.contains(secret), "{what}: {answer}");
        }
    }
    // The fields of another kind are refused there too.
    for (kind, extra) in [
        (
            "chat",
            json!({"webhook_url": HOOK, "access_token": WA_TOKEN}),
        ),
        ("chat", json!({"webhook_url": HOOK, "template": "x"})),
        ("email", json!({"template": "x"})),
        ("email", json!({"phone_number_id": WA_ID})),
    ] {
        let mut body = json!({"name": "x", "kind": kind});
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let (code, _) = post(&env.app, &env.admin, "/api/v1/channels", &body).await?;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{kind} {body}");
    }
    assert_eq!(
        scalar(&env.app, "SELECT COUNT(*) FROM notify_channels").await?,
        0
    );

    // Twenty numbers are the most; a repeat is one; the language defaults.
    let mut body = wa_body("full");
    body["to"] = json!(twenty);
    body.as_object_mut().unwrap().remove("language");
    let (code, answer) = post(&env.app, &env.admin, "/api/v1/channels", &body).await?;
    assert_eq!(code, StatusCode::OK, "{answer}");
    let full = serde_json::from_str::<Value>(&answer)?["id"]
        .as_i64()
        .unwrap();
    let (_, listed) = get(&env.app, &env.admin, "/api/v1/channels").await?;
    let listed: Value = serde_json::from_str(&listed)?;
    assert_eq!(listed[0]["language"], "en_US");
    assert_eq!(listed[0]["to"].as_array().unwrap().len(), 20);
    let (code, _) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{full}/delete"),
        &json!({}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);

    let mut body = wa_body("phones");
    body["to"] = json!([NUMBERS[1], NUMBERS[0], NUMBERS[1]]);
    let (code, answer) = post(&env.app, &env.admin, "/api/v1/channels", &body).await?;
    assert_eq!(code, StatusCode::OK, "{answer}");
    let channel = serde_json::from_str::<Value>(&answer)?["id"]
        .as_i64()
        .unwrap();
    let (_, listed) = get(&env.app, &env.admin, "/api/v1/channels").await?;
    let listed: Value = serde_json::from_str(&listed)?;
    let row = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == channel)
        .unwrap();
    assert_eq!(row["kind"], "whatsapp");
    assert_eq!(row["to"], json!([NUMBERS[1], NUMBERS[0]]));
    assert_eq!(row["phone_number_id"], WA_ID);
    // The token is not in the answer, in any spelling.
    let raw = row.to_string();
    for hidden in [WA_TOKEN, "access_token", "secret", "token"] {
        assert!(!raw.contains(hidden), "{hidden} in {raw}");
    }

    // A change names only what changes. The token stays when it is not sent.
    let path = format!("/api/v1/channels/{channel}");
    let before = stored(&env.app).await?;
    for (what, change, code) in [
        (
            "a kind change",
            json!({"kind": "email"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            "another sending number, no token",
            json!({"phone_number_id": "222222222222222"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            "a bad number",
            json!({"to": ["+1"]}),
            StatusCode::BAD_REQUEST,
        ),
        ("no numbers", json!({"to": []}), StatusCode::BAD_REQUEST),
        (
            "a mail field",
            json!({"host": "x.example.com"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            "a bad token",
            json!({"access_token": "a b"}),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let (got, answer) = post(&env.app, &env.admin, &path, &change).await?;
        assert_eq!(got, code, "{what}: {answer}");
        assert!(!answer.contains("2222222"), "{what}: {answer}");
    }
    assert_eq!(
        stored(&env.app).await?,
        before,
        "a refused change changes nothing"
    );
    let (code, _) = post(&env.app, &env.admin, &path, &json!({})).await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    assert_eq!(stored(&env.app).await?, before);
    let (code, _) = post(
        &env.app,
        &env.admin,
        &path,
        &json!({"template": "other_template", "language": "pt_BR", "to": [NUMBERS[2]], "name": "phones 2"}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let after = stored(&env.app).await?;
    assert_ne!(after, before);
    // The sealed token is the same bytes: it was not asked for, and it still opens.
    let hex = |s: &str| s.rsplit('|').next().unwrap().to_owned();
    assert_eq!(hex(&after), hex(&before));
    fake.state.seen.lock().unwrap().clear();
    let (ok, error, _) = press(&env, channel, "success").await?;
    assert!(ok, "{error}");
    {
        let seen = fake.state.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].body["template"]["name"], "other_template");
        assert_eq!(seen[0].body["template"]["language"]["code"], "pt_BR");
        assert_eq!(seen[0].body["to"], digits(NUMBERS[2]));
        assert_eq!(seen[0].authorization, format!("Bearer {WA_TOKEN}"));
    }
    // Another sending number, with the token typed again: sent to the new one.
    let (code, answer) = post(
        &env.app,
        &env.admin,
        &path,
        &json!({"phone_number_id": "222222222222222", "access_token": THIRD_TOKEN}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT, "{answer}");
    assert_ne!(hex(&stored(&env.app).await?), hex(&after));
    fake.state.seen.lock().unwrap().clear();
    let (ok, error, _) = press(&env, channel, "success").await?;
    assert!(ok, "{error}");
    {
        let seen = fake.state.seen.lock().unwrap();
        assert_eq!(
            seen[0].uri,
            format!("/{GRAPH_VERSION}/222222222222222/messages")
        );
        assert_eq!(seen[0].authorization, format!("Bearer {THIRD_TOKEN}"));
    }
    // Only the token, for the same number: allowed.
    let (code, _) = post(
        &env.app,
        &env.admin,
        &path,
        &json!({"access_token": FOURTH_TOKEN}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let (ok, error, _) = press(&env, channel, "success").await?;
    assert!(ok, "{error}");
    assert_eq!(
        fake.state
            .seen
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .authorization,
        format!("Bearer {FOURTH_TOKEN}")
    );
    done(env.dir)
}

#[tokio::test]
async fn the_token_and_the_numbers_stay_out_of_logs_audit_and_errors() -> anyhow::Result<()> {
    let logs = captured_logs();
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let project = add_project(&env.app, "api").await?;
    let channel = wa_channel(&env, "phones", &fake).await?;
    let mut answers = Vec::new();
    answers.push(get(&env.app, &env.admin, "/api/v1/channels").await?);
    let path = format!("/api/v1/channels/{channel}");
    answers.push(
        post(
            &env.app,
            &env.admin,
            &path,
            &json!({"access_token": SECOND_TOKEN}),
        )
        .await?,
    );
    answers.push(
        post(
            &env.app,
            &env.admin,
            &path,
            &json!({"to": [NUMBERS[0], NUMBERS[2]]}),
        )
        .await?,
    );
    answers.push(post(&env.app, &env.admin, &path, &json!({"name": "phones 2"})).await?);
    // Bad input with the token and a number in it.
    let mut bad = wa_body("bad");
    bad["to"] = json!(["+91 98765 41234"]);
    answers.push(post(&env.app, &env.admin, "/api/v1/channels", &bad).await?);
    // Failing sends, with the other side's words (which quote numbers) in them. A change of a
    // channel that is not open to every project drops the choices of the ungranted ones, so the
    // project connects after the changes.
    subscribe(&env, project, channel, "all").await?;
    fake.always(graph(400, 131030));
    answers.push(post(&env.app, &env.admin, &format!("{path}/test"), &json!({})).await?);
    let id = run(&env.app, project, "main", "abc").await?;
    assert!(end(&env.app, id, "failure").await?);
    flush(&env.app).await?;
    answers.push(get(&env.app, &env.admin, "/api/v1/channels").await?);
    let (_, audit) = get(&env.app, &env.admin, "/api/v1/audit").await?;
    answers.push(
        get(
            &env.app,
            &env.admin,
            &format!("/api/v1/projects/{project}/notifications"),
        )
        .await?,
    );
    answers.push(get(&env.app, &env.admin, &format!("/api/v1/projects/{project}")).await?);
    let secrets = [WA_TOKEN, SECOND_TOKEN, CANARY];
    for (code, body) in &answers {
        assert!(
            [
                StatusCode::OK,
                StatusCode::NO_CONTENT,
                StatusCode::BAD_REQUEST
            ]
            .contains(code),
            "{code} {body}"
        );
        for secret in secrets {
            assert!(!body.contains(secret), "{secret} in an answer: {body}");
        }
    }
    // The audit log says what happened and never to whom.
    assert!(audit.contains("notification.channel_added"), "{audit}");
    assert!(audit.contains("whatsapp: phones"), "{audit}");
    assert!(audit.contains("access token"), "{audit}");
    assert!(audit.contains("notification.channel_tested"), "{audit}");
    let outbox_error = text(&env.app, "SELECT error FROM notify_outbox").await?;
    let written = String::from_utf8_lossy(&logs.0.lock().unwrap()).into_owned();
    assert!(
        written.contains("notification.channel_added"),
        "nothing was captured: {written:?}"
    );
    for number in NUMBERS {
        for place in [&audit, &written, &outbox_error] {
            if let Some(at) = place.find(digits(number)) {
                let from = at.saturating_sub(300);
                panic!("{number} in {}", &place[from..(at + 100).min(place.len())]);
            }
        }
        // Nor in what an error shows: masked, only the first two and the last four digits.
        for (_, body) in answers.iter().skip(4).take(2) {
            assert!(!body.contains(digits(number)), "{number} in {body}");
        }
    }
    for secret in secrets {
        assert!(
            !written.contains(secret) && !audit.contains(secret) && !outbox_error.contains(secret)
        );
    }
    // And not in the files of the database.
    drop(env.app.db.acquire().await?);
    let mut looked = 0;
    for entry in std::fs::read_dir(&env.dir)? {
        let path = entry?.path();
        if !path.is_file() {
            continue;
        }
        let bytes = std::fs::read(&path)?;
        for secret in secrets {
            assert!(
                !bytes.windows(secret.len()).any(|w| w == secret.as_bytes()),
                "{secret} in {path:?}"
            );
        }
        if bytes
            .windows(15)
            .any(|w| w == b"notify_channels".as_slice())
        {
            looked += 1;
        }
    }
    assert!(looked >= 1, "nothing was checked");
    // Sealed for this channel and this sending number: it opens for no other.
    let sealed: Vec<u8> = sqlx::query_scalar("SELECT secret FROM notify_channels WHERE id = ?")
        .bind(channel)
        .fetch_one(&env.app.db)
        .await?;
    let config = db::notify::load_config(&env.app.store, &Access::system(), channel)
        .await?
        .unwrap();
    assert!(
        env.app
            .key
            .open(&secret_purpose(channel, &config), &sealed)
            .is_ok()
    );
    let Config::Whatsapp {
        template,
        language,
        to,
        ..
    } = config.clone()
    else {
        panic!("{config:?}");
    };
    let elsewhere = Config::Whatsapp {
        phone_number_id: "999999999999999".into(),
        template,
        language,
        to,
    };
    assert!(
        env.app
            .key
            .open(&secret_purpose(channel, &elsewhere), &sealed)
            .is_err()
    );
    assert!(
        env.app
            .key
            .open(&secret_purpose(channel + 1, &config), &sealed)
            .is_err()
    );
    done(env.dir)
}

#[tokio::test]
async fn a_row_edited_in_the_database_cannot_send_elsewhere_or_open_the_token() -> anyhow::Result<()>
{
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let channel = wa_channel_to(&env, "phones", &fake, &NUMBERS[..1]).await?;
    // The table's own checks refuse a number ID that is not digits, whatever is written.
    for hostile in ["1234@evil.example", "12345/../x", "abcde", "1234"] {
        let refused =
            sqlx::query("UPDATE notify_channels SET whatsapp_phone_number_id = ? WHERE id = ?")
                .bind(hostile)
                .bind(channel)
                .execute(&env.app.db)
                .await;
        assert!(refused.is_err(), "{hostile}");
    }
    // The table refuses a row that is half of two kinds or of none, and values out of range.
    for damage in [
        "UPDATE notify_channels SET whatsapp_phone_number_id = NULL WHERE id = ?",
        "UPDATE notify_channels SET whatsapp_template = NULL WHERE id = ?",
        "UPDATE notify_channels SET whatsapp_language = NULL WHERE id = ?",
        "UPDATE notify_channels SET whatsapp_template = '' WHERE id = ?",
        "UPDATE notify_channels SET whatsapp_language = 'x' WHERE id = ?",
        "UPDATE notify_channels SET chat_hint = 'x' WHERE id = ?",
        "UPDATE notify_channels SET mail_host = 'smtp.example.com' WHERE id = ?",
        "UPDATE notify_channels SET kind = 'chat' WHERE id = ?",
        "UPDATE notify_channels SET kind = 'email' WHERE id = ?",
    ] {
        let refused = sqlx::query(damage).bind(channel).execute(&env.app.db).await;
        assert!(refused.is_err(), "{damage}");
    }
    let chat = chat_channel(&env, "room", &fake).await?;
    let refused = sqlx::query("UPDATE notify_channels SET whatsapp_template = 'x' WHERE id = ?")
        .bind(chat)
        .execute(&env.app.db)
        .await;
    assert!(refused.is_err(), "a chat channel holds no WhatsApp column");
    // Another sending number in the row, with the table's checks passing: the token does not open.
    sqlx::query(
        "UPDATE notify_channels SET whatsapp_phone_number_id = '999999999999999' WHERE id = ?",
    )
    .bind(channel)
    .execute(&env.app.db)
    .await?;
    let before = fake.count();
    let (ok, error, _) = press(&env, channel, "success").await?;
    assert!(!ok);
    assert_eq!(error, UNOPENABLE);
    assert_eq!(fake.count(), before, "nothing was sent");
    // And a number that is not a number, in the list a row holds, is refused when sending.
    sqlx::query("UPDATE notify_channels SET whatsapp_phone_number_id = ? WHERE id = ?")
        .bind(WA_ID)
        .bind(channel)
        .execute(&env.app.db)
        .await?;
    sqlx::query("UPDATE notify_channel_recipients SET address = 'evil@example.com' WHERE notify_channel_id = ?")
        .bind(channel)
        .execute(&env.app.db)
        .await?;
    let (ok, error, _) = press(&env, channel, "success").await?;
    assert!(!ok);
    assert_eq!(error, "a stored recipient is not a phone number");
    assert_eq!(fake.count(), before);
    done(env.dir)
}

#[tokio::test]
async fn a_whatsapp_row_is_a_whole_channel_or_nothing() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let channel = wa_channel(&env, "phones", &fake).await?;
    let row: (String, Option<String>, Option<String>) =
        sqlx::query_as("SELECT kind, chat_hint, mail_host FROM notify_channels WHERE id = ?")
            .bind(channel)
            .fetch_one(&env.app.db)
            .await?;
    assert_eq!(row, ("whatsapp".to_owned(), None, None));
    // Recipients are kept in the typed order, once each whatever the case, as for mail.
    let stored_to: Vec<String> = sqlx::query_scalar(
        "SELECT address FROM notify_channel_recipients WHERE notify_channel_id = ? ORDER BY position",
    )
    .bind(channel)
    .fetch_all(&env.app.db)
    .await?;
    assert_eq!(stored_to, NUMBERS);
    // The deliveries go with the message, and the message with the channel.
    let project = add_project(&env.app, "api").await?;
    subscribe(&env, project, channel, "all").await?;
    let id = run(&env.app, project, "main", "abc").await?;
    assert!(end(&env.app, id, "failure").await?);
    flush(&env.app).await?;
    assert_eq!(
        scalar(&env.app, "SELECT COUNT(*) FROM notify_outbox_deliveries").await?,
        3
    );
    // A hash is 64 characters: the table refuses a number written in its place.
    let message: i64 = scalar(&env.app, "SELECT id FROM notify_outbox").await?;
    let refused = sqlx::query(
        "INSERT INTO notify_outbox_deliveries (notify_outbox_id, recipient_hash) VALUES (?, ?)",
    )
    .bind(message)
    // The statement is logged and the values are not: a number stays out of the log.
    .bind(NUMBERS[0])
    .execute(&env.app.db)
    .await;
    assert!(refused.is_err());
    let (code, _) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{channel}/delete"),
        &json!({}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    assert_eq!(
        scalar(&env.app, "SELECT COUNT(*) FROM notify_outbox_deliveries").await?,
        0
    );
    assert_eq!(
        scalar(&env.app, "SELECT COUNT(*) FROM notify_channel_recipients").await?,
        0
    );
    done(env.dir)
}
