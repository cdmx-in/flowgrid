//! Who may read what, and what a refusal leaves behind.

use super::super::Subject;
use super::super::events::{self, Event};
use super::*;
use crate::server::db::Access;
use crate::server::db::audit::read::{self, Filter, Scope};
use crate::server::tests::log_in;

fn request(
    method: &str,
    uri: &str,
    cookie: &str,
    bearer: &str,
    origin: &str,
    body: &Value,
) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("origin", origin)
        .header("cookie", cookie)
        .header("authorization", bearer)
        .header("flowgrid-protocol", crate::protocol::VERSION.to_string())
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("request")
}

#[tokio::test]
async fn the_audit_log_and_what_goes_with_it_are_for_admins_only() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let (_, boss) = user(&app, "boss", true).await?;
    let p = project(&app, "api-server").await?;
    let mut people = vec![("a non-member", user(&app, "outsider", false).await?.1)];
    for role in ["viewer", "operator", "maintainer"] {
        let (id, cookie) = user(&app, role, false).await?;
        member(&app, id, p, role).await?;
        people.push((role, cookie));
    }
    let (off, off_cookie) = user(&app, "off", true).await?;
    sqlx::query("UPDATE users SET disabled = 1 WHERE id = ?")
        .bind(off)
        .execute(&app.db)
        .await?;
    runner(&app, "build-01").await?;
    // Something to see.
    call(
        &app,
        post(
            "/api/v1/projects/1/settings",
            &boss,
            &json!({"name": "SENTINEL-name"}),
        ),
    )
    .await?;
    let first = count(&app, "SELECT MIN(id) FROM audit_entries").await?;

    let reads = [
        "/api/v1/audit",
        "/api/v1/audit/integrity",
        "/api/v1/events",
        "/api/v1/events/1",
        "/api/v1/settings/logs",
    ];
    let writes = [
        "/api/v1/audit/export",
        "/api/v1/audit/verify",
        "/api/v1/settings/logs",
    ];
    let detail = format!("/api/v1/audit/{first}");
    let origin = "https://ci.example";
    for uri in reads.iter().copied().chain([detail.as_str()]) {
        for (who, cookie) in &people {
            let (code, _, body) =
                call(&app, request("GET", uri, cookie, "", origin, &json!({}))).await?;
            assert_eq!(code, StatusCode::FORBIDDEN, "{who} {uri}");
            assert!(!body.contains("SENTINEL"), "{who} {uri}");
        }
        assert_eq!(
            call(&app, request("GET", uri, "", "", origin, &json!({})))
                .await?
                .0,
            StatusCode::UNAUTHORIZED,
            "{uri} without a session"
        );
        assert_eq!(
            call(
                &app,
                request("GET", uri, &off_cookie, "", origin, &json!({}))
            )
            .await?
            .0,
            StatusCode::UNAUTHORIZED,
            "{uri} disabled"
        );
        assert_eq!(
            call(
                &app,
                request("GET", uri, "", "Bearer build-01", origin, &json!({}))
            )
            .await?
            .0,
            StatusCode::UNAUTHORIZED,
            "{uri} with a runner credential"
        );
        let (code, ..) = call(&app, request("GET", uri, &boss, "", origin, &json!({}))).await?;
        assert_eq!(code, StatusCode::OK, "{uri} as admin");
    }
    let body = json!({"format": "csv", "event_retention_days": 90, "event_max_rows": 5000, "audit_retention_days": 0});
    let before = count(&app, "SELECT COUNT(*) FROM audit_entries WHERE action IN ('audit.exported', 'settings.log_retention_changed')").await?;
    for uri in writes {
        let body = if uri.ends_with("export") {
            json!({"format": "csv"})
        } else {
            body.clone()
        };
        for (who, cookie) in &people {
            let (code, ..) = call(&app, request("POST", uri, cookie, "", origin, &body)).await?;
            assert_eq!(code, StatusCode::FORBIDDEN, "{who} {uri}");
        }
        // The admin's own request, from another origin, or from none: the gate of every state
        // change refuses it before it reaches the route.
        for other in ["https://evil.example", ""] {
            let (code, ..) = call(&app, request("POST", uri, &boss, "", other, &body)).await?;
            assert_eq!(code, StatusCode::FORBIDDEN, "{uri} from {other:?}");
        }
    }
    assert_eq!(count(&app, "SELECT COUNT(*) FROM audit_entries WHERE action IN ('audit.exported', 'settings.log_retention_changed')").await?, before, "a refused request wrote nothing");

    // The admin's export is an entry of the log, with who and when.
    let (code, _, csv) = call(
        &app,
        request(
            "POST",
            "/api/v1/audit/export",
            &boss,
            "",
            origin,
            &json!({"format": "csv"}),
        ),
    )
    .await?;
    assert_eq!(code, StatusCode::OK);
    assert!(csv.starts_with("id,time_utc,action"));
    let e = last(&app, "audit.exported").await?;
    assert_eq!(
        (e.actor_name.as_str(), e.target_kind.as_deref()),
        ("boss", Some("audit_log"))
    );
    assert_eq!(
        changes(&app, e.id).await?,
        [("format".into(), None, some("csv"))]
    );
    assert!(e.note.contains("no filter"));
    done(dir)
}

#[tokio::test]
async fn a_member_reads_the_events_of_their_own_project_and_of_no_other() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let (_, boss) = user(&app, "boss", true).await?;
    let (a, b) = (
        project(&app, "alpha").await?,
        project(&app, "secret-beta").await?,
    );
    let (ann, ann_cookie) = user(&app, "ann", false).await?;
    member(&app, ann, a, "viewer").await?;
    for (project_id, name) in [(a, "alpha"), (b, "secret-beta")] {
        for n in 1..=3 {
            let ev = Event::new("run.succeeded")
                .target(Subject::run(n, n))
                .project(project_id, name)
                .value("")
                .duration(60);
            events::emit(&app, ev).await;
        }
    }
    // Things that belong to no project: only admins see them.
    for _ in 0..2 {
        events::emit(
            &app,
            Event::new("runner.offline").target(Subject::runner(1, "build-01")),
        )
        .await;
    }
    let ids = |rows: &Value| -> Vec<i64> {
        rows["entries"]
            .as_array()
            .map(|a| a.iter().filter_map(|e| e["id"].as_i64()).collect())
            .unwrap_or_default()
    };
    let of_a: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM events WHERE project_id = ? ORDER BY id DESC")
            .bind(a)
            .fetch_all(&app.db)
            .await?;
    let max = count(&app, "SELECT MAX(id) FROM events").await?;

    let (code, listed, text_) = call(
        &app,
        get(&format!("/api/v1/projects/{a}/events"), &ann_cookie),
    )
    .await?;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(ids(&listed), of_a);
    assert!(
        !text_.contains("secret-beta") && !text_.contains("build-01"),
        "{text_}"
    );

    // Asking for the other project, in every way there is.
    for query in [
        format!("?project={b}"),
        "?q=secret-beta".into(),
        "?q=beta".into(),
        format!("?target=project:{b}"),
        "?category=runners".into(),
        "?action=runner.offline".into(),
        "?from=0&to=99999999999&cursor=99999999999.99999".into(),
    ] {
        let (code, rows, body) = call(
            &app,
            get(&format!("/api/v1/projects/{a}/events{query}"), &ann_cookie),
        )
        .await?;
        assert_eq!(code, StatusCode::OK, "{query}");
        assert!(
            ids(&rows).iter().all(|id| of_a.contains(id)),
            "{query}: {body}"
        );
        assert!(!body.contains("secret-beta"), "{query}");
    }
    // What is new: counted in her project only.
    let (_, fresh, _) = call(
        &app,
        get(
            &format!("/api/v1/projects/{a}/events?newer_than=0"),
            &ann_cookie,
        ),
    )
    .await?;
    assert_eq!(fresh["new_count"], 3);
    // Paged one by one, she walks her three and stops.
    let (mut walked, mut cursor) = (Vec::new(), String::new());
    loop {
        let (_, page, _) = call(
            &app,
            get(
                &format!("/api/v1/projects/{a}/events?limit=1&cursor={cursor}"),
                &ann_cookie,
            ),
        )
        .await?;
        walked.extend(ids(&page));
        match page["next"].as_str() {
            Some(next) => cursor = next.to_owned(),
            None => break,
        }
    }
    assert_eq!(walked, of_a);

    // Every id there is, as a member of A: hers answer, the rest answer as an id that is not.
    let (_, _, none) = call(
        &app,
        get(&format!("/api/v1/projects/{a}/events/99999"), &ann_cookie),
    )
    .await?;
    for id in 1..=max + 2 {
        let (code, _, body) = call(
            &app,
            get(&format!("/api/v1/projects/{a}/events/{id}"), &ann_cookie),
        )
        .await?;
        if of_a.contains(&id) {
            assert_eq!(code, StatusCode::OK, "{id}");
        } else {
            assert_eq!((code, &body), (StatusCode::NOT_FOUND, &none), "{id}");
        }
    }
    // The other project's routes, and the admin's, are closed to her. Both answer as nothing.
    for uri in [
        format!("/api/v1/projects/{b}/events"),
        format!("/api/v1/projects/{b}/events/{}", of_a[0] + 3),
        "/api/v1/projects/999/events".into(),
    ] {
        let (code, _, body) = call(&app, get(&uri, &ann_cookie)).await?;
        assert_eq!(code, StatusCode::NOT_FOUND, "{uri}");
        assert!(!body.contains("beta"), "{uri}");
    }
    for uri in ["/api/v1/events", "/api/v1/events/1", "/api/v1/audit"] {
        assert_eq!(
            call(&app, get(uri, &ann_cookie)).await?.0,
            StatusCode::FORBIDDEN,
            "{uri}"
        );
    }

    // The data layer holds the scope itself: whatever the filter says, in every reader.
    let ask = Filter {
        project: Some(b),
        q: Some("beta".into()),
        ..Filter::default()
    };
    let window = read::Window::first(100);
    let sys = Access::system();
    assert!(
        read::event_page(&app.store, &sys, Scope::Project(a), &ask, &window)
            .await?
            .rows
            .is_empty()
    );
    assert_eq!(
        read::event_count(&app.store, &sys, Scope::Project(a), &ask, 100).await?,
        0
    );
    for id in of_a.iter().map(|id| id + 3) {
        assert!(
            read::event_one(&app.store, &sys, Scope::Project(a), id)
                .await?
                .is_none()
        );
    }
    // And the access rule is in the statement too: she is a member of A, and of nothing else.
    let her = Access::Member { user: ann };
    assert_eq!(
        read::event_page(
            &app.store,
            &her,
            Scope::Project(a),
            &Filter::default(),
            &window
        )
        .await?
        .rows
        .len(),
        of_a.len()
    );
    assert!(
        read::event_page(
            &app.store,
            &her,
            Scope::Project(b),
            &Filter::default(),
            &window
        )
        .await?
        .rows
        .is_empty()
    );
    assert!(
        read::event_page(&app.store, &her, Scope::All, &Filter::default(), &window)
            .await
            .is_err()
    );
    // Her probes of what is not hers are events too, of nobody's project: counted, not shown.
    let everything = usize::try_from(count(&app, "SELECT COUNT(*) FROM events").await?)?;
    assert_eq!(
        read::event_page(&app.store, &sys, Scope::All, &Filter::default(), &window)
            .await?
            .rows
            .len(),
        everything
    );
    // An admin, through B's own route, reads B's and nothing of A's.
    let (_, as_boss, _) = call(&app, get(&format!("/api/v1/projects/{b}/events"), &boss)).await?;
    assert_eq!(ids(&as_boss).len(), 3);
    done(dir)
}

#[tokio::test]
async fn a_refusal_is_one_entry_for_its_window_and_an_event_that_counts() -> anyhow::Result<()> {
    pin();
    let (app, dir) = test_app().await?;
    let (_, boss) = user(&app, "boss", true).await?;
    let (a, b) = (
        project(&app, "alpha").await?,
        project(&app, "billing").await?,
    );
    let (ann, cookie) = user(&app, "ann", false).await?;
    member(&app, ann, a, "viewer").await?;
    let office = |req| from("10.0.0.5", req);

    // A user turned away from a thing only admins do, five times.
    for _ in 0..5 {
        let (code, ..) = call(
            &app,
            office(post(
                "/api/v1/users",
                &cookie,
                &json!({"email": "x", "password": "long enough password"}),
            )),
        )
        .await?;
        assert_eq!(code, StatusCode::FORBIDDEN);
    }
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM audit_entries WHERE action = 'access.denied'"
        )
        .await?,
        1
    );
    let e = last(&app, "access.denied").await?;
    assert_eq!(
        (
            e.outcome.as_str(),
            e.error_kind.as_str(),
            e.actor_name.as_str(),
            e.note.as_str()
        ),
        ("denied", "forbidden", "ann", "POST /api/v1/users")
    );
    assert_eq!(e.client_address.as_deref(), Some("10.0.0.5"));
    assert_eq!(count(&app, "SELECT count FROM events WHERE action = 'access.denied' AND value = 'POST /api/v1/users'").await?, 5);

    // A write to a project she is no member of: the same answer as for one that is not there,
    // and the log says which it was.
    let (code, ..) = call(
        &app,
        office(post(
            &format!("/api/v1/projects/{b}/runs"),
            &cookie,
            &json!({}),
        )),
    )
    .await?;
    assert_eq!(code, StatusCode::NOT_FOUND);
    let e = last(&app, "access.denied").await?;
    assert_eq!(
        (e.target_name.as_str(), e.error_kind.as_str(), e.project_id),
        ("billing", "not_found", Some(b))
    );
    let (_, page, _) = call(
        &app,
        get("/api/v1/audit?action=access.denied&limit=1", &boss),
    )
    .await?;
    assert_eq!(
        page["entries"][0]["message"],
        "ann tried to change billing without permission"
    );

    // A read is an event, not an entry, and belongs to no project: the other project's
    // members do not learn of it.
    let entries = count(&app, "SELECT COUNT(*) FROM audit_entries").await?;
    let (code, ..) = call(&app, office(get(&format!("/api/v1/projects/{b}"), &cookie))).await?;
    assert_eq!(code, StatusCode::NOT_FOUND);
    assert_eq!(
        count(&app, "SELECT COUNT(*) FROM audit_entries").await?,
        entries
    );
    let e = text(&app, "SELECT target_name || '/' || COALESCE(project_id, 'none') FROM events WHERE action = 'access.denied' AND target_name = 'billing'").await?;
    assert_eq!(e, "billing/none");
    let (_, events, _) = call(&app, get("/api/v1/events?action=access.denied", &boss)).await?;
    assert!(events["entries"].as_array().is_some_and(|a| {
        a.iter()
            .any(|e| e["message"] == "ann tried to open billing without access")
    }));

    // Nobody signed in: nothing is written about it, so that anyone can fill nothing.
    let (code, ..) = call(&app, office(post("/api/v1/users", "", &json!({})))).await?;
    assert_eq!(code, StatusCode::UNAUTHORIZED);
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM events WHERE action = 'access.denied'"
        )
        .await?,
        3
    );
    done(dir)
}

#[tokio::test]
async fn signing_in_and_failing_to_are_recorded_with_who_how_and_from_where() -> anyhow::Result<()>
{
    let (app, dir) = test_app().await?;
    let admin = log_in(&app, "").await?;
    // The first run: the system made the first admin, who is its target.
    let setup = last(&app, "auth.setup_completed").await?;
    assert_eq!(
        (
            setup.actor_kind.as_str(),
            setup.target_name.as_str(),
            setup.via.as_str()
        ),
        ("system", "admin@example.com", "system")
    );
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM events WHERE action = 'system.setup_completed'"
        )
        .await?,
        1
    );
    let login = last(&app, "auth.login").await?;
    assert_eq!(
        (
            login.actor_name.as_str(),
            login.actor_role.as_str(),
            login.via.as_str(),
            login.actor_is_admin
        ),
        ("admin@example.com", "admin", "session", true)
    );
    assert_eq!(login.request_id.len(), 16);

    call(
        &app,
        post(
            "/api/v1/users",
            &admin,
            &json!({"email": "carol@example.com", "password": "carol has a long password"}),
        ),
    )
    .await?;
    let attempt = |password: &str| {
        from(
            "10.0.0.5",
            form(
                "/api/v1/login",
                "",
                json!({"email": "carol@example.com", "password": password}).to_string(),
            )
            .expect("request"),
        )
    };
    for _ in 0..9 {
        assert_eq!(
            call(&app, attempt("guess")).await?.0,
            StatusCode::UNAUTHORIZED
        );
    }
    let all = entries_of(&app, "auth.login_failed").await?;
    assert_eq!(all.len(), 9);
    for (n, e) in all.iter().enumerate() {
        assert_eq!(
            (
                e.error_kind.as_str(),
                e.outcome.as_str(),
                e.client_address.as_deref(),
                e.target_name.as_str()
            ),
            (
                "wrong_password",
                "failed",
                Some("10.0.0.5"),
                "carol@example.com"
            )
        );
        assert_eq!(
            changes(&app, e.id).await?,
            [("attempts".into(), None, Some((n + 1).to_string()))]
        );
    }
    let (_, page, _) = call(
        &app,
        get("/api/v1/audit?action=auth.login_failed&limit=1", &admin),
    )
    .await?;
    assert_eq!(
        page["entries"][0]["message"],
        "Sign-in failed for carol@example.com from 10.0.0.5 (9th attempt in 10 minutes)"
    );

    // The tenth is the last the limit allows; the eleventh and after are refused, once in the
    // log and counted as a flood.
    assert_eq!(
        call(&app, attempt("guess")).await?.0,
        StatusCode::UNAUTHORIZED
    );
    for _ in 0..4 {
        assert_eq!(
            call(&app, attempt("carol has a long password")).await?.0,
            StatusCode::TOO_MANY_REQUESTS
        );
    }
    let lock = last(&app, "auth.lockout").await?;
    assert_eq!(
        (
            lock.outcome.as_str(),
            lock.error_kind.as_str(),
            lock.target_name.as_str()
        ),
        ("denied", "locked_out", "carol@example.com")
    );
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM audit_entries WHERE action = 'auth.lockout'"
        )
        .await?,
        1
    );
    assert_eq!(
        count(
            &app,
            "SELECT count FROM events WHERE action = 'auth.locked_out'"
        )
        .await?,
        4
    );

    // A user disabled: the right password still fails, and the log says why.
    call(
        &app,
        post(
            "/api/v1/users",
            &admin,
            &json!({"email": "dave@example.com", "password": "dave has a long password"}),
        ),
    )
    .await?;
    let dave = count(
        &app,
        "SELECT id FROM users WHERE email = 'dave@example.com'",
    )
    .await?;
    call(
        &app,
        post(
            &format!("/api/v1/users/{dave}"),
            &admin,
            &json!({"disabled": true}),
        ),
    )
    .await?;
    let body =
        json!({"email": "dave@example.com", "password": "dave has a long password"}).to_string();
    assert_eq!(
        call(&app, from("10.0.0.6", form("/api/v1/login", "", body)?))
            .await?
            .0,
        StatusCode::UNAUTHORIZED
    );
    let e = last(&app, "auth.login_failed").await?;
    assert_eq!(
        (
            e.error_kind.as_str(),
            e.client_address.as_deref(),
            e.target_name.as_str()
        ),
        ("forbidden", Some("10.0.0.6"), "dave@example.com")
    );

    // Signing in and out are events too.
    let before = count(
        &app,
        "SELECT COUNT(*) FROM events WHERE action IN ('auth.signed_in', 'auth.signed_out')",
    )
    .await?;
    call(&app, post("/api/v1/logout", &admin, &json!({}))).await?;
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM events WHERE action IN ('auth.signed_in', 'auth.signed_out')"
        )
        .await?,
        before + 1
    );
    done(dir)
}

#[tokio::test]
async fn a_loop_of_refused_writes_leaves_one_entry_and_takes_bounded_time() -> anyhow::Result<()> {
    pin();
    let (app, dir) = test_app().await?;
    let a = project(&app, "alpha").await?;
    let (ann, cookie) = user(&app, "ann", false).await?;
    member(&app, ann, a, "viewer").await?;
    let began = std::time::Instant::now();
    // A viewer asks to start a run in project after project, one after another.
    for n in 1..=1000 {
        let (code, ..) = call(
            &app,
            from(
                "10.0.0.5",
                post(&format!("/api/v1/projects/{n}/runs"), &cookie, &json!({})),
            ),
        )
        .await?;
        assert!(
            code == StatusCode::FORBIDDEN || code == StatusCode::NOT_FOUND,
            "{n}: {code}"
        );
    }
    let took = began.elapsed();
    eprintln!("1000 refused writes took {took:?}");
    // About 6 s alone; the bound is wide because the whole suite runs on this machine at once. A quadratic
    // scan of the log would be minutes.
    assert!(took < std::time::Duration::from_secs(90), "{took:?}");
    // One entry, for the first of them; one event row that counts all of them.
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM audit_entries WHERE action = 'access.denied'"
        )
        .await?,
        1
    );
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM audit_entries WHERE action = 'access.denials_suppressed'"
        )
        .await?,
        0
    );
    assert_eq!(
        count(
            &app,
            "SELECT count FROM events WHERE action = 'access.denied'"
        )
        .await?,
        1000
    );
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM events WHERE action = 'access.denied'"
        )
        .await?,
        1
    );
    // What the entry names is the first project it was asked about, only if that is there.
    let e = last(&app, "access.denied").await?;
    assert_eq!(
        (e.target_name.as_str(), e.note.as_str()),
        ("alpha", "POST /api/v1/projects/{id}/runs")
    );

    // A project that is not there has no name to give: the entry has no target.
    let (_, other) = user(&app, "bob", false).await?;
    call(&app, post("/api/v1/projects/4242/runs", &other, &json!({}))).await?;
    let e = last(&app, "access.denied").await?;
    assert_eq!((e.target_kind, e.target_id), (None, None));
    done(dir)
}

fn cookie_header(cookie: &str) -> axum::http::HeaderMap {
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("cookie", cookie.parse().expect("header"));
    headers
}

#[tokio::test]
async fn an_hour_has_room_for_so_many_refusals_and_then_one_entry_says_the_rest_are_counted()
-> anyhow::Result<()> {
    pin();
    let (app, dir) = test_app().await?;
    let refuse = |cookie: String, n: usize| {
        let app = app.clone();
        async move {
            let headers = cookie_header(&cookie);
            let user = crate::server::auth::caller(&app, &headers)
                .await
                .ok()
                .flatten();
            let route = format!("/api/v1/other/{n}");
            events::denied(
                &app,
                crate::server::auth::Need::Admin,
                &axum::http::Method::POST,
                &route,
                user,
                None,
                StatusCode::FORBIDDEN,
            )
            .await;
        }
    };
    // One person, a different route each time: twenty are listed, then one entry says so.
    let (ann, cookie) = user(&app, "ann", false).await?;
    for n in 0..60 {
        refuse(cookie.clone(), n).await;
    }
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM audit_entries WHERE action = 'access.denied'"
        )
        .await?,
        20
    );
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM audit_entries WHERE action = 'access.denials_suppressed'"
        )
        .await?,
        1
    );
    let (_, boss) = user(&app, "boss", true).await?;
    let (_, page, _) = call(
        &app,
        get("/api/v1/audit?action=access.denials_suppressed", &boss),
    )
    .await?;
    assert_eq!(
        page["entries"][0]["message"],
        "ann was refused again and again: the rest of this hour is counted in the event log"
    );

    // Many people: the hour as a whole has room for 200, and for one summary of each.
    for who in 0..15 {
        let (_, c) = user(&app, &format!("user-{who}"), false).await?;
        for n in 0..20 {
            refuse(c.clone(), n).await;
        }
    }
    let listed = count(
        &app,
        "SELECT COUNT(*) FROM audit_entries WHERE action = 'access.denied'",
    )
    .await?;
    assert_eq!(listed, 200);
    assert!(
        count(
            &app,
            "SELECT COUNT(*) FROM audit_entries WHERE action = 'access.denials_suppressed'"
        )
        .await?
            <= 16
    );
    // An hour later there is room again (and her session has run out, so she signs in again).
    crate::server::pin_clock(Some(now() + 3700));
    refuse(session(&app, ann).await?, 999).await;
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM audit_entries WHERE action = 'access.denied'"
        )
        .await?,
        201
    );
    done(dir)
}

#[tokio::test]
async fn a_wrong_password_for_ones_own_is_one_entry_for_its_window() -> anyhow::Result<()> {
    pin();
    let (app, dir) = test_app().await?;
    let (_, cookie) = user(&app, "ann", false).await?;
    for _ in 0..6 {
        let (code, ..) = call(
            &app,
            post(
                "/api/v1/password",
                &cookie,
                &json!({"current": "not the password", "new": "a new long password"}),
            ),
        )
        .await?;
        assert!(code == StatusCode::FORBIDDEN || code == StatusCode::TOO_MANY_REQUESTS);
    }
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM audit_entries WHERE action = 'auth.password_change_failed'"
        )
        .await?,
        1
    );
    done(dir)
}

#[tokio::test]
async fn the_questions_asked_of_every_refusal_are_seeks_on_an_index() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    for (what, sql, binds) in read::flood_questions_sql() {
        let mut q = sqlx::query_as::<_, (i64, i64, i64, String)>(sqlx::AssertSqlSafe(format!(
            "EXPLAIN QUERY PLAN {sql}"
        )));
        q = q.bind("access.denied");
        for _ in 1..binds {
            q = q.bind(1_i64);
        }
        let plan: Vec<String> = q
            .fetch_all(&app.db)
            .await?
            .into_iter()
            .map(|r| r.3)
            .collect();
        let plan = plan.join("; ");
        let index = if what == "count of all" {
            "audit_entries_action"
        } else {
            "audit_entries_recent"
        };
        assert!(
            plan.contains(&format!("USING INDEX {index}"))
                || plan.contains(&format!("USING COVERING INDEX {index}")),
            "{what}: {plan}"
        );
        assert!(!plan.contains("SCAN audit_entries"), "{what}: {plan}");
    }
    done(dir)
}
