//! The leak-matrix entries of `db::runners`.
//!
//! A runner is server configuration, not a project's: what an administrator does to one is
//! `require_admin` (the test below proves the gate), and what a runner does before it has a
//! credential is open (the registration token is the proof). The project links of a restricted
//! runner (`runner_projects`) are seeded by the base fixture and by `leak_tests::runs`; they are
//! read through `runs_home::dedicated`, which is in the matrix.

use super::{EVERYONE, Entry, Fixture};
use crate::server::db::runners;

pub async fn seed(_f: &Fixture) -> anyhow::Result<()> {
    Ok(())
}

const ADMIN_ONLY: &str =
    "admin-only: runners are server configuration (require_admin, a test below)";

pub fn entries() -> Vec<Entry> {
    vec![
        Entry::open("runners::list", ADMIN_ONLY),
        Entry::open("runners::project_links", ADMIN_ONLY),
        Entry::open("runners::create_registration_token", ADMIN_ONLY),
        Entry::open("runners::set_paused", ADMIN_ONLY),
        Entry::open("runners::revoke", ADMIN_ONLY),
        Entry::open("runners::held_runs", ADMIN_ONLY),
        Entry::open("runners::held_outside_scope", ADMIN_ONLY),
        Entry::open("runners::set_scope", ADMIN_ONLY),
        Entry::open(
            "runners::register",
            "before the runner has a credential: the registration token, which is used once, is the proof",
        ),
        Entry::open(
            "runners::set_labels",
            "the labels of a runner that is registering, in the same transaction as its registration",
        ),
    ]
}

#[tokio::test]
async fn the_admin_only_functions_refuse_everyone_else() -> anyhow::Result<()> {
    for who in EVERYONE {
        let f = Fixture::new().await?;
        let a = f.access(who);
        if super::administers(who) {
            continue;
        }
        let db = &f.db;
        let refused = [
            runners::list(db, &a).await.is_err(),
            runners::project_links(db, &a).await.is_err(),
            runners::create_registration_token(db, &a, "h", 0, 10, false, "build")
                .await
                .is_err(),
            runners::set_paused(db, &a, f.runner_any, true)
                .await
                .is_err(),
            runners::revoke(db, &a, f.runner_any).await.is_err(),
            runners::held_runs(db, &a, f.runner_any).await.is_err(),
            runners::held_outside_scope(db, &a, f.runner_any)
                .await
                .is_err(),
            runners::set_scope(db, &a, f.runner_any, true, &[])
                .await
                .is_err(),
        ];
        assert!(refused.iter().all(|r| *r), "{who:?}: {refused:?}");
        // And nothing was changed on the way.
        let paused: bool = sqlx::query_scalar("SELECT paused FROM runners WHERE id = ?")
            .bind(f.runner_any)
            .fetch_one(f.pool())
            .await?;
        assert!(!paused, "{who:?}");
    }
    Ok(())
}
