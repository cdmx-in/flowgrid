//! The leak-matrix entries and seed rows of `db::runs`, `db::runs_list` and `db::runs_home`.
//!
//! Per project: a queued run (`31_000 + 10 * i`) with two queued steps, and a run that failed after a
//! minute, held by the shared runner (`201 + 10 * i`), with two finished steps. The projects
//! area seeds a queued run of its own (100 + i); reads that return runs keep to the ids of `mine`.

use super::{Entry, Fixture, Who};
use crate::server::auth::Role;
use crate::server::db::runs_home as home;
use crate::server::db::runs_list::{self, Filters};
use crate::server::db::{Access, runs};

/// The first id of the runs seeded here.
const MINE: i64 = 31_000;

/// Whether a run is one this file seeded: other areas seed runs of their own, which the reads
/// return too.
fn mine(id: i64) -> bool {
    (MINE..MINE + 100).contains(&id)
}

/// The id of a queued run (`+ 1`: the finished one) of project `index`; a run that is not there
/// for the project that is not.
fn run_of(index: usize) -> i64 {
    if index < 3 {
        MINE + 10 * index as i64
    } else {
        9_999
    }
}

pub async fn seed(f: &Fixture) -> anyhow::Result<()> {
    for (i, project) in f.projects.iter().enumerate() {
        let queued = run_of(i);
        for (id, state, runner, started, finished, error) in [
            (queued, "queued", None, None, None, ""),
            (
                queued + 1,
                "failure",
                Some(f.runner_any),
                Some(1000),
                Some(1060),
                "step test failed",
            ),
        ] {
            sqlx::query(
                "INSERT INTO runs (id, project_id, number, state, kind, job, runner_id, error,
                                   created_at, started_at, finished_at)
                 VALUES (?, ?, ?, ?, 'manual', '', ?, ?, 0, ?, ?)",
            )
            .bind(id)
            .bind(project)
            .bind(id - queued + 1)
            .bind(state)
            .bind(runner)
            .bind(error)
            .bind(started)
            .bind(finished)
            .execute(f.pool())
            .await?;
            for (index, name) in ["checkout", "build"].into_iter().enumerate() {
                let step_state = if state == "queued" {
                    "queued"
                } else {
                    "success"
                };
                sqlx::query(
                    "INSERT INTO steps (run_id, step_index, name, state) VALUES (?, ?, ?, ?)",
                )
                .bind(id)
                .bind(index as i64)
                .bind(name)
                .bind(step_state)
                .execute(f.pool())
                .await?;
            }
        }
    }
    // A dedicated runner that serves all three projects: the links `dedicated` finds.
    let dedicated =
        crate::server::fixtures::runner(f.pool(), "dedicated", "linux", 1, &"c".repeat(64)).await?;
    sqlx::query("UPDATE runners SET restricted = 1 WHERE id = ?")
        .bind(dedicated)
        .execute(f.pool())
        .await?;
    for project in &f.projects {
        sqlx::query("INSERT INTO runner_projects (runner_id, project_id) VALUES (?, ?)")
            .bind(dedicated)
            .bind(project)
            .execute(f.pool())
            .await?;
    }
    Ok(())
}

/// The runner a caller of this kind acts for: the restricted one for `RunnerA`, the shared one for
/// everyone else.
fn runner_of(f: &Fixture, a: &Access) -> i64 {
    if *a == f.access(Who::RunnerA) {
        f.runner_a
    } else {
        f.runner_any
    }
}

/// A private copy of the fixture where only project `index` has a run inside the window of the
/// aggregates (`created_at` 0 to 5000): what an aggregate counts can then be told by project.
async fn alone(index: usize) -> anyhow::Result<Fixture> {
    let g = Fixture::new().await?;
    sqlx::query("UPDATE runs SET created_at = 9000000 WHERE project_id != ?")
        .bind(g.pid(index))
        .execute(g.pool())
        .await?;
    Ok(g)
}

/// The project of each run id in `ids`.
async fn projects_of(f: &Fixture, ids: &[i64]) -> anyhow::Result<Vec<i64>> {
    let mut out = Vec::new();
    for id in ids {
        out.push(
            sqlx::query_scalar("SELECT project_id FROM runs WHERE id = ?")
                .bind(id)
                .fetch_one(f.pool())
                .await?,
        );
    }
    Ok(out)
}

/// What a write entry arranges: the queued run of the project is running, held by `runner`.
async fn start(f: &Fixture, index: usize, runner: i64) -> anyhow::Result<()> {
    sqlx::query("UPDATE runs SET state = 'running', runner_id = ?, started_at = 5 WHERE id = ?")
        .bind(runner)
        .bind(run_of(index))
        .execute(f.pool())
        .await?;
    Ok(())
}

/// A copy of the fixture where each project's finished run is a successful tag build with
/// measured steps: no other area seeds one.
async fn measured() -> anyhow::Result<Fixture> {
    let g = Fixture::new().await?;
    for index in 0..3 {
        sqlx::query("UPDATE runs SET state = 'success', kind = 'tag' WHERE id = ?")
            .bind(run_of(index) + 1)
            .execute(g.pool())
            .await?;
        sqlx::query("UPDATE steps SET started_at = 1, finished_at = 5 WHERE run_id = ?")
            .bind(run_of(index) + 1)
            .execute(g.pool())
            .await?;
    }
    Ok(g)
}

fn like(f: &Fixture, index: usize) -> runs::Like<'static> {
    runs::Like {
        project_id: f.pid(index),
        before: i64::MAX,
        kind: "tag",
        ref_name: "",
        limit: 20,
    }
}

pub fn entries() -> Vec<Entry> {
    vec![
        // ---- runs.rs: reads
        Entry::read("runs::repo_url_is_empty", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                if runs::repo_url_is_empty(&f.db, &a, f.pid(index))
                    .await?
                    .is_some()
                {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("runs::url_pipeline", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                if runs::url_pipeline(&f.db, &a, f.pid(index)).await?.is_some() {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("runs::next_claimable", 1, |_f, a| async move {
            // Its own copy: taking a run is how the next one is found.
            let g = Fixture::new().await?;
            let runner = runner_of(&g, &a);
            let mut seen = Vec::new();
            while let Some(c) = runs::next_claimable(&g.db, &a, runner, 10).await? {
                if mine(c.id) {
                    seen.push(c.project_id);
                }
                sqlx::query("UPDATE runs SET state = 'running' WHERE id = ?")
                    .bind(c.id)
                    .execute(g.pool())
                    .await?;
            }
            Ok(seen)
        }),
        Entry::read("runs::expired", 1, |_f, a| async move {
            let g = Fixture::new().await?;
            for index in 0..3 {
                start(&g, index, g.runner_any).await?;
            }
            sqlx::query("UPDATE runs SET lease_expires_at = 1 WHERE state = 'running'")
                .execute(g.pool())
                .await?;
            let ids = runs::expired(&g.db, &a, 100).await?;
            projects_of(&g, &ids).await
        }),
        Entry::read("runs::held_state", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                if runs::held_state(&f.db, &a, run_of(index) + 1, f.runner_any)
                    .await?
                    .is_some()
                {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("runs::built", 1, |_f, a| async move {
            let g = Fixture::new().await?;
            let mut seen = Vec::new();
            for index in 0..3 {
                start(&g, index, g.runner_any).await?;
            }
            for index in 0..=3 {
                if runs::built(&g.db, &a, run_of(index)).await?.is_some() {
                    seen.push(g.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("runs::step_exists", 4, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                for run in [run_of(index), run_of(index) + 1] {
                    for step in 0..=1 {
                        if runs::step_exists(&f.db, &a, run, step).await? {
                            seen.push(f.pid(index));
                        }
                    }
                }
            }
            Ok(seen)
        }),
        Entry::read("runs::state_of", 2, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                for run in [run_of(index), run_of(index) + 1] {
                    if runs::state_of(&f.db, &a, run).await?.is_some() {
                        seen.push(f.pid(index));
                    }
                }
            }
            Ok(seen)
        }),
        Entry::read("runs::projects", 1, |f, a| async move {
            Ok(runs::projects(&f.db, &a)
                .await?
                .into_iter()
                .map(|p| p.id)
                .collect())
        }),
        Entry::read("runs::project", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                if runs::project(&f.db, &a, f.pid(index)).await?.is_some() {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("runs::project_runs", 2, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                for run in runs::project_runs(&f.db, &a, f.pid(index), i64::MAX, 50).await? {
                    if mine(run.id) {
                        seen.push(f.pid(index));
                    }
                }
            }
            Ok(seen)
        }),
        Entry::read("runs::id_by_number", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                if let Some(run) = runs::id_by_number(&f.db, &a, f.pid(index), 1).await?
                    && mine(run)
                {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("runs::signature", 2, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                for run in [run_of(index), run_of(index) + 1] {
                    if runs::signature(&f.db, &a, run).await?.is_some() {
                        seen.push(f.pid(index));
                    }
                }
            }
            Ok(seen)
        }),
        Entry::read("runs::detail", 2, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                for run in [run_of(index), run_of(index) + 1] {
                    if let Some(d) = runs::detail(&f.db, &a, run).await? {
                        seen.push(d.project_id);
                    }
                }
            }
            Ok(seen)
        }),
        Entry::read("runs::steps", 4, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                for run in [run_of(index), run_of(index) + 1] {
                    for _ in runs::steps(&f.db, &a, run).await? {
                        seen.push(f.pid(index));
                    }
                }
            }
            Ok(seen)
        }),
        Entry::read("runs::queued_before", 1, |f, a| async move {
            Ok(runs::queued_before(&f.db, &a, 100)
                .await?
                .into_iter()
                .filter(|r| mine(r.id))
                .map(|r| r.project_id)
                .collect())
        }),
        Entry::read("runs::timed", 2, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                for run in [run_of(index), run_of(index) + 1] {
                    if let Some(t) = runs::timed(&f.db, &a, run).await? {
                        seen.push(t.project_id);
                    }
                }
            }
            Ok(seen)
        }),
        Entry::read("runs::baseline", 1, |_f, a| async move {
            let g = measured().await?;
            let mut seen = Vec::new();
            for index in 0..=3 {
                let of = like(&g, index);
                for _ in runs::baseline(&g.db, &a, of).await? {
                    seen.push(g.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("runs::baseline_steps", 2, |_f, a| async move {
            let g = measured().await?;
            let mut seen = Vec::new();
            for index in 0..=3 {
                let of = like(&g, index);
                for _ in runs::baseline_steps(&g.db, &a, of).await? {
                    seen.push(g.pid(index));
                }
            }
            Ok(seen)
        }),
        // ---- runs_list.rs
        Entry::read("runs_list::list", 2, |f, a| async move {
            let page =
                runs_list::list(&f.db, &a, &Filters::default(), None, None, 50, true).await?;
            Ok(page
                .rows
                .into_iter()
                .filter(|r| mine(r.id))
                .map(|r| r.project_id)
                .collect())
        }),
        // ---- runs_home.rs
        Entry::read("runs_home::cards", 1, |f, a| async move {
            Ok(home::cards(&f.db, &a, 48)
                .await?
                .into_iter()
                .map(|c| c.id)
                .collect())
        }),
        Entry::read("runs_home::marks", 2, |f, a| async move {
            Ok(home::marks(&f.db, &a, 48, 10)
                .await?
                .into_iter()
                .filter(|m| mine(m.id))
                .map(|m| m.project_id)
                .collect())
        }),
        Entry::read("runs_home::failed", 1, |_f, a| async move {
            // The newest run of a project that was not skipped decides: the other areas' runs
            // are skipped in a copy of its own.
            let g = Fixture::new().await?;
            sqlx::query("UPDATE runs SET state = 'skipped' WHERE id NOT BETWEEN ? AND ?")
                .bind(MINE)
                .bind(MINE + 99)
                .execute(g.pool())
                .await?;
            Ok(home::failed(&g.db, &a, 20)
                .await?
                .into_iter()
                .map(|r| r.project_id)
                .collect())
        }),
        Entry::read("runs_home::active", 1, |f, a| async move {
            Ok(home::active(&f.db, &a, 30)
                .await?
                .into_iter()
                .filter(|r| mine(r.id))
                .map(|r| r.project_id)
                .collect())
        }),
        Entry::read("runs_home::stuck", 1, |f, a| async move {
            Ok(home::stuck(&f.db, &a, 100, 20)
                .await?
                .into_iter()
                .filter(|r| mine(r.id))
                .map(|r| r.project_id)
                .collect())
        }),
        Entry::read("runs_home::dedicated", 1, |f, a| async move {
            let dedicated: i64 =
                sqlx::query_scalar("SELECT id FROM runners WHERE name = 'dedicated'")
                    .fetch_one(f.pool())
                    .await?;
            let ids: Vec<i64> = (0..=3).map(|i| f.pid(i)).collect();
            Ok(home::dedicated(&f.db, &a, &ids)
                .await?
                .into_iter()
                .filter(|l| l.runner_id == dedicated)
                .map(|l| l.project_id)
                .collect())
        }),
        Entry::read("runs_home::counts", 1, |_f, a| async move {
            let mut seen = Vec::new();
            for index in 0..3 {
                let g = alone(index).await?;
                if home::counts(&g.db, &a, -1, 5000).await?.runs > 0 {
                    seen.push(g.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("runs_home::middle_durations", 1, |_f, a| async move {
            let mut seen = Vec::new();
            for index in 0..3 {
                let g = alone(index).await?;
                if !home::middle_durations(&g.db, &a, -1, 5000, 100)
                    .await?
                    .is_empty()
                {
                    seen.push(g.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::open(
            "runs_home::fleet",
            "the runners that are not revoked, with no project in it: what a run waits for is server status",
        ),
        Entry::open(
            "runs::queued_total",
            "a count of the queue as a whole, which has one cap; no row of a project is shown",
        ),
        Entry::open(
            "runs::waiters",
            "the runner fleet towards one project: whether a dedicated runner serves it is looked up with the access (see `a_dedicated_runner_serves_only_projects_the_access_sees`)",
        ),
        // ---- runs.rs: writes
        Entry::write(
            "runs::create",
            Role::Operator,
            false,
            |f, a, index| async move {
                let run = runs::NewRun {
                    project_id: f.pid(index),
                    state: "queued",
                    error: "",
                    job: "",
                    kind: "manual",
                    ref_name: "",
                    branch: "",
                    sha: "",
                    author: "",
                    message: "",
                    fork: false,
                    now: 5,
                    finished: None,
                };
                Ok(runs::create(&f.db, &a, &run, &["checkout"])
                    .await?
                    .is_some())
            },
        ),
        Entry::write(
            "runs::set_waited",
            Role::Operator,
            false,
            |f, a, index| async move { Ok(runs::set_waited(&f.db, &a, run_of(index), "busy").await?) },
        ),
        Entry::write("runs::take", Role::Admin, true, |f, a, index| async move {
            let runner = runner_of(&f, &a);
            Ok(runs::take(&f.db, &a, runner, run_of(index), 100, 10).await?)
        }),
        Entry::write(
            "runs::give_back",
            Role::Admin,
            true,
            |f, a, index| async move {
                start(&f, index, runner_of(&f, &a)).await?;
                Ok(runs::give_back(&f.db, &a, run_of(index), 70, "again").await?)
            },
        ),
        Entry::write(
            "runs::heartbeat",
            Role::Admin,
            true,
            |f, a, index| async move {
                let runner = runner_of(&f, &a);
                start(&f, index, runner).await?;
                Ok(runs::heartbeat(&f.db, &a, runner, run_of(index), 100)
                    .await?
                    .is_some())
            },
        ),
        Entry::write(
            "runs::renew_all",
            Role::Admin,
            false,
            |f, a, index| async move {
                start(&f, index, f.runner_any).await?;
                runs::renew_all(&f.db, &a, 777).await?;
                let lease: Option<i64> =
                    sqlx::query_scalar("SELECT lease_expires_at FROM runs WHERE id = ?")
                        .bind(run_of(index))
                        .fetch_optional(f.pool())
                        .await?;
                Ok(lease == Some(777))
            },
        ),
        Entry::write(
            "runs::finish_step",
            Role::Admin,
            true,
            |f, a, index| async move {
                Ok(runs::finish_step(&f.db, &a, run_of(index), 1, "success", Some(0), 5).await?)
            },
        ),
        Entry::write(
            "runs::end",
            Role::Operator,
            false,
            |f, a, index| async move {
                Ok(runs::end(&f.db, &a, run_of(index), "cancelled", "", 50)
                    .await?
                    .is_some())
            },
        ),
        Entry::write(
            "runs::request_cancel",
            Role::Operator,
            false,
            |f, a, index| async move {
                start(&f, index, f.runner_any).await?;
                Ok(runs::request_cancel(&f.db, &a, run_of(index)).await?)
            },
        ),
    ]
}

#[tokio::test]
async fn a_dedicated_runner_serves_only_projects_the_access_sees() -> anyhow::Result<()> {
    use crate::server::db::runs::waiters;
    let f = Fixture::new().await?;
    // Of the two runners the fixture has, the shared one serves everything and the restricted one
    // (`runner_a`) project A; the dedicated one added by the seed serves all three.
    let serving = |who: Who, index: usize| {
        let (f, a) = (f.clone(), f.access(who));
        async move {
            Ok::<usize, anyhow::Error>(
                waiters(&f.db, &a, f.pid(index))
                    .await?
                    .iter()
                    .filter(|w| w.serves)
                    .count(),
            )
        }
    };
    // Admin: the shared runner and the dedicated one everywhere, `runner_a` in A.
    assert_eq!(serving(Who::Admin, 0).await?, 3);
    assert_eq!(serving(Who::Admin, 1).await?, 2);
    // A member of B asks about A: what she may not see is not served by a dedicated runner.
    assert_eq!(serving(Who::MemberB, 0).await?, 1);
    assert_eq!(serving(Who::MemberB, 1).await?, 2);
    Ok(())
}
