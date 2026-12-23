//! What each change leaves in the log: exact before and after, nothing for a save that
//! changes nothing, and the entry and the change as one.

use super::*;

#[tokio::test]
async fn users_changes_are_recorded_with_what_they_were() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let (_, boss) = user(&app, "boss", true).await?;
    let (raj, _) = user(&app, "raj", false).await?;
    let p = project(&app, "api-server").await?;

    // Disabled, and enabled again.
    let at = format!("/api/v1/users/{raj}");
    call(&app, post(&at, &boss, &json!({"disabled": true}))).await?;
    let e = last(&app, "user.disabled").await?;
    assert_eq!(
        changes(&app, e.id).await?,
        [("disabled".into(), some("false"), some("true"))]
    );
    assert_eq!(
        (e.actor_name.as_str(), e.target_name.as_str()),
        ("boss", "raj")
    );
    assert_eq!(
        (e.actor_role.as_str(), e.via.as_str(), e.actor_is_admin),
        ("admin", "session", true)
    );
    call(&app, post(&at, &boss, &json!({"disabled": false}))).await?;
    let e = last(&app, "user.enabled").await?;
    assert_eq!(
        changes(&app, e.id).await?,
        [("disabled".into(), some("true"), some("false"))]
    );

    // Several things in one request: one entry for each, each with its own before and after.
    call(
        &app,
        post(&at, &boss, &json!({"admin": true, "disabled": true})),
    )
    .await?;
    let e = last(&app, "user.admin_granted").await?;
    assert_eq!(
        changes(&app, e.id).await?,
        [("admin".into(), some("false"), some("true"))]
    );
    assert_eq!(last(&app, "user.disabled").await?.id, e.id + 1);
    call(
        &app,
        post(&at, &boss, &json!({"admin": false, "disabled": false})),
    )
    .await?;
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM audit_entries WHERE action = 'user.admin_revoked'"
        )
        .await?,
        1
    );

    // Access to a project: added, changed, removed.
    let access = format!("/api/v1/users/{raj}/access");
    call(
        &app,
        post(&access, &boss, &json!({"project_id": p, "role": "viewer"})),
    )
    .await?;
    call(
        &app,
        post(
            &access,
            &boss,
            &json!({"project_id": p, "role": "maintainer"}),
        ),
    )
    .await?;
    call(&app, post(&access, &boss, &json!({"project_id": p}))).await?;
    let added = last(&app, "member.added").await?;
    assert_eq!(
        changes(&app, added.id).await?,
        [("role".into(), None, some("viewer"))]
    );
    assert_eq!(
        (added.target_name.as_str(), added.project_name.as_str()),
        ("raj", "api-server")
    );
    let moved = last(&app, "member.role_changed").await?;
    assert_eq!(
        changes(&app, moved.id).await?,
        [("role".into(), some("viewer"), some("maintainer"))]
    );
    let removed = last(&app, "member.removed").await?;
    assert_eq!(
        changes(&app, removed.id).await?,
        [("role".into(), some("maintainer"), None)]
    );

    // The same role again is no change, so it leaves nothing.
    call(
        &app,
        post(&access, &boss, &json!({"project_id": p, "role": "viewer"})),
    )
    .await?;
    let before = count(&app, "SELECT COUNT(*) FROM audit_entries").await?;
    call(
        &app,
        post(&access, &boss, &json!({"project_id": p, "role": "viewer"})),
    )
    .await?;
    assert_eq!(
        count(&app, "SELECT COUNT(*) FROM audit_entries").await?,
        before
    );
    done(dir)
}

#[tokio::test]
async fn project_edits_are_one_entry_with_every_field_that_changed() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let (_, boss) = user(&app, "boss", true).await?;
    let p = project(&app, "api-server").await?;
    let at = format!("/api/v1/projects/{p}/settings");

    let body = json!({"name": "billing", "labels": "linux,gpu"});
    let (code, ..) = call(&app, post(&at, &boss, &body)).await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let e = last(&app, "project.updated").await?;
    assert_eq!(
        changes(&app, e.id).await?,
        [
            ("name".into(), some("api-server"), some("billing")),
            ("labels".into(), some("linux"), some("gpu\nlinux")),
        ]
    );
    // The name it had when it was asked to change, and the project's id.
    assert_eq!(
        (e.target_name.as_str(), e.project_id),
        ("api-server", Some(p))
    );

    // The same values, or none at all, change nothing and record nothing.
    let n = count(&app, "SELECT COUNT(*) FROM audit_entries").await?;
    call(
        &app,
        post(
            &at,
            &boss,
            &json!({"name": "billing", "labels": "gpu,linux"}),
        ),
    )
    .await?;
    call(&app, post(&at, &boss, &json!({}))).await?;
    assert_eq!(count(&app, "SELECT COUNT(*) FROM audit_entries").await?, n);
    done(dir)
}

#[tokio::test]
async fn two_quick_edits_chain_their_before_and_after() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let (_, boss) = user(&app, "boss", true).await?;
    let p = project(&app, "api-server").await?;
    let save = format!("/api/v1/projects/{p}/pipeline");
    let (a, b, c) = (
        PIPELINE.to_owned(),
        PIPELINE.replace("make", "make test"),
        PIPELINE.replace("make", "make test\n    timeout: 5m"),
    );
    for (old, new) in [(&a, &b), (&b, &c)] {
        let body = json!({"source": new, "base": auth::hash_token(old)});
        let (code, ..) = call(&app, post(&save, &boss, &body)).await?;
        assert_eq!(code, StatusCode::OK);
    }
    let all = entries_of(&app, "project.pipeline_changed").await?;
    assert_eq!(all.len(), 2);
    let first = changes(&app, all[0].id).await?;
    let second = changes(&app, all[1].id).await?;
    // The log has the hash of each version and what changed, line by line: never the text.
    let sha = |t: &str| Some(auth::hash_token(t));
    assert_eq!(first[1], ("pipeline_sha256".into(), sha(&a), sha(&b)));
    assert_eq!(second[1], ("pipeline_sha256".into(), sha(&b), sha(&c)));
    assert_eq!(
        first[1].2, second[1].1,
        "the second edit started where the first ended"
    );
    let diff = first[0].2.clone().unwrap_or_default();
    assert!(
        diff.starts_with("@@ -1,4 +1,4 @@")
            && diff.contains("-    run: make\n+    run: make test\n"),
        "{diff}"
    );
    assert_eq!(first[0].1, None);
    // Saving what is already there is not an edit.
    let body = json!({"source": c, "base": auth::hash_token(&c)});
    call(&app, post(&save, &boss, &body)).await?;
    assert_eq!(entries_of(&app, "project.pipeline_changed").await?.len(), 2);
    done(dir)
}

#[tokio::test]
async fn runner_changes_say_what_they_were() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let (_, boss) = user(&app, "boss", true).await?;
    let (a, b) = (project(&app, "alpha").await?, project(&app, "beta").await?);
    let r = runner(&app, "build-01").await?;

    call(
        &app,
        post(&format!("/api/v1/runners/{r}/pause"), &boss, &json!({})),
    )
    .await?;
    let e = last(&app, "runner.paused").await?;
    assert_eq!(
        changes(&app, e.id).await?,
        [("paused".into(), some("false"), some("true"))]
    );
    assert_eq!(e.target_name, "build-01");
    // Pausing a paused runner is nothing.
    call(
        &app,
        post(&format!("/api/v1/runners/{r}/pause"), &boss, &json!({})),
    )
    .await?;
    assert_eq!(entries_of(&app, "runner.paused").await?.len(), 1);
    call(
        &app,
        post(&format!("/api/v1/runners/{r}/resume"), &boss, &json!({})),
    )
    .await?;
    assert_eq!(entries_of(&app, "runner.resumed").await?.len(), 1);

    let scope = format!("/api/v1/runners/{r}/projects");
    call(
        &app,
        post(&scope, &boss, &json!({"restricted": true, "projects": [a]})),
    )
    .await?;
    call(
        &app,
        post(
            &scope,
            &boss,
            &json!({"restricted": true, "projects": [a, b]}),
        ),
    )
    .await?;
    let all = entries_of(&app, "runner.scope_changed").await?;
    assert_eq!(
        changes(&app, all[0].id).await?,
        [
            ("dedicated".into(), some("false"), some("true")),
            ("projects".into(), some(""), some("alpha")),
        ]
    );
    assert_eq!(
        changes(&app, all[1].id).await?,
        [("projects".into(), some("alpha"), some("alpha\nbeta"))]
    );
    call(
        &app,
        post(&format!("/api/v1/runners/{r}/revoke"), &boss, &json!({})),
    )
    .await?;
    let e = last(&app, "runner.revoked").await?;
    assert_eq!(
        changes(&app, e.id).await?,
        [("revoked".into(), some("false"), some("true"))]
    );
    done(dir)
}

#[tokio::test]
async fn the_entry_and_the_change_stand_or_fall_together() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let (_, boss) = user(&app, "boss", true).await?;
    let (raj, _) = user(&app, "raj", false).await?;
    let at = format!("/api/v1/users/{raj}");

    // The log refuses: the change does not happen.
    sqlx::raw_sql(
        "CREATE TRIGGER fail_audit BEFORE INSERT ON audit_entries
         BEGIN SELECT RAISE(ABORT, 'injected'); END;",
    )
    .execute(&app.db)
    .await?;
    let (code, ..) = call(&app, post(&at, &boss, &json!({"disabled": true}))).await?;
    assert_eq!(code, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        count(
            &app,
            &format!("SELECT disabled FROM users WHERE id = {raj}")
        )
        .await?,
        0
    );
    sqlx::raw_sql("DROP TRIGGER fail_audit")
        .execute(&app.db)
        .await?;

    // A change that is refused leaves no entry.
    sqlx::raw_sql(
        "CREATE TRIGGER fail_change BEFORE UPDATE ON users
         BEGIN SELECT RAISE(ABORT, 'injected'); END;",
    )
    .execute(&app.db)
    .await?;
    let before = count(&app, "SELECT COUNT(*) FROM audit_entries").await?;
    let (code, ..) = call(&app, post(&at, &boss, &json!({"disabled": true}))).await?;
    assert_eq!(code, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        count(&app, "SELECT COUNT(*) FROM audit_entries").await?,
        before
    );
    sqlx::raw_sql("DROP TRIGGER fail_change")
        .execute(&app.db)
        .await?;

    // The changes of an entry fail: the entry goes with them, and the chain did not move.
    let head = count(&app, "SELECT head_id FROM audit_chain").await?;
    sqlx::raw_sql(
        "CREATE TRIGGER fail_changes BEFORE INSERT ON audit_changes
         BEGIN SELECT RAISE(ABORT, 'injected'); END;",
    )
    .execute(&app.db)
    .await?;
    let (code, ..) = call(&app, post(&at, &boss, &json!({"disabled": true}))).await?;
    assert_eq!(code, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(count(&app, "SELECT head_id FROM audit_chain").await?, head);
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM audit_entries WHERE id > (SELECT head_id FROM audit_chain)"
        )
        .await?,
        0
    );
    done(dir)
}
