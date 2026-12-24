//! The leak-matrix entries and seed rows of `db::sessions`.
//!
//! Sessions and runner credentials are not project data: the lookups before anyone is known take
//! no access, a user's own sessions are filtered by `access.user()`, and ending other people's is
//! for an admin.

use super::{EVERYONE, Entry, Fixture};
use crate::server::db::{Access, sessions};

/// A session of every user, so that "only your own" has something to leak.
pub async fn seed(f: &Fixture) -> anyhow::Result<()> {
    for user in [f.admin, f.user_a, f.user_b, f.user_ab, f.user_none] {
        sqlx::query(
            "INSERT INTO sessions (token_hash, public_id, user_id, expires_at) VALUES (?, ?, ?, 4102444800)",
        )
        .bind(format!("{:064}", user))
        .bind(format!("{user:032x}"))
        .bind(user)
        .execute(f.pool())
        .await?;
    }
    Ok(())
}

pub fn entries() -> Vec<Entry> {
    vec![
        Entry::open(
            "sessions::by_token",
            "the session of a cookie is looked up before anyone is known",
        ),
        Entry::open(
            "sessions::touch",
            "the session's own last-seen time, written while the request is admitted",
        ),
        Entry::open(
            "sessions::create",
            "a session is made at sign-in, before anyone is known",
        ),
        Entry::open(
            "sessions::end",
            "ends the session of a cookie: logout, before and after sign-in",
        ),
        Entry::open(
            "sessions::take",
            "ends the session of a cookie and returns what it remembered: logout",
        ),
        Entry::open(
            "sessions::list_own",
            "the caller's own sessions, by access.user() (a test below)",
        ),
        Entry::open(
            "sessions::revoke_own",
            "the caller's own session by public id, by access.user() (a test below)",
        ),
        Entry::open(
            "sessions::list_for_user",
            "admin-only: require_admin (a test below)",
        ),
        Entry::open(
            "sessions::revoke_for_user",
            "admin-only: require_admin (a test below)",
        ),
        Entry::open(
            "sessions::revoke_others",
            "the caller's own other sessions, by access.user()",
        ),
        Entry::open(
            "sessions::end_for_user",
            "a user's own sessions, or any user's for an admin (a test below)",
        ),
        Entry::open(
            "sessions::end_for_provider",
            "admin-only: require_admin (a test below)",
        ),
        Entry::open(
            "sessions::end_for_identity",
            "admin-only: require_admin (a test below)",
        ),
        Entry::open(
            "sessions::runner_seen",
            "a runner is known by its credential before anyone is signed in",
        ),
    ]
}

#[tokio::test]
async fn a_user_sees_and_ends_only_their_own_sessions() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    let a = Access::Member { user: f.user_a };
    let mine = sessions::list_own(&f.db, &a, "x", 0, 50).await?;
    assert_eq!(mine.len(), 1);
    // Another user's session, by its public id, is as missing as one that is not there.
    let theirs = format!("{:032x}", f.user_b);
    assert_eq!(sessions::revoke_own(&f.db, &a, &theirs, "x").await?, None);
    assert_eq!(
        sessions::revoke_own(&f.db, &a, &mine[0].id, "x").await?,
        Some(false)
    );
    // Listing or ending them by user is for an admin, and stays inside that user.
    assert!(
        sessions::list_for_user(&f.db, &a, f.user_b, "x", 0, 50)
            .await
            .is_err()
    );
    assert!(
        sessions::revoke_for_user(&f.db, &a, f.user_b, &theirs, "x")
            .await
            .is_err()
    );
    let admin = Access::Admin { user: f.admin };
    assert_eq!(
        sessions::list_for_user(&f.db, &admin, f.user_b, "x", 0, 50)
            .await?
            .len(),
        1
    );
    assert_eq!(
        sessions::revoke_for_user(&f.db, &admin, f.user_a, &theirs, "x").await?,
        None
    );
    // Ending a user's sessions is the user's own business, or an admin's.
    assert_eq!(sessions::end_for_user(&f.db, &a, f.user_b).await?, 0);
    assert_eq!(
        sessions::end_for_user(&f.db, &Access::Admin { user: f.admin }, f.user_b).await?,
        1
    );
    // Nobody but a user has sessions: a runner and the system own none.
    for who in [
        super::Who::RunnerA,
        super::Who::RunnerAny,
        super::Who::System,
    ] {
        assert!(
            sessions::list_own(&f.db, &f.access(who), "x", 0, 50)
                .await?
                .is_empty(),
            "{who:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn only_an_admin_ends_the_sessions_of_a_provider() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    for who in EVERYONE {
        let a = f.access(who);
        let refused = [
            sessions::end_for_provider(&f.db, &a, 1).await.is_err(),
            sessions::end_for_identity(&f.db, &a, f.user_a, 1)
                .await
                .is_err(),
        ];
        assert_eq!(refused, [!super::administers(who); 2], "{who:?}");
    }
    Ok(())
}
