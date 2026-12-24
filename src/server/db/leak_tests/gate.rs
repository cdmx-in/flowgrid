//! The leak-matrix entries and seed rows of `db::gate`.
//!
//! Per project: a judged security run of the default branch (`41_000 + 10 * i`) with one finding
//! (`501 + i`), and one of another commit (`+ 1`) that is queued. Their ids are outside the range
//! the run reads of `runs.rs` keep to.

use super::forge::twin;
use super::{Entry, Fixture};
use crate::server::auth::Role;
use crate::server::db::gate::{self, Judged};

fn check_of(index: usize) -> i64 {
    if index < 3 {
        41_000 + 10 * index as i64
    } else {
        9_999
    }
}

fn finding_of(index: usize) -> i64 {
    501 + index as i64
}

fn sha(of: char) -> String {
    of.to_string().repeat(40)
}

pub async fn seed(f: &Fixture) -> anyhow::Result<()> {
    for (i, project) in f.projects.iter().enumerate() {
        for (id, state, commit, judged, on_default) in [
            (check_of(i), "success", sha('d'), Some(100), 100),
            // The default branch was here before.
            (check_of(i) + 1, "queued", sha('e'), None, 50),
        ] {
            sqlx::query(
                "INSERT INTO runs (id, project_id, number, state, kind, sha, gate, pool, job,
                                   created_at, judged_at, on_default_at)
                 VALUES (?1, ?2, ?1, ?3, 'branch', ?4, 'security', 'security', '', 0, ?5, ?6)",
            )
            .bind(id)
            .bind(project)
            .bind(state)
            .bind(commit)
            .bind(judged)
            .bind(on_default)
            .execute(f.pool())
            .await?;
            for (index, name) in ["checkout", "scan"].into_iter().enumerate() {
                sqlx::query(
                    "INSERT INTO steps (run_id, step_index, name, state)
                     VALUES (?, ?, ?, 'success')",
                )
                .bind(id)
                .bind(index as i64)
                .bind(name)
                .execute(f.pool())
                .await?;
            }
        }
        sqlx::query(
            "INSERT INTO findings (id, project_id, fingerprint, tool, rule_name, severity, path,
                                   title, first_seen_at, last_seen_at, ai_verdict, ai_model,
                                   ai_at, ai_rating)
             VALUES (?, ?, ?, 'semgrep', 'secret-rule', 'high', 'a.py', 'title', 1, 1, 'real',
                     'm', 10, 'right')",
        )
        .bind(finding_of(i))
        .bind(project)
        .bind("f".repeat(64))
        .execute(f.pool())
        .await?;
        sqlx::query(
            "INSERT INTO run_findings (run_id, finding_id, line, occurrences, is_new)
             VALUES (?, ?, 1, 1, 1)",
        )
        .bind(check_of(i))
        .bind(finding_of(i))
        .execute(f.pool())
        .await?;
    }
    Ok(())
}

pub fn entries() -> Vec<Entry> {
    vec![
        Entry::write(
            "gate::set_enabled",
            Role::Admin,
            false,
            |f, a, index| async move {
                // The fixture's projects are by URL, which have no check: a GitHub one stands
                // for each.
                let id = twin(&f, index).await?;
                Ok(gate::set_enabled(&f.db, &a, id, true).await?)
            },
        ),
        Entry::read("gate::checked", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                if gate::checked(&f.db, &a, f.pid(index), &sha('d')).await? {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::write(
            "gate::mark_default",
            Role::Admin,
            false,
            |f, a, index| async move {
                Ok(gate::mark_default(&f.db, &a, f.pid(index), &sha('e'), 200).await?)
            },
        ),
        Entry::read("gate::due", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                if gate::due(&f.db, &a, f.pid(index), &sha('d'), true, 1_000_000).await? {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("gate::queued", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                for _ in gate::queued(&f.db, &a, f.pid(index)).await? {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("gate::superseded", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                for _ in gate::superseded(&f.db, &a, f.pid(index), "branch", "", "[]").await? {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("gate::reporting", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                if gate::reporting(&f.db, &a, check_of(index), 1)
                    .await?
                    .is_some()
                {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::write(
            "gate::record",
            Role::Admin,
            true,
            |f, a, index| async move {
                let found = format!(
                    r#"[{{"fingerprint":"{}","rule":"r","severity":"high","path":"b","line":1,"title":"t","count":1}}]"#,
                    "0".repeat(64)
                );
                let scanned = gate::Scanned {
                    tool: "semgrep",
                    found: &found,
                    unscanned: 0,
                };
                Ok(gate::record(&f.db, &a, check_of(index), 1, scanned, 5).await?)
            },
        ),
        Entry::write("gate::judge", Role::Admin, true, |f, a, index| async move {
            // No report is expected and no step is broken: it judges, and finds the one.
            let judged = gate::judge(&f.db, &a, check_of(index), 0, 5).await?;
            Ok(judged == Some(Judged::Blocking(1)))
        }),
        Entry::read("gate::check", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                if gate::check(&f.db, &a, check_of(index)).await?.is_some() {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("gate::default_check", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                if gate::default_check(&f.db, &a, f.pid(index), true)
                    .await?
                    .is_some()
                {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("gate::findings", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                for _ in gate::findings(&f.db, &a, check_of(index), 10).await? {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("gate::named", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                if gate::named(&f.db, &a, f.pid(index), finding_of(index))
                    .await?
                    .is_some()
                {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::write(
            "gate::except",
            Role::Maintainer,
            false,
            |f, a, index| async move {
                let exception = Some(("accepted", 1_000));
                Ok(gate::except(&f.db, &a, f.pid(index), finding_of(index), exception).await?)
            },
        ),
        Entry::read("gate::triaging", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                if let Some(check) = gate::triaging(&f.db, &a, check_of(index)).await? {
                    seen.push(check.project_id);
                }
            }
            Ok(seen)
        }),
        Entry::read("gate::to_triage", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                for _ in gate::to_triage(&f.db, &a, check_of(index), 100, 50, 10).await? {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("gate::secret_paths", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                for _ in gate::secret_paths(&f.db, &a, check_of(index)).await? {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("gate::asked_since", 1, |f, a| async move {
            Ok(gate::asked_since(&f.db, &a, 0).await?)
        }),
        Entry::read("gate::ratings", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                if gate::ratings(&f.db, &a, f.pid(index)).await?.rated > 0 {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::write(
            "gate::keep_opinion",
            Role::Admin,
            false,
            |f, a, index| async move {
                // Of the default branch: the finding was seen there.
                let opinion = gate::Opinion {
                    verdict: "unsure",
                    from_default: true,
                    ..gate::Opinion::default()
                };
                let finding = finding_of(index);
                Ok(gate::keep_opinion(&f.db, &a, f.pid(index), finding, &opinion, 5).await?)
            },
        ),
        Entry::write(
            "gate::rate",
            Role::Maintainer,
            false,
            |f, a, index| async move {
                Ok(gate::rate(&f.db, &a, f.pid(index), finding_of(index), false).await?)
            },
        ),
        // Read by those who may start a run, so it is tried like a write.
        Entry::write(
            "gate::again",
            Role::Operator,
            false,
            |f, a, index| async move { Ok(gate::again(&f.db, &a, check_of(index)).await?.is_some()) },
        ),
    ]
}
