use super::access_tests::{member, user};
use super::tests::{form, test_app};
use super::*;
use anyhow::{Context, ensure};
use axum::body::Body;
use axum::http::{Request, header};
use serde_json::{Value, json};
use tower::ServiceExt;

const PIPELINE: &str = "steps: [{name: build, image: 'alpine:3', run: make}]";

/// Bob is an operator of project 1 and has nothing to do with project 2. Each has one run,
/// and a token of bob's of each scope.
async fn world() -> anyhow::Result<(App, std::path::PathBuf, String, String)> {
    let (app, dir) = test_app().await?;
    app.tokens.relax();
    let (bob_id, bob) = user(&app, "bob", false).await?;
    for name in ["mine", "secret"] {
        fixtures::project(&app.db, name, "https://example.com/r", "", PIPELINE).await?;
    }
    member(&app, bob_id, 1, "operator").await?;
    for project in [1, 2] {
        queue::create(&app, project).await?.context("no run")?;
    }
    let mut tokens = Vec::new();
    for scope in ["read", "write"] {
        let body = json!({"name": scope, "scope": scope, "expires_in_days": 90});
        let (code, made) = send(&app, form("/api/v1/tokens", &bob, body.to_string())?).await?;
        ensure!(code == StatusCode::OK, "{code} {made}");
        tokens.push(made["token"].as_str().context("no token")?.to_owned());
    }
    let write = tokens.pop().context("two")?;
    let read = tokens.pop().context("two")?;
    Ok((app, dir, read, write))
}

async fn send(app: &App, request: Request<Body>) -> anyhow::Result<(StatusCode, Value)> {
    let response = router(app.clone()).oneshot(request).await?;
    let code = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await?;
    Ok((code, serde_json::from_slice(&bytes).unwrap_or(Value::Null)))
}

/// A `POST /mcp` as an older client makes it, with what headers are given.
fn post(token: &str, headers: &[(&str, &str)], body: &str) -> anyhow::Result<Request<Body>> {
    let mut request = Request::post("/mcp")
        .header(header::HOST, "ci.example")
        .header(header::CONTENT_TYPE, "application/json");
    if !token.is_empty() {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    Ok(request.body(Body::from(body.to_owned()))?)
}

async fn rpc(app: &App, token: &str, method: &str, params: Value) -> anyhow::Result<Value> {
    let body = json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params});
    let (code, answer) = send(app, post(token, &[], &body.to_string())?).await?;
    ensure!(code == StatusCode::OK, "{code} {answer}");
    Ok(answer)
}

/// What a tool said: its structured content, or the message of its failure.
async fn tool(
    app: &App,
    token: &str,
    name: &str,
    args: Value,
) -> anyhow::Result<Result<Value, String>> {
    let params = json!({"name": name, "arguments": args});
    let answer = rpc(app, token, "tools/call", params).await?;
    let result = &answer["result"];
    ensure!(result.is_object(), "{answer}");
    Ok(if result["isError"] == true {
        Err(result["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned())
    } else {
        Ok(result["structuredContent"].clone())
    })
}

fn names(answer: &Value) -> Vec<String> {
    let tools = answer["result"]["tools"].as_array().into_iter().flatten();
    tools
        .filter_map(|t| t["name"].as_str().map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn it_speaks_the_protocol_new_and_old() -> anyhow::Result<()> {
    let (app, dir, read, _) = world().await?;

    // The current revision: headers that match the body, and no handshake.
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
    });
    let modern = async |method: &str, params: Value, headers: &[(&str, &str)]| {
        let mut params = params;
        params["_meta"] = meta.clone();
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        send(&app, post(&read, headers, &body.to_string())?).await
    };
    let version = ("mcp-protocol-version", "2026-07-28");
    let (code, found) = modern(
        "server/discover",
        json!({}),
        &[version, ("mcp-method", "server/discover")],
    )
    .await?;
    assert_eq!(code, StatusCode::OK, "{found}");
    assert_eq!(found["result"]["supportedVersions"], json!(["2026-07-28"]));
    assert_eq!(found["result"]["resultType"], "complete");
    let call = json!({"name": "list_projects", "arguments": {}});
    let headers = [
        version,
        ("mcp-method", "tools/call"),
        ("mcp-name", "list_projects"),
    ];
    let (code, listed) = modern("tools/call", call.clone(), &headers).await?;
    assert_eq!(code, StatusCode::OK, "{listed}");
    assert_eq!(listed["result"]["resultType"], "complete");
    let (code, refused) = modern(
        "tools/call",
        call,
        &[
            version,
            ("mcp-method", "tools/call"),
            ("mcp-name", "get_run"),
        ],
    )
    .await?;
    assert_eq!(
        (code, &refused["error"]["code"]),
        (StatusCode::BAD_REQUEST, &json!(-32020))
    );
    let (code, refused) = modern("tools/list", json!({}), &[("mcp-method", "tools/list")]).await?;
    assert_eq!(
        (code, &refused["error"]["code"]),
        (StatusCode::BAD_REQUEST, &json!(-32020))
    );
    let (code, refused) = modern(
        "nothing/here",
        json!({}),
        &[version, ("mcp-method", "nothing/here")],
    )
    .await?;
    assert_eq!(
        (code, &refused["error"]["code"]),
        (StatusCode::NOT_FOUND, &json!(-32601))
    );
    let old = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
    let (code, refused) = send(
        &app,
        post(&read, &[("mcp-protocol-version", "1999-01-01")], old)?,
    )
    .await?;
    assert_eq!(
        (code, &refused["error"]["code"]),
        (StatusCode::BAD_REQUEST, &json!(-32022))
    );

    // An older client: initialize, a notification, and no headers of the new kind.
    let hello = rpc(
        &app,
        &read,
        "initialize",
        json!({"protocolVersion": "2025-06-18"}),
    )
    .await?;
    assert_eq!(hello["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(hello["result"]["serverInfo"]["name"], "flowgrid");
    assert!(hello["result"].get("resultType").is_none());
    let hello = rpc(
        &app,
        &read,
        "initialize",
        json!({"protocolVersion": "2030-01-01"}),
    )
    .await?;
    assert_eq!(hello["result"]["protocolVersion"], "2025-11-25");
    let note = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    assert_eq!(
        send(&app, post(&read, &[], note)?).await?.0,
        StatusCode::ACCEPTED
    );
    assert_eq!(
        rpc(&app, &read, "nothing/here", json!({})).await?["error"]["code"],
        -32601
    );
    let unknown = rpc(
        &app,
        &read,
        "tools/call",
        json!({"name": "delete_everything"}),
    )
    .await?;
    assert_eq!(unknown["error"]["code"], -32602);
    let (code, refused) = send(&app, post(&read, &[], "not json")?).await?;
    assert_eq!(
        (code, &refused["error"]["code"]),
        (StatusCode::BAD_REQUEST, &json!(-32700))
    );

    // Who may talk to it.
    assert_eq!(
        send(&app, post("", &[], old)?).await?.0,
        StatusCode::UNAUTHORIZED
    );
    let bad = format!("fgt_{}_{}", "0".repeat(12), "0".repeat(64));
    assert_eq!(
        send(&app, post(&bad, &[], old)?).await?.0,
        StatusCode::UNAUTHORIZED
    );
    let (_, cookie) = user(&app, "carol", false).await?;
    // Signed in on this very origin, and still refused: a page does not speak MCP.
    let headers = [
        ("cookie", cookie.as_str()),
        ("sec-fetch-site", "same-origin"),
    ];
    let request = post("", &headers, old)?;
    assert_eq!(
        send(&app, request).await?.0,
        StatusCode::UNAUTHORIZED,
        "a session"
    );
    for (origin, expected) in [
        ("https://evil.example", StatusCode::FORBIDDEN),
        ("https://ci.example", StatusCode::OK),
    ] {
        let request = post(&read, &[("origin", origin)], old)?;
        assert_eq!(send(&app, request).await?.0, expected, "{origin}");
    }
    let get = Request::get("/mcp")
        .header(header::AUTHORIZATION, format!("Bearer {read}"))
        .body(Body::empty())?;
    assert_eq!(send(&app, get).await?.0, StatusCode::METHOD_NOT_ALLOWED);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn the_tools_do_what_the_token_may_and_no_more() -> anyhow::Result<()> {
    let (app, dir, read, write) = world().await?;
    let secret = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";
    logs::append(
        &app,
        1,
        1,
        0,
        format!("\u{1b}[31mbuilding\u{1b}[0m\nTOKEN={secret}\nerror: no\n").as_bytes(),
        &Default::default(),
    )
    .await?;

    let listed = rpc(&app, &read, "tools/list", json!({})).await?;
    assert_eq!(
        names(&listed),
        [
            "list_projects",
            "list_runs",
            "get_run",
            "get_run_timing",
            "read_step_log"
        ]
    );
    let listed = rpc(&app, &write, "tools/list", json!({})).await?;
    assert_eq!(names(&listed)[5..], ["start_run", "cancel_run"]);

    // Only what bob is in, and no difference between "not yours" and "not there".
    let got = tool(&app, &read, "list_projects", json!({}))
        .await?
        .map_err(anyhow::Error::msg)?;
    assert_eq!(got["projects"].as_array().map(Vec::len), Some(1));
    assert_eq!(got["projects"][0]["role"], "viewer");
    for (name, not_mine, not_there) in [
        (
            "list_runs",
            json!({"project_id": 2}),
            json!({"project_id": 9}),
        ),
        ("get_run", json!({"run_id": 2}), json!({"run_id": 9})),
        (
            "get_run",
            json!({"project_id": 2, "number": 1}),
            json!({"project_id": 1, "number": 9}),
        ),
        ("get_run_timing", json!({"run_id": 2}), json!({"run_id": 9})),
        (
            "read_step_log",
            json!({"run_id": 2, "step": 1}),
            json!({"run_id": 9, "step": 1}),
        ),
        ("cancel_run", json!({"run_id": 2}), json!({"run_id": 9})),
        (
            "start_run",
            json!({"project_id": 2}),
            json!({"project_id": 9}),
        ),
    ] {
        let a = tool(&app, &write, name, not_mine).await?;
        let b = tool(&app, &write, name, not_there).await?;
        assert_eq!(a, Err("not found".to_owned()), "{name}");
        assert_eq!(a, b, "{name}");
    }

    let runs = tool(&app, &read, "list_runs", json!({"project_id": 1}))
        .await?
        .map_err(anyhow::Error::msg)?;
    assert_eq!(runs["runs"][0]["run_id"], 1);
    let run = tool(
        &app,
        &read,
        "get_run",
        json!({"project_id": 1, "number": 1}),
    )
    .await?
    .map_err(anyhow::Error::msg)?;
    assert_eq!(run["run_id"], 1);
    assert_eq!(run["steps"][1]["name"], "build");
    assert!(!run.to_string().contains("building"), "{run}");
    let timing = tool(&app, &read, "get_run_timing", json!({"run_id": 1}))
        .await?
        .map_err(anyhow::Error::msg)?;
    assert!(timing["queue"].is_object(), "{timing}");
    let log = tool(
        &app,
        &read,
        "read_step_log",
        json!({"run_id": 1, "step": 1}),
    )
    .await?
    .map_err(anyhow::Error::msg)?;
    let text = log["text"].as_str().context("no text")?;
    assert!(text.starts_with("1: building\n2: TOKEN="), "{text}");
    assert!(!text.contains(secret) && !text.contains('\u{1b}'));
    let args = json!({"run_id": 1, "step": 1, "search": "ERROR"});
    let log = tool(&app, &read, "read_step_log", args)
        .await?
        .map_err(anyhow::Error::msg)?;
    assert_eq!(log["text"], "3: error: no");

    // Only so many logs are gone through at once: the next one waits its turn.
    let turns = app.limits.redacting.clone().acquire_many_owned(2).await?;
    let args = json!({"run_id": 1, "step": 1});
    let waiting = tool(&app, &read, "read_step_log", args);
    tokio::pin!(waiting);
    let soon = std::time::Duration::from_millis(300);
    assert!(tokio::time::timeout(soon, &mut waiting).await.is_err());
    drop(turns);
    waiting.await?.map_err(anyhow::Error::msg)?;

    // A read token changes nothing, and the tools take no other arguments.
    for (name, args) in [
        ("start_run", json!({"project_id": 1})),
        ("cancel_run", json!({"run_id": 1})),
    ] {
        let no = tool(&app, &read, name, args).await?;
        assert!(no.is_err_and(|e| e.contains("write scope")), "{name}");
    }
    let no = tool(
        &app,
        &write,
        "start_run",
        json!({"project_id": 1, "branch": "x"}),
    )
    .await?;
    assert_eq!(no, Err("Unknown argument: branch".to_owned()));

    // A write token starts and cancels, and both are in the audit log.
    let started = tool(&app, &write, "start_run", json!({"project_id": 1}))
        .await?
        .map_err(anyhow::Error::msg)?;
    assert_eq!(
        (&started["number"], &started["state"]),
        (&json!(2), &json!("queued"))
    );
    let id = started["run_id"].clone();
    let gone = tool(&app, &write, "cancel_run", json!({"run_id": id}))
        .await?
        .map_err(anyhow::Error::msg)?;
    assert_eq!(
        (&gone["state"], &gone["cancelled"]),
        (&json!("cancelled"), &json!(true))
    );
    let again = tool(&app, &write, "cancel_run", json!({"run_id": id}))
        .await?
        .map_err(anyhow::Error::msg)?;
    assert_eq!(
        (&again["state"], &again["cancelled"]),
        (&json!("cancelled"), &json!(false))
    );
    let actions: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM audit_entries WHERE action LIKE 'run.%' ORDER BY id",
    )
    .fetch_all(&app.db)
    .await?;
    assert_eq!(actions, ["run.triggered", "run.cancel_requested"]);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
