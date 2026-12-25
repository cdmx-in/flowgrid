//! The guard: every route that changes state says what it writes to the audit log, or why
//! it writes nothing. A route another branch adds fails the first test until it is listed, and
//! the second test proves each listed route by calling it.

use super::*;
use crate::server::poll_tests::fake;
use crate::server::routes;
use crate::server::tests::{log_in, test_app_at};
use axum::http::Method;
use std::collections::{BTreeMap, BTreeSet};

enum Cover {
    /// The route writes an audit entry with this action id.
    Audit(&'static str),
    /// It writes an entry with this action id, and the tests of the part that owns the route
    /// (single sign-on, tokens, notifications, Bitbucket, Jenkins, log shipping) drive it.
    Elsewhere(&'static str),
    /// It writes none, for this reason.
    Exempt(&'static str),
}
use Cover::{Audit, Elsewhere, Exempt};

/// Every route that is not a plain read, in the order of `routes()`. `GET /github/created`
/// is here too: it registers the GitHub app, whatever method GitHub redirects with.
const TABLE: &[(&str, &str, Cover)] = &[
    ("GET", "/github/created", Audit("github.app_connected")),
    ("POST", "/api/v1/login", Audit("auth.login")),
    ("POST", "/api/v1/logout", Audit("auth.logout")),
    ("POST", "/api/v1/setup", Audit("auth.setup_completed")),
    ("POST", "/api/v1/password", Audit("auth.password_changed")),
    ("POST", "/api/v1/users", Audit("user.created")),
    ("POST", "/api/v1/users/{id}", Audit("user.disabled")),
    ("POST", "/api/v1/users/{id}/access", Audit("member.added")),
    (
        "POST",
        "/api/v1/audit/verify",
        Exempt(
            "a check, not a change: it moves the record of how far the chain was verified, a break becomes the entry audit.chain_broken, and a sound chain is the event audit.verified",
        ),
    ),
    ("POST", "/api/v1/audit/export", Audit("audit.exported")),
    (
        "POST",
        "/api/v1/settings/logs",
        Audit("settings.log_retention_changed"),
    ),
    ("POST", "/api/v1/projects", Audit("project.created")),
    (
        "POST",
        "/api/v1/projects/{id}/settings",
        Audit("project.updated"),
    ),
    (
        "POST",
        "/api/v1/pipeline/validate",
        Exempt("parses the text it is sent and stores nothing"),
    ),
    (
        "POST",
        "/api/v1/projects/{id}/pipeline",
        Audit("project.pipeline_changed"),
    ),
    (
        "POST",
        "/api/v1/projects/{id}/pipeline/validate",
        Exempt("parses the text it is sent and stores nothing"),
    ),
    ("POST", "/api/v1/registries", Audit("registry.created")),
    (
        "POST",
        "/api/v1/registries/{id}",
        Audit("registry.replaced"),
    ),
    (
        "POST",
        "/api/v1/registries/{id}/grants",
        Audit("registry.granted"),
    ),
    (
        "POST",
        "/api/v1/registries/{id}/grants/{project}/delete",
        Audit("registry.revoked"),
    ),
    (
        "POST",
        "/api/v1/registries/{id}/delete",
        Audit("registry.deleted"),
    ),
    (
        "POST",
        "/api/v1/projects/{id}/secrets",
        Audit("secret.created"),
    ),
    (
        "POST",
        "/api/v1/projects/{id}/secrets/{name}/delete",
        Audit("secret.deleted"),
    ),
    ("POST", "/api/v1/projects/{id}/runs", Audit("run.triggered")),
    (
        "POST",
        "/api/v1/runs/{id}/cancel",
        Audit("run.cancel_requested"),
    ),
    (
        "POST",
        "/api/v1/runs/{id}/steps/{idx}/artifact/delete",
        Audit("artifact.deleted"),
    ),
    (
        "POST",
        "/api/v1/ai/settings",
        Elsewhere("ai.settings_changed"),
    ),
    ("POST", "/api/v1/ai/test", Elsewhere("ai.tested")),
    // Its tools start and cancel through the same handlers as the REST API.
    ("POST", "/mcp", Elsewhere("run.triggered")),
    ("POST", "/api/v1/runs/{id}/explain", Elsewhere("ai.asked")),
    (
        "POST",
        "/api/v1/runners/token",
        Audit("runner.token_created"),
    ),
    ("POST", "/api/v1/runners/{id}/pause", Audit("runner.paused")),
    (
        "POST",
        "/api/v1/runners/{id}/resume",
        Audit("runner.resumed"),
    ),
    (
        "POST",
        "/api/v1/runners/{id}/revoke",
        Audit("runner.revoked"),
    ),
    (
        "POST",
        "/api/v1/runners/{id}/projects",
        Audit("runner.scope_changed"),
    ),
    (
        "POST",
        "/api/v1/github/connect",
        Audit("github.connect_started"),
    ),
    (
        "POST",
        "/api/v1/github/projects",
        Audit("project.github_connected"),
    ),
    (
        "POST",
        "/api/v1/sso/providers",
        Elsewhere("sso.provider_created"),
    ),
    (
        "POST",
        "/api/v1/sso/providers/{id}",
        Elsewhere("sso.provider_updated"),
    ),
    (
        "POST",
        "/api/v1/sso/providers/{id}/delete",
        Elsewhere("sso.provider_deleted"),
    ),
    (
        "POST",
        "/api/v1/sso/providers/{id}/check",
        Exempt("reads the provider's discovery document and changes nothing"),
    ),
    (
        "POST",
        "/api/v1/sso/identities/{id}/unlink",
        Elsewhere("user.sso_unlinked"),
    ),
    (
        "POST",
        "/api/v1/settings/signin",
        Elsewhere("settings.signin_changed"),
    ),
    (
        "POST",
        "/api/v1/users/{id}/sessions/revoke_all",
        Elsewhere("session.all_revoked"),
    ),
    (
        "POST",
        "/api/v1/users/{id}/sessions/{session}/revoke",
        Elsewhere("session.revoked"),
    ),
    (
        "POST",
        "/api/v1/account/sessions/revoke_others",
        Elsewhere("session.others_revoked"),
    ),
    (
        "POST",
        "/api/v1/account/sessions/{id}/revoke",
        Elsewhere("session.revoked"),
    ),
    ("POST", "/api/v1/tokens", Elsewhere("token.created")),
    (
        "POST",
        "/api/v1/tokens/{id}/revoke",
        Elsewhere("token.revoked"),
    ),
    (
        "POST",
        "/api/v1/tokens/revoke-all",
        Elsewhere("token.revoked_all"),
    ),
    (
        "POST",
        "/api/v1/admin/tokens/{id}/revoke",
        Elsewhere("token.revoked"),
    ),
    (
        "POST",
        "/api/v1/admin/api-settings",
        Elsewhere("token.no_expiry_allowed"),
    ),
    (
        "POST",
        "/api/v1/jenkins/connections",
        Elsewhere("jenkins.connection_added"),
    ),
    (
        "POST",
        "/api/v1/jenkins/test",
        Elsewhere("jenkins.connection_tested"),
    ),
    (
        "POST",
        "/api/v1/jenkins/connections/{id}/remove",
        Elsewhere("jenkins.connection_removed"),
    ),
    (
        "POST",
        "/api/v1/jenkins/connections/{id}/scan/cancel",
        Elsewhere("jenkins.scan_cancelled"),
    ),
    (
        "POST",
        "/api/v1/jenkins/connections/{id}/scan",
        Elsewhere("jenkins.scan_started"),
    ),
    (
        "POST",
        "/api/v1/jenkins/connections/{id}/import",
        Elsewhere("jenkins.imported"),
    ),
    (
        "POST",
        "/api/v1/jenkins/jobs/{id}/draft",
        Elsewhere("jenkins.draft_changed"),
    ),
    (
        "POST",
        "/api/v1/channels",
        Elsewhere("notification.channel_added"),
    ),
    (
        "POST",
        "/api/v1/channels/{id}",
        Elsewhere("notification.channel_changed"),
    ),
    (
        "POST",
        "/api/v1/channels/{id}/delete",
        Elsewhere("notification.channel_deleted"),
    ),
    (
        "POST",
        "/api/v1/channels/{id}/test",
        Elsewhere("notification.channel_tested"),
    ),
    (
        "POST",
        "/api/v1/projects/{id}/notifications",
        Elsewhere("notification.project_subscribed"),
    ),
    (
        "POST",
        "/api/v1/bitbucket/connect",
        Elsewhere("bitbucket.connected"),
    ),
    (
        "POST",
        "/api/v1/bitbucket/projects",
        Elsewhere("project.created"),
    ),
    (
        "POST",
        "/api/v1/bitbucket/clone-token",
        Elsewhere("bitbucket.clone_token_set"),
    ),
    (
        "POST",
        "/api/v1/bitbucket/clone-fallback",
        Elsewhere("bitbucket.clone_fallback_accepted"),
    ),
    (
        "POST",
        "/api/v1/projects/{id}/connect",
        Elsewhere("project.connected"),
    ),
    (
        "POST",
        "/api/v1/projects/{id}/disconnect",
        Elsewhere("project.disconnected"),
    ),
    (
        "POST",
        "/api/v1/hooks/{key}",
        Exempt(
            "a forge's delivery: the signature is its credential, and what it starts is the event run.created, not a change anyone configured",
        ),
    ),
    (
        "POST",
        "/api/v1/shipping/settings",
        Elsewhere("log_shipping.settings_changed"),
    ),
    (
        "POST",
        "/api/v1/shipping/switch",
        Elsewhere("log_shipping.switched"),
    ),
    (
        "POST",
        "/api/v1/shipping/reset",
        Elsewhere("log_shipping.reset"),
    ),
    (
        "POST",
        "/api/v1/shipping/test",
        Elsewhere("log_shipping.tested"),
    ),
    (
        "POST",
        "/api/v1/shipping/inspect",
        Exempt("looks at the OpenSearch cluster and changes nothing"),
    ),
    (
        "POST",
        "/api/v1/shipping/template",
        Elsewhere("log_shipping.template_installed"),
    ),
    (
        "POST",
        "/api/v1/shipping/retention",
        Elsewhere("log_shipping.retention_set"),
    ),
    (
        "POST",
        "/api/v1/shipping/index",
        Elsewhere("log_shipping.index_created"),
    ),
    (
        "POST",
        "/api/v1/shipping/test-event",
        Elsewhere("log_shipping.test_event_sent"),
    ),
    (
        "POST",
        "/api/v1/shipping/test-event/remove",
        Elsewhere("log_shipping.test_event_removed"),
    ),
    (
        "POST",
        "/api/v1/runner/register",
        Audit("runner.registered"),
    ),
    (
        "POST",
        "/api/v1/runner/claim",
        Exempt(
            "a run going from queued to running is the event run.started, not a change a person made",
        ),
    ),
    (
        "POST",
        "/api/v1/runner/heartbeat",
        Exempt("renews leases and changes nothing anyone configured"),
    ),
    (
        "POST",
        "/api/v1/runner/runs/{id}/steps/{idx}/report",
        Exempt("what a scanner found in a run the runner holds; the verdict is the run's end"),
    ),
    ("POST", "/api/v1/runs/{id}/rerun", Audit("run.triggered")),
    (
        "POST",
        "/api/v1/projects/{id}/findings/{finding}/exception",
        Audit("finding.excepted"),
    ),
    (
        "POST",
        "/api/v1/projects/{id}/findings/{finding}/exception/remove",
        Audit("finding.exception_removed"),
    ),
    (
        "POST",
        "/api/v1/projects/{id}/findings/{finding}/rating",
        Audit("finding.rated"),
    ),
    (
        "POST",
        "/api/v1/runner/runs/{id}/steps/{idx}/log",
        Exempt("log chunks: many, small, and not a change of anything but the log"),
    ),
    (
        "POST",
        "/api/v1/runner/runs/{id}/steps/{idx}",
        Exempt("a step's state inside a run the runner holds; how the run ended is an event"),
    ),
    (
        "POST",
        "/api/v1/runner/runs/{id}/steps/{idx}/artifact",
        Exempt("the files a step of a held run leaves: output of the run, as its log is"),
    ),
    (
        "POST",
        "/api/v1/runner/runs/{id}/finish",
        Exempt(
            "how a run ended is the event run.succeeded, run.failed and the like, written by the queue",
        ),
    ),
];

fn key(method: &str, path: &str) -> String {
    format!("{method} {path}")
}

#[test]
fn every_route_that_changes_state_declares_what_it_audits() {
    let table: BTreeMap<String, &Cover> = TABLE.iter().map(|(m, p, c)| (key(m, p), c)).collect();
    assert_eq!(table.len(), TABLE.len(), "a route is listed twice");
    let mut routed = BTreeSet::new();
    for (method, path, ..) in routes() {
        routed.insert(key(method.as_str(), path));
        if method != Method::GET {
            assert!(
                table.contains_key(&key(method.as_str(), path)),
                "{method} {path} changes state: list it in tests/guard.rs with the audit action \
                 it writes (Audit), or with the reason it writes none (Exempt)"
            );
        }
    }
    for (k, cover) in &table {
        assert!(routed.contains(k), "{k} is listed but is no route");
        match cover {
            Audit(action) | Elsewhere(action) => assert!(
                super::super::registry::find(super::super::types::Stream::Audit, action).is_some(),
                "{k}: {action} is not a registered audit action"
            ),
            Exempt(reason) => assert!(reason.split_whitespace().count() >= 4, "{k}: say why"),
        }
    }
}

/// Calls the route, and says whether an entry with `action` came of it.
async fn proves(
    app: &App,
    proven: &mut BTreeSet<String>,
    route: &str,
    action: &str,
    request: Request<Body>,
) -> anyhow::Result<()> {
    let before = count(app, "SELECT head_id FROM audit_chain").await?;
    let (code, _, body) = call(app, request).await?;
    anyhow::ensure!(
        code.is_success() || code.is_redirection(),
        "{route} answered {code}: {body}"
    );
    let after = count(
        app,
        &format!("SELECT COUNT(*) FROM audit_entries WHERE id > {before} AND action = '{action}'"),
    )
    .await?;
    anyhow::ensure!(after >= 1, "{route} wrote no {action}");
    proven.insert(route.to_owned());
    Ok(())
}

#[tokio::test]
async fn every_audited_route_writes_the_entry_it_declares() -> anyhow::Result<()> {
    let fake = fake::start().await?;
    fake.data.lock().unwrap().repos.insert(1, "o/r1".into());
    let (app, dir) = test_app_at(&fake.url).await?;
    let mut proven = BTreeSet::new();

    // Setup and the first sign-in, as the browser does them.
    let admin = log_in(&app, "").await?;
    for (route, action) in [
        ("POST /api/v1/setup", "auth.setup_completed"),
        ("POST /api/v1/login", "auth.login"),
    ] {
        assert!(
            count(
                &app,
                &format!("SELECT COUNT(*) FROM audit_entries WHERE action = '{action}'")
            )
            .await?
                >= 1
        );
        proven.insert(route.to_owned());
    }
    macro_rules! prove {
        ($route:expr, $action:expr, $request:expr) => {
            proves(&app, &mut proven, $route, $action, $request).await?
        };
    }

    prove!(
        "POST /api/v1/users",
        "user.created",
        post(
            "/api/v1/users",
            &admin,
            &json!({"email": "raj@example.com", "password": "raj has a long password"})
        )
    );
    prove!(
        "POST /api/v1/projects",
        "project.created",
        post(
            "/api/v1/projects",
            &admin,
            &json!({"name": "api", "repo_url": "https://example.com/r", "labels": "linux", "pipeline": PIPELINE})
        )
    );
    prove!(
        "POST /api/v1/projects/{id}/settings",
        "project.updated",
        post(
            "/api/v1/projects/1/settings",
            &admin,
            &json!({"name": "api-server"})
        )
    );
    let edited = PIPELINE.replace("make", "make test");
    prove!(
        "POST /api/v1/projects/{id}/pipeline",
        "project.pipeline_changed",
        post(
            "/api/v1/projects/1/pipeline",
            &admin,
            &json!({"source": edited, "base": auth::hash_token(PIPELINE)})
        )
    );
    prove!(
        "POST /api/v1/projects/{id}/secrets",
        "secret.created",
        post(
            "/api/v1/projects/1/secrets",
            &admin,
            &json!({"name": "NPM_TOKEN", "value": "a-long-enough-value", "only": []})
        )
    );
    prove!(
        "POST /api/v1/projects/{id}/secrets/{name}/delete",
        "secret.deleted",
        post(
            "/api/v1/projects/1/secrets/NPM_TOKEN/delete",
            &admin,
            &json!({})
        )
    );
    let login =
        json!({"registry": "ghcr.io", "username": "bot", "password": "a-long-enough-token"});
    prove!(
        "POST /api/v1/registries",
        "registry.created",
        post("/api/v1/registries", &admin, &login)
    );
    prove!(
        "POST /api/v1/registries/{id}",
        "registry.replaced",
        post(
            "/api/v1/registries/1",
            &admin,
            &json!({"username": "bot", "password": "another-long-enough-token"})
        )
    );
    prove!(
        "POST /api/v1/registries/{id}/grants",
        "registry.granted",
        post(
            "/api/v1/registries/1/grants",
            &admin,
            &json!({"project_id": 1, "pull": "acme/*"})
        )
    );
    prove!(
        "POST /api/v1/registries/{id}/grants/{project}/delete",
        "registry.revoked",
        post("/api/v1/registries/1/grants/1/delete", &admin, &json!({}))
    );
    prove!(
        "POST /api/v1/registries/{id}/delete",
        "registry.deleted",
        post("/api/v1/registries/1/delete", &admin, &json!({}))
    );
    prove!(
        "POST /api/v1/users/{id}/access",
        "member.added",
        post(
            "/api/v1/users/2/access",
            &admin,
            &json!({"project_id": 1, "role": "viewer"})
        )
    );
    prove!(
        "POST /api/v1/projects/{id}/runs",
        "run.triggered",
        post("/api/v1/projects/1/runs", &admin, &json!({}))
    );
    prove!(
        "POST /api/v1/runs/{id}/cancel",
        "run.cancel_requested",
        post("/api/v1/runs/1/cancel", &admin, &json!({}))
    );
    // A check that ended, and a finding of it.
    for sql in [
        "INSERT INTO runs (id, project_id, number, state, kind, sha, gate, pool, created_at)
         VALUES (900, 1, 900, 'failure', 'manual', '', 'security', 'security', 0)",
        "INSERT INTO findings (id, project_id, fingerprint, tool, rule_name, severity, path, title,
                               first_seen_at, last_seen_at)
         VALUES (1, 1, 'f', 'semgrep', 'rule', 'high', 'a.py', 'title', 1, 1)",
    ] {
        let sql = sql.replace("'f',", &format!("'{}',", "f".repeat(64)));
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&app.db)
            .await?;
    }
    prove!(
        "POST /api/v1/runs/{id}/rerun",
        "run.triggered",
        post("/api/v1/runs/900/rerun", &admin, &json!({}))
    );
    prove!(
        "POST /api/v1/projects/{id}/findings/{finding}/exception",
        "finding.excepted",
        post(
            "/api/v1/projects/1/findings/1/exception",
            &admin,
            &json!({"reason": "accepted until the fix is out", "days": 30})
        )
    );
    prove!(
        "POST /api/v1/projects/{id}/findings/{finding}/exception/remove",
        "finding.exception_removed",
        post(
            "/api/v1/projects/1/findings/1/exception/remove",
            &admin,
            &json!({})
        )
    );
    sqlx::query("UPDATE findings SET ai_verdict = 'real' WHERE id = 1")
        .execute(&app.db)
        .await?;
    prove!(
        "POST /api/v1/projects/{id}/findings/{finding}/rating",
        "finding.rated",
        post(
            "/api/v1/projects/1/findings/1/rating",
            &admin,
            &json!({"right": true})
        )
    );
    // Kept files of the run's checkout, as if a runner had left them.
    sqlx::query(
        "INSERT INTO artifacts (run_id, step_index, name, sha256, size, created_at) \
         VALUES (1, 0, 'checkout', ?, 1, 0)",
    )
    .bind("0".repeat(64))
    .execute(&app.db)
    .await?;
    prove!(
        "POST /api/v1/runs/{id}/steps/{idx}/artifact/delete",
        "artifact.deleted",
        post("/api/v1/runs/1/steps/0/artifact/delete", &admin, &json!({}))
    );
    prove!(
        "POST /api/v1/users/{id}",
        "user.disabled",
        post("/api/v1/users/2", &admin, &json!({"disabled": true}))
    );

    // A runner: a token, its registration, and the things an admin does to it.
    let token = {
        let (code, answer, _) =
            call(&app, post("/api/v1/runners/token", &admin, &json!({}))).await?;
        assert_eq!(code, StatusCode::OK);
        proven.insert("POST /api/v1/runners/token".to_owned());
        assert_eq!(
            last(&app, "runner.token_created").await?.actor_name,
            "admin@example.com"
        );
        answer["token"].as_str().unwrap_or_default().to_owned()
    };
    let register = Request::builder()
        .method("POST")
        .uri("/api/v1/runner/register")
        .header("content-type", "application/json")
        .header("flowgrid-protocol", crate::protocol::VERSION.to_string())
        .body(Body::from(
            json!({"token": token, "name": "build-01", "labels": [], "capacity": 1}).to_string(),
        ))?;
    prove!(
        "POST /api/v1/runner/register",
        "runner.registered",
        register
    );
    prove!(
        "POST /api/v1/runners/{id}/pause",
        "runner.paused",
        post("/api/v1/runners/1/pause", &admin, &json!({}))
    );
    prove!(
        "POST /api/v1/runners/{id}/resume",
        "runner.resumed",
        post("/api/v1/runners/1/resume", &admin, &json!({}))
    );
    prove!(
        "POST /api/v1/runners/{id}/projects",
        "runner.scope_changed",
        post(
            "/api/v1/runners/1/projects",
            &admin,
            &json!({"restricted": true, "projects": [1]})
        )
    );
    prove!(
        "POST /api/v1/runners/{id}/revoke",
        "runner.revoked",
        post("/api/v1/runners/1/revoke", &admin, &json!({}))
    );

    // The log's own settings and its export.
    let export = post("/api/v1/audit/export", &admin, &json!({"format": "csv"}));
    prove!("POST /api/v1/audit/export", "audit.exported", export);
    prove!(
        "POST /api/v1/settings/logs",
        "settings.log_retention_changed",
        post(
            "/api/v1/settings/logs",
            &admin,
            &json!({"event_retention_days": 60, "event_max_rows": 2000, "audit_retention_days": 0})
        )
    );

    // GitHub: the manifest flow, and a repository.
    let (_, answer, _) = call(&app, post("/api/v1/github/connect", &admin, &json!({}))).await?;
    let state = answer["action"]
        .as_str()
        .unwrap_or_default()
        .rsplit('=')
        .next()
        .unwrap_or_default()
        .to_owned();
    proven.insert("POST /api/v1/github/connect".to_owned());
    assert_eq!(entries_of(&app, "github.connect_started").await?.len(), 1);
    prove!(
        "GET /github/created",
        "github.app_connected",
        get(
            &format!("/github/created?code=goodcode&state={state}"),
            &admin
        )
    );
    prove!(
        "POST /api/v1/github/projects",
        "project.github_connected",
        post(
            "/api/v1/github/projects",
            &admin,
            &json!({"installation": 9, "repo": 1, "labels": "linux"})
        )
    );

    // Signing out, and the password, last: the password ends the sessions.
    let (admin_id, again) = (1, session(&app, 1).await?);
    assert_eq!(admin_id, 1);
    prove!(
        "POST /api/v1/logout",
        "auth.logout",
        post("/api/v1/logout", &again, &json!({}))
    );
    let new = json!({"current": "correct horse battery", "new": "another long password"});
    prove!(
        "POST /api/v1/password",
        "auth.password_changed",
        post("/api/v1/password", &admin, &new)
    );

    let declared: BTreeSet<String> = TABLE
        .iter()
        .filter(|(.., c)| matches!(c, Audit(_)))
        .map(|(m, p, _)| key(m, p))
        .collect();
    assert_eq!(
        proven, declared,
        "a declared route was not driven, or a driven one is not declared"
    );
    done(dir)
}
