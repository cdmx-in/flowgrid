//! The leak-matrix entries and seed rows of `db::registries`. The logins are the admins'; the two
//! reads of a project's are for a maintainer (or, for the sealed passwords, a runner that serves
//! the project), so they are tried as the writes are: `true` is that something came back.

use super::{Entry, Fixture};
use crate::server::auth::Role;
use crate::server::db::registries;

const ADMIN_ONLY: &str =
    "admin-only (require_admin): the server's registry logins; only_an_admin_reaches_the_logins";

pub async fn seed(f: &Fixture) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO registry_logins (id, registry, username, password, updated_at)
         VALUES (1, 'ghcr.io', 'seed-bot', x'00', 0)",
    )
    .execute(f.pool())
    .await?;
    for project in f.projects {
        sqlx::query(
            "INSERT INTO registry_grants (project_id, registry, registry_login_id, pull)
             VALUES (?, 'ghcr.io', 1, 'acme/*')",
        )
        .bind(project)
        .execute(f.pool())
        .await?;
    }
    Ok(())
}

pub fn entries() -> Vec<Entry> {
    vec![
        Entry::open("registries::list", ADMIN_ONLY),
        Entry::open("registries::insert", ADMIN_ONLY),
        Entry::open("registries::replace", ADMIN_ONLY),
        Entry::open("registries::delete", ADMIN_ONLY),
        Entry::open("registries::grant_of", ADMIN_ONLY),
        Entry::open("registries::grant", ADMIN_ONLY),
        Entry::open("registries::revoke", ADMIN_ONLY),
        Entry::write(
            "registries::of_project",
            Role::Maintainer,
            false,
            |f, a, index| async move {
                Ok(!registries::of_project(&f.db, &a, f.pid(index))
                    .await?
                    .is_empty())
            },
        ),
        Entry::write(
            "registries::sealed",
            Role::Maintainer,
            true,
            |f, a, index| async move {
                Ok(!registries::sealed(&f.db, &a, f.pid(index))
                    .await?
                    .is_empty())
            },
        ),
    ]
}

#[tokio::test]
async fn only_an_admin_reaches_the_logins() -> anyhow::Result<()> {
    for who in super::EVERYONE {
        if super::administers(who) {
            continue;
        }
        let f = Fixture::new().await?;
        let (a, db) = (f.access(who), &f.db);
        let refused = [
            registries::list(db, &a).await.is_err(),
            registries::insert(db, &a, "ghcr.io", "u", vec![1], 1)
                .await
                .is_err(),
            registries::replace(db, &a, 1, "u", vec![1], 1)
                .await
                .is_err(),
            registries::delete(db, &a, 1).await.is_err(),
            registries::grant_of(db, &a, f.pid(0), "ghcr.io")
                .await
                .is_err(),
            registries::grant(db, &a, f.pid(0), 1, "*").await.is_err(),
            registries::revoke(db, &a, 1, f.pid(0)).await.is_err(),
        ];
        assert!(refused.iter().all(|r| *r), "{who:?}: {refused:?}");
        let left: (i64, i64) = sqlx::query_as(
            "SELECT (SELECT COUNT(*) FROM registry_logins WHERE username = 'seed-bot'),
                    (SELECT COUNT(*) FROM registry_grants WHERE pull = 'acme/*')",
        )
        .fetch_one(f.pool())
        .await?;
        assert_eq!(left, (1, 3), "{who:?}");
    }
    Ok(())
}
