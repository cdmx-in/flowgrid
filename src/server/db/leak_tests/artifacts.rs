//! The leak-matrix entries and seed rows of `db::artifacts`: in each project, an archive of the
//! second step of the finished run that the runs area seeds (`31_001 + 10 * i`).

use super::{Entry, Fixture, Who};
use crate::server::auth::Role;
use crate::server::db::artifacts;

const SHA: &str = "0000000000000000000000000000000000000000000000000000000000000000";

fn run_of(index: usize) -> i64 {
    if index < 3 {
        31_001 + 10 * index as i64
    } else {
        9_999
    }
}

pub async fn seed(f: &Fixture) -> anyhow::Result<()> {
    for index in 0..3 {
        sqlx::query(
            "INSERT INTO artifacts (id, run_id, step_index, name, sha256, size, created_at)
             VALUES (?, ?, 1, 'build', ?, 10, 1000)",
        )
        .bind(index as i64 + 1)
        .bind(run_of(index))
        .bind(SHA)
        .execute(f.pool())
        .await?;
    }
    Ok(())
}

pub fn entries() -> Vec<Entry> {
    vec![
        Entry::read("artifacts::find", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                if artifacts::find(&f.db, &a, run_of(index), 1)
                    .await?
                    .is_some()
                {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("artifacts::of_run", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                for _ in artifacts::of_run(&f.db, &a, run_of(index)).await? {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("artifacts::stored_before", 1, |f, a| async move {
            Ok(artifacts::stored_before(&f.db, &a, 2000)
                .await?
                .iter()
                .map(|r| f.pid(r.id as usize - 1))
                .collect())
        }),
        Entry::read("artifacts::of_default_branch", 1, |_f, a| async move {
            // A fixture of its own: the runs are made runs of the default branch.
            let g = Fixture::new().await?;
            sqlx::query("UPDATE runs SET kind = 'branch', ref_name = 'main', sha = id")
                .execute(g.pool())
                .await?;
            sqlx::query("UPDATE projects SET default_branch = 'main'")
                .execute(g.pool())
                .await?;
            let mut seen = Vec::new();
            for index in 0..3 {
                for _ in artifacts::of_default_branch(&g.db, &a, g.pid(index), 0).await? {
                    seen.push(g.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("artifacts::ids", 1, |f, a| async move {
            Ok(artifacts::ids(&f.db, &a)
                .await?
                .iter()
                .map(|&id| f.pid(id as usize - 1))
                .collect())
        }),
        Entry::open(
            "artifacts::total",
            "one number for the server's disk limit: no row, and nothing of any one project",
        ),
        Entry::read("artifacts::of_project", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..3 {
                for _ in artifacts::of_project(&f.db, &a, f.pid(index)).await? {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        // A runner that serves the project, or an admin: the first step has no archive yet.
        // The run and the step are running, held by a runner.
        Entry::write(
            "artifacts::insert",
            Role::Admin,
            true,
            |f, a, i| async move {
                let runner = if a == f.access(Who::RunnerA) {
                    f.runner_a
                } else {
                    f.runner_any
                };
                sqlx::query("UPDATE runs SET state = 'running', runner_id = ? WHERE id = ?")
                    .bind(runner)
                    .bind(run_of(i))
                    .execute(f.pool())
                    .await?;
                sqlx::query("UPDATE steps SET state = 'running' WHERE run_id = ?")
                    .bind(run_of(i))
                    .execute(f.pool())
                    .await?;
                Ok(
                    artifacts::insert(&f.db, &a, runner, (run_of(i), 0), SHA, 1, 0)
                        .await?
                        .is_some(),
                )
            },
        ),
        Entry::write(
            "artifacts::delete",
            Role::Maintainer,
            false,
            |f, a, i| async move { Ok(artifacts::delete(&f.db, &a, i as i64 + 1).await?) },
        ),
    ]
}
