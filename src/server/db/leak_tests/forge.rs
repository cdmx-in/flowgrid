//! The leak-matrix entries and seed rows of `db::forge`, `db::github` and `db::bitbucket`.
//!
//! The three base projects are projects by URL, and a project never becomes a forge project. So
//! what only a forge project has (`followed`, `disconnect`, ...) is tried on a TWIN: a GitHub
//! project made on the spot with the members, token lists and runner lists of the project it
//! stands for, so that every access sees and may do the same on it. A read maps the twins it
//! gets back to the projects they stand for.

use super::{Entry, Fixture, MISSING, Who};
use crate::server::auth::Role;
use crate::server::db::{bitbucket, connect, forge, github, projects};

/// What a project that follows a forge has: its refs, its poll row and its hook.
pub async fn seed(f: &Fixture) -> anyhow::Result<()> {
    for (i, project) in f.projects.iter().enumerate() {
        for (kind, name) in [("branch", "main"), ("tag", "v1")] {
            sqlx::query(
                "INSERT INTO project_refs (project_id, kind, ref_name, sha) VALUES (?, ?, ?, ?)",
            )
            .bind(project)
            .bind(kind)
            .bind(name)
            .bind("a".repeat(40))
            .execute(f.pool())
            .await?;
        }
        sqlx::query("INSERT INTO project_polls (project_id) VALUES (?)")
            .bind(project)
            .execute(f.pool())
            .await?;
        sqlx::query(
            "INSERT INTO project_hooks (project_id, hook_key, hook_secret) VALUES (?, ?, x'00')",
        )
        .bind(project)
        .bind(hook_key(i))
        .execute(f.pool())
        .await?;
    }
    Ok(())
}

fn hook_key(index: usize) -> String {
    format!("fghook_seed{index}")
}

/// A GitHub project that stands for project `index` (3: for none, the id that is not there).
pub(super) async fn twin(f: &Fixture, index: usize) -> anyhow::Result<i64> {
    let Some(&of) = f.projects.get(index) else {
        return Ok(MISSING);
    };
    let id = 20 + index as i64;
    let pool = f.pool();
    sqlx::query("INSERT OR IGNORE INTO projects (id, name, source_kind) VALUES (?, ?, 'github')")
        .bind(id)
        .bind(format!("org/twin{index}"))
        .execute(pool)
        .await?;
    // The database makes the poll row.
    sqlx::query(
        "INSERT OR IGNORE INTO project_github_sources
           (project_id, github_repo_id, github_installation_id, full_name) VALUES (?, ?, 7, ?)",
    )
    .bind(id)
    .bind(900 + index as i64)
    .bind(format!("org/twin{index}"))
    .execute(pool)
    .await?;
    for copy in [
        "INSERT OR IGNORE INTO members (user_id, project_id, role) SELECT user_id, ?, role FROM members WHERE project_id = ?",
        "INSERT OR IGNORE INTO api_token_projects (api_token_id, project_id) SELECT api_token_id, ? FROM api_token_projects WHERE project_id = ?",
        "INSERT OR IGNORE INTO runner_projects (runner_id, project_id) SELECT runner_id, ? FROM runner_projects WHERE project_id = ?",
    ] {
        sqlx::query(copy).bind(id).bind(of).execute(pool).await?;
    }
    Ok(id)
}

/// The project a twin stands for; anything else is returned as it is, so that a leak shows.
fn stands_for(f: &Fixture, id: i64) -> i64 {
    match id - 20 {
        i @ 0..=2 => f.projects[i as usize],
        _ => id,
    }
}

async fn twins(f: &Fixture) -> anyhow::Result<()> {
    for index in 0..3 {
        twin(f, index).await?;
    }
    Ok(())
}

pub fn entries() -> Vec<Entry> {
    const CREDENTIALS: &str = "the server's own sealed credentials, never returned by the API: read by its forge code (the poller, a checkout), not on behalf of a user";
    const ADMIN: &str = "settings of the server, not of a project: require_admin()";
    const MAKES: &str = "makes a project, which has no owner to check yet: require_admin()";
    vec![
        // ---- followed projects
        Entry::read("forge::followed", 1, |f, a| async move {
            twins(&f).await?;
            let all = forge::followed(&f.db, &a, None).await?;
            let mut seen: Vec<i64> = all.iter().map(|p| stands_for(&f, p.id)).collect();
            // By id: the same rows, and nothing for a project the access does not see.
            for index in 0..=3 {
                let id = twin(&f, index).await?;
                for p in forge::followed(&f.db, &a, Some(id)).await? {
                    anyhow::ensure!(seen.contains(&stands_for(&f, p.id)), "by id: {}", p.id);
                }
            }
            seen.sort_unstable();
            Ok(seen)
        }),
        Entry::read("forge::refs", 2, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                for _ in forge::refs(&f.db, &a, f.pid(index)).await? {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("forge::hook_forge_id", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                if forge::hook_forge_id(&f.db, &a, f.pid(index))
                    .await?
                    .is_some()
                {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("forge::statuses_due", 1, |f, a| async move {
            twins(&f).await?;
            for index in 0..3 {
                sqlx::query(
                    "INSERT OR IGNORE INTO runs (id, project_id, number, state, sha, created_at)
                     VALUES (?1, ?2, ?1, 'success', 'abc', 0)",
                )
                .bind(5000 + index as i64)
                .bind(twin(&f, index).await?)
                .execute(f.pool())
                .await?;
            }
            let due = forge::statuses_due(&f.db, &a).await?;
            Ok(due.iter().map(|d| stands_for(&f, d.project)).collect())
        }),
        // ---- what the poller keeps
        Entry::write(
            "forge::remember_ref",
            Role::Admin,
            false,
            |f, a, i| async move {
                Ok(
                    forge::remember_ref(&f.db, &a, f.pid(i), "branch", "other", &"b".repeat(40))
                        .await?,
                )
            },
        ),
        Entry::write(
            "forge::forget_ref",
            Role::Admin,
            false,
            |f, a, i| async move { Ok(forge::forget_ref(&f.db, &a, f.pid(i), "branch", "main").await?) },
        ),
        Entry::write(
            "forge::baselined",
            Role::Admin,
            false,
            |f, a, i| async move { Ok(forge::baselined(&f.db, &a, f.pid(i)).await?) },
        ),
        Entry::write(
            "forge::poll_result",
            Role::Admin,
            false,
            |f, a, i| async move { Ok(forge::poll_result(&f.db, &a, f.pid(i), "boom").await?) },
        ),
        Entry::write(
            "forge::default_branch",
            Role::Admin,
            false,
            |f, a, i| async move { Ok(forge::default_branch(&f.db, &a, f.pid(i), "main").await?) },
        ),
        Entry::write(
            "forge::github_renamed",
            Role::Admin,
            false,
            |f, a, i| async move {
                let id = twin(&f, i).await?;
                let tx = f.db.begin().await?;
                let done = forge::github_renamed(&tx, &a, id, "org/old", "org/new").await?;
                tx.commit().await?;
                Ok(done)
            },
        ),
        // The three base projects are by URL: one of them is connected.
        Entry::write(
            "connect::connect",
            Role::Admin,
            false,
            |f, a, i| async move {
                let tx = f.db.begin().await?;
                let source = connect::Source::Github {
                    installation: 7,
                    repo_id: 700,
                };
                let done = connect::connect(&tx, &a, f.pid(i), source, "org/new").await?;
                tx.commit().await?;
                Ok(done)
            },
        ),
        // The secrets leak tests seed one without a limit in each project.
        Entry::write(
            "connect::limit_open_secrets",
            Role::Admin,
            false,
            |f, a, i| async move {
                let tx = f.db.begin().await?;
                let named = connect::limit_open_secrets(&tx, &a, f.pid(i), "main").await?;
                tx.commit().await?;
                Ok(!named.is_empty())
            },
        ),
        Entry::write(
            "forge::disconnect",
            Role::Admin,
            false,
            |f, a, i| async move {
                let id = twin(&f, i).await?;
                let tx = f.db.begin().await?;
                let done = forge::disconnect(&tx, &a, id).await?;
                tx.commit().await?;
                Ok(done)
            },
        ),
        // ---- hooks
        Entry::open(
            "forge::hook_by_key",
            "a webhook delivery is public and proves itself by its signature: the key is 256 random bits and names the hook",
        ),
        Entry::open(
            "forge::hook_delivered",
            "called only after the signature of a delivery was verified; filtered by the hook's own key",
        ),
        Entry::write(
            "forge::hook_missed",
            Role::Admin,
            false,
            |f, a, i| async move { Ok(forge::hook_missed(&f.db, &a, f.pid(i)).await?) },
        ),
        Entry::write(
            "forge::hook_start",
            Role::Admin,
            false,
            |f, a, i| async move {
                let id = twin(&f, i).await?;
                let tx = f.db.begin().await?;
                let done =
                    forge::hook_start(&tx, &a, id, &(900 + i).to_string(), "fghook_new", b"sealed")
                        .await?;
                tx.commit().await?;
                Ok(done)
            },
        ),
        Entry::write(
            "forge::hook_made",
            Role::Admin,
            false,
            |f, a, i| async move {
                Ok(forge::hook_made(&f.db, &a, f.pid(i), &hook_key(i), "42").await?)
            },
        ),
        Entry::write(
            "forge::hook_failed",
            Role::Admin,
            false,
            |f, a, i| async move {
                let tx = f.db.begin().await?;
                let done = forge::hook_failed(&tx, &a, f.pid(i), &hook_key(i), "refused").await?;
                tx.commit().await?;
                Ok(done)
            },
        ),
        // ---- statuses
        Entry::write(
            "forge::status_sent",
            Role::Admin,
            false,
            |f, a, i| async move {
                // The run of project `i` that `projects::seed` made.
                Ok(forge::status_sent(&f.db, &a, 100 + i as i64, "success").await?)
            },
        ),
        // ---- making
        Entry::open("forge::add_github", MAKES),
        Entry::open("forge::add_bitbucket", MAKES),
        // ---- the apps
        Entry::open("github::credentials", CREDENTIALS),
        Entry::open("github::slug", ADMIN),
        Entry::open("github::repo_taken", ADMIN),
        Entry::open("github::connect", ADMIN),
        Entry::open("bitbucket::workspace", ADMIN),
        Entry::open("bitbucket::repo_taken", ADMIN),
        Entry::open("bitbucket::elsewhere", ADMIN),
        Entry::open("bitbucket::save_workspace", ADMIN),
        Entry::open("bitbucket::set_clone_token", ADMIN),
        Entry::open("bitbucket::set_clone_fallback", ADMIN),
        Entry::open("bitbucket::admin_token", CREDENTIALS),
        Entry::open("bitbucket::clone_token", CREDENTIALS),
        Entry::open("bitbucket::clone_state", CREDENTIALS),
    ]
}

#[tokio::test]
async fn the_forge_settings_and_new_projects_are_for_admins_only() -> anyhow::Result<()> {
    for who in super::EVERYONE {
        let f = Fixture::new().await?;
        let a = f.access(who);
        let admin = super::administers(who);
        let mut results = vec![
            github::slug(&f.db, &a).await.is_ok(),
            github::repo_taken(&f.db, &a, 1).await.is_ok(),
            github::connect(&f.db, &a, 1, "app", "client", b"sealed")
                .await
                .is_ok(),
            bitbucket::workspace(&f.db, &a).await.is_ok(),
            bitbucket::repo_taken(&f.db, &a, "{u}").await.is_ok(),
            bitbucket::elsewhere(&f.db, &a, "w").await.is_ok(),
            bitbucket::save_workspace(&f.db, &a, "w", b"sealed")
                .await
                .is_ok(),
            bitbucket::set_clone_token(&f.db, &a, b"sealed", "repository")
                .await
                .is_ok(),
            bitbucket::set_clone_fallback(&f.db, &a, 5).await.is_ok(),
        ];
        // The transaction holds the one connection: after the calls above.
        let tx = f.db.begin().await?;
        results.extend([
            projects::create(&tx, &a, "new", "https://h/r", "a", "")
                .await
                .is_ok(),
            forge::add_github(&tx, &a, 1, 5, "o/r", "").await.is_ok(),
            forge::add_bitbucket(&tx, &a, "{u}", "o/r", "")
                .await
                .is_ok(),
        ]);
        assert!(
            results.iter().all(|ok| *ok == admin),
            "{who:?}: {results:?}"
        );
        tx.rollback().await?;
    }
    Ok(())
}

/// What the matrix cannot say with url projects: a member of a project sees its twin and only that.
#[tokio::test]
async fn a_member_follows_the_forge_projects_of_their_own_projects_only() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    twins(&f).await?;
    for (who, want) in [
        (Who::Admin, vec![20, 21, 22]),
        (Who::MemberA, vec![20]),
        (Who::MemberAB, vec![20, 21]),
        (Who::NoProjects, vec![]),
        (Who::RunnerA, vec![20]),
        (Who::TokenA, vec![20]),
    ] {
        let seen: Vec<i64> = forge::followed(&f.db, &f.access(who), None)
            .await?
            .iter()
            .map(|p| p.id)
            .collect();
        assert_eq!(seen, want, "{who:?}");
    }
    Ok(())
}
