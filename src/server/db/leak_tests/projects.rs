//! The leak-matrix entries and seed rows of `db::projects`.

use super::{Entry, Fixture};
use crate::server::auth::Role;
use crate::server::db::projects;

/// The three projects and their members are the base fixture; nothing more to seed here.
pub async fn seed(f: &Fixture) -> anyhow::Result<()> {
    // One run per project, for the role of a run.
    for (i, project) in f.projects.iter().enumerate() {
        sqlx::query(
            "INSERT INTO runs (id, project_id, number, state, created_at) VALUES (?1, ?2, ?1, 'queued', 0)",
        )
        .bind(100 + i as i64)
        .bind(project)
        .execute(f.pool())
        .await?;
    }
    Ok(())
}

pub fn entries() -> Vec<Entry> {
    vec![
        Entry::read("projects::list", 1, |f, a| async move {
            let all = projects::list(&f.db, &a).await?;
            Ok(all.into_iter().map(|p| p.id).collect())
        }),
        Entry::read("projects::get", 1, |f, a| async move {
            let mut seen = Vec::new();
            // Every project there is, and one that is not: asking by id reveals nothing more.
            for index in 0..=3 {
                if let Some(p) = projects::get(&f.db, &a, f.pid(index)).await? {
                    seen.push(p.id);
                }
            }
            Ok(seen)
        }),
        Entry::read("projects::role", 1, |f, a| async move {
            let who = super::EVERYONE
                .into_iter()
                .find(|w| f.access(*w) == a)
                .ok_or_else(|| anyhow::anyhow!("not a fixture access"))?;
            let mut seen = Vec::new();
            for index in 0..=3 {
                let role = projects::role(&f.db, &a, f.pid(index)).await?;
                // The fixture knows the role of everyone in every project.
                anyhow::ensure!(role == f.role(who, index), "{who:?} in {index}: {role:?}");
                if role.is_some() {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        })
        .users_only(),
        Entry::read("projects::run_role", 1, |f, a| async move {
            let who = super::EVERYONE
                .into_iter()
                .find(|w| f.access(*w) == a)
                .ok_or_else(|| anyhow::anyhow!("not a fixture access"))?;
            let mut seen = Vec::new();
            for index in 0..=3 {
                let role = projects::run_role(&f.db, &a, 100 + index as i64).await?;
                anyhow::ensure!(
                    role == f.role(who, index),
                    "{who:?} run in {index}: {role:?}"
                );
                if role.is_some() {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        })
        .users_only(),
        Entry::read("projects::settings", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                if projects::settings(&f.db, &a, f.pid(index)).await?.is_some() {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("projects::pipeline", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                if projects::pipeline(&f.db, &a, f.pid(index)).await?.is_some() {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::write(
            "projects::update",
            Role::Admin,
            false,
            |f, a, i| async move {
                let tx = f.db.begin().await?;
                let done =
                    projects::update(&tx, &a, f.pid(i), Some("renamed"), None, Some("x")).await?;
                tx.commit().await?;
                Ok(done)
            },
        ),
        Entry::write(
            "projects::save_pipeline",
            Role::Maintainer,
            false,
            |f, a, i| async move {
                Ok(projects::save_pipeline(&f.db, &a, f.pid(i), "steps: []").await?)
            },
        ),
        Entry::open(
            "projects::create",
            "makes a project, which has no owner to check yet: require_admin()",
        ),
    ]
}
