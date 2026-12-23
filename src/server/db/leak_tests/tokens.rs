//! The leak-matrix entries and seed rows of `db::tokens`.
//!
//! A token is its owner's credential, not project data. What is project data is the list of
//! projects a token names (their names are shown), so each user gets one token that lists every
//! project, as if their memberships had changed since: the reads must show only the projects
//! the asking access sees.

use super::{EVERYONE, Entry, Fixture};
use crate::server::db::{Access, tokens};

pub async fn seed(f: &Fixture) -> anyhow::Result<()> {
    for user in [f.admin, f.user_a, f.user_b, f.user_ab, f.user_none] {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO api_tokens (user_id, name, public_id, secret_hash, scope, all_projects, created_at)
             VALUES (?, 'wide', ?, ?, 'write', 0, 0) RETURNING id",
        )
        .bind(user)
        .bind(format!("wide{user:08}"))
        .bind(format!("{:064}", 1000 + user))
        .fetch_one(f.pool())
        .await?;
        for project in f.projects {
            sqlx::query("INSERT INTO api_token_projects (api_token_id, project_id) VALUES (?, ?)")
                .bind(id)
                .bind(project)
                .execute(f.pool())
                .await?;
        }
    }
    Ok(())
}

/// The id of the `wide` token of a user.
async fn wide(f: &Fixture, user: i64) -> anyhow::Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT id FROM api_tokens WHERE name = 'wide' AND user_id = ?")
            .bind(user)
            .fetch_one(f.pool())
            .await?,
    )
}

pub fn entries() -> Vec<Entry> {
    vec![
        Entry::open(
            "tokens::find",
            "a token is looked up by its public id before anyone is known",
        ),
        Entry::open(
            "tokens::allowlist",
            "read while a token is being checked, before there is an access",
        ),
        Entry::open(
            "tokens::touch",
            "the token's own use record, written while it is checked",
        ),
        Entry::open(
            "tokens::prune",
            "the caller's own dead tokens, by access.user()",
        ),
        Entry::open(
            "tokens::insert",
            "the caller's own token; the projects it lists are kept only if the access sees them (a test below)",
        ),
        Entry::read("tokens::list", 1, |f, a| async move {
            // The wide token of the user behind the access (the admin's for the system): its
            // list names every project, and only the visible ones may come out.
            let user = a.user().unwrap_or(f.admin);
            let rows = tokens::list(&f.db, &a, Some(user), None, i64::MAX, 100, 0).await?;
            let mut ids = Vec::new();
            for row in rows.into_iter().filter(|r| r.name == "wide") {
                let listed: Vec<serde_json::Value> = serde_json::from_str(&row.projects)?;
                ids.extend(listed.iter().filter_map(|p| p["id"].as_i64()));
            }
            Ok(ids)
        })
        .users_only(),
        Entry::read("tokens::projects_of", 1, |f, a| async move {
            let token = wide(&f, f.admin).await?;
            let rows = tokens::projects_of(&f.db, &a, token).await?;
            Ok(rows.into_iter().map(|(id, _)| id).collect())
        }),
        Entry::open(
            "tokens::brief",
            "the caller's own token, or any for an admin: by access.user() and administers()",
        ),
        Entry::open(
            "tokens::revoke",
            "the caller's own token, or any for an admin: by access.user() and administers()",
        ),
        Entry::open(
            "tokens::revoke_all",
            "a user's own tokens, or any user's for an admin",
        ),
        Entry::open(
            "tokens::allow_no_expiry",
            "an instance setting, read by whoever lists tokens",
        ),
        Entry::open(
            "tokens::set_allow_no_expiry",
            "admin-only setting: require_admin (a test below)",
        ),
        Entry::open(
            "tokens::end_never_expiring",
            "admin-only: require_admin (a test below)",
        ),
        Entry::open(
            "tokens::proof",
            "the caller's own session and password, by access.user()",
        ),
    ]
}

#[tokio::test]
async fn only_an_admin_changes_the_setting_about_tokens_without_an_end() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    for who in EVERYONE {
        let a = f.access(who);
        let refused = [
            tokens::set_allow_no_expiry(&f.db, &a, true).await.is_err(),
            tokens::end_never_expiring(&f.db, &a, 1).await.is_err(),
        ];
        assert_eq!(refused, [!super::administers(who); 2], "{who:?}");
    }
    Ok(())
}

#[tokio::test]
async fn a_token_lists_only_the_projects_its_owner_sees_and_only_its_owners_tokens()
-> anyhow::Result<()> {
    let f = Fixture::new().await?;
    let made = |name: &'static str| tokens::New {
        name,
        public_id: "aaaaaaaaaaaa",
        secret_hash: "0000000000000000000000000000000000000000000000000000000000000000",
        scope: "read",
        all_projects: false,
        expires_at: None,
        now: 0,
        max_active: 20,
    };
    // user_a is a member of A only: asking for A, B and C keeps A.
    let a = Access::Member { user: f.user_a };
    let all = f.projects;
    let tokens::Inserted::Made(id) = tokens::insert(&f.db, &a, &made("mine"), &all).await? else {
        anyhow::bail!("not made");
    };
    let listed: Vec<i64> =
        sqlx::query_scalar("SELECT project_id FROM api_token_projects WHERE api_token_id = ?")
            .bind(id)
            .fetch_all(f.pool())
            .await?;
    assert_eq!(listed, [f.projects[0]]);
    // Someone else's tokens are not theirs to list, nor to end.
    let b = Access::Member { user: f.user_b };
    assert!(
        tokens::list(&f.db, &b, Some(f.user_a), None, i64::MAX, 100, 0)
            .await?
            .is_empty()
    );
    assert!(
        tokens::list(&f.db, &b, None, None, i64::MAX, 100, 0)
            .await?
            .is_empty()
    );
    assert!(tokens::brief(&f.db, &b, id).await?.is_none());
    assert!(!tokens::revoke(&f.db, &b, id, 1).await?);
    assert_eq!(tokens::revoke_all(&f.db, &b, f.user_a, 1).await?, 0);
    assert!(tokens::brief(&f.db, &a, id).await?.is_some());
    Ok(())
}
