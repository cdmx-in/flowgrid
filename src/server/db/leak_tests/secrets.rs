//! The leak-matrix entries and seed rows of `db::secrets`. Its two reads are for a maintainer (or,
//! for the sealed values, a runner that serves the project), so they are tried as the writes are:
//! `true` is that something came back.

use super::{Entry, Fixture};
use crate::server::auth::Role;
use crate::server::db::secrets;

pub async fn seed(f: &Fixture) -> anyhow::Result<()> {
    for project in f.projects {
        sqlx::query(
            "INSERT INTO project_secrets (project_id, name, value, updated_at)
             VALUES (?, 'SEEDED', x'00', 0)",
        )
        .bind(project)
        .execute(f.pool())
        .await?;
    }
    Ok(())
}

pub fn entries() -> Vec<Entry> {
    vec![
        Entry::write(
            "secrets::list",
            Role::Maintainer,
            false,
            |f, a, index| async move { Ok(!secrets::list(&f.db, &a, f.pid(index)).await?.is_empty()) },
        ),
        Entry::write(
            "secrets::sealed",
            Role::Maintainer,
            true,
            |f, a, index| async move { Ok(!secrets::sealed(&f.db, &a, f.pid(index)).await?.is_empty()) },
        ),
        Entry::write(
            "secrets::save",
            Role::Maintainer,
            false,
            |f, a, index| async move {
                let only = [secrets::Only {
                    kind: "branch".into(),
                    pattern: "main".into(),
                }];
                let tx = f.db.begin().await?;
                let done =
                    secrets::save(&tx, &a, f.pid(index), "SEEDED", vec![1], &only, 1).await?;
                tx.commit().await?;
                Ok(done)
            },
        ),
        Entry::write(
            "secrets::delete",
            Role::Maintainer,
            false,
            |f, a, index| async move { Ok(secrets::delete(&f.db, &a, f.pid(index), "SEEDED").await?) },
        ),
    ]
}
