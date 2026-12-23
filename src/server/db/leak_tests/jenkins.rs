//! The leak-matrix entries and seed rows of `db::jenkins`.
//!
//! Everything in the Jenkins migration is admin-only. The one project-owned part is the project a
//! job became (`jenkins_jobs.project_id`): `project_names` shows its name, and is a read entry.
//! The rest is `Entry::open`, and `the_admin_only_functions_refuse_everyone_else` proves the gate.

use super::{EVERYONE, Entry, Fixture};
use crate::server::db::jenkins;

/// One connection, with a job that became each of the three projects.
pub async fn seed(f: &Fixture) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO jenkins_connections (id, name, base_url, username, created_at, updated_at)
         VALUES (1, 'seed', 'https://jenkins.example', 'svc', 0, 0)",
    )
    .execute(f.pool())
    .await?;
    for (i, project) in f.projects.iter().enumerate() {
        sqlx::query(
            "INSERT INTO jenkins_jobs (id, jenkins_connection_id, path, kind, classification, status,
                                       project_id, imported_at, seen_at, updated_at)
             VALUES (?, 1, ?, 'freestyle', 'ready', 'imported', ?, 0, 0, 0)",
        )
        .bind(200 + i as i64)
        .bind(format!("job-{i}"))
        .bind(project)
        .execute(f.pool())
        .await?;
    }
    Ok(())
}

const ADMIN_ONLY: &str = "admin-only: Jenkins migration data is not project-owned";

pub fn entries() -> Vec<Entry> {
    vec![
        Entry::read("jenkins::project_names", 1, |f, a| async move {
            // The function returns names; the matrix wants the project of each row.
            let mut ids = Vec::new();
            for row in jenkins::project_names(&f.db, &a, 1).await? {
                let id: i64 = sqlx::query_scalar("SELECT id FROM projects WHERE name = ?")
                    .bind(&row.name)
                    .fetch_one(f.pool())
                    .await?;
                ids.push(id);
            }
            Ok(ids)
        }),
        Entry::open("jenkins::candidates", ADMIN_ONLY),
        Entry::open("jenkins::connection", ADMIN_ONLY),
        Entry::open("jenkins::connections", ADMIN_ONLY),
        Entry::open("jenkins::delete_connection", ADMIN_ONLY),
        Entry::open("jenkins::fail_interrupted", ADMIN_ONLY),
        Entry::open("jenkins::fail_scan", ADMIN_ONLY),
        Entry::open("jenkins::insert_connection", ADMIN_ONLY),
        Entry::open("jenkins::inventory", ADMIN_ONLY),
        Entry::open("jenkins::job", ADMIN_ONLY),
        Entry::open("jenkins::jobs", ADMIN_ONLY),
        Entry::open(
            "jenkins::mark_imported",
            "admin-only: records the project the import just made on the job, in the import's own transaction",
        ),
        Entry::open("jenkins::progress", ADMIN_ONLY),
        Entry::open("jenkins::save_draft", ADMIN_ONLY),
        Entry::open("jenkins::save_scan", ADMIN_ONLY),
        Entry::open("jenkins::scan_state", ADMIN_ONLY),
        Entry::open("jenkins::set_token", ADMIN_ONLY),
        Entry::open("jenkins::start_scan", ADMIN_ONLY),
        Entry::open(
            "jenkins::still_free",
            "admin-only: asks whether a name is taken by ANY project, which is why it does not use the visibility rule",
        ),
        Entry::open(
            "jenkins::taken_names",
            "admin-only: every project name, because a name is unique whoever can see it",
        ),
        Entry::open("jenkins::update_connection", ADMIN_ONLY),
    ]
}

/// What the gate of each admin-only function says to someone who is not an admin: an error, and
/// no row read or changed.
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
            jenkins::connection(db, &a, 1).await.is_err(),
            jenkins::connections(db, &a).await.is_err(),
            jenkins::insert_connection(
                db,
                &a,
                0,
                &jenkins::NewConnection {
                    name: "n",
                    base_url: "https://x.example",
                    username: "u",
                    ca_pem: "",
                    allow_plain_http: false,
                },
            )
            .await
            .is_err(),
            jenkins::update_connection(db, &a, 1, 1, "n", "u", "")
                .await
                .is_err(),
            jenkins::set_token(db, &a, 1, None).await.is_err(),
            jenkins::delete_connection(db, &a, 1).await.is_err(),
            jenkins::scan_state(db, &a, 1).await.is_err(),
            jenkins::start_scan(db, &a, 1, 1).await.is_err(),
            jenkins::fail_interrupted(db, &a, 1).await.is_err(),
            jenkins::progress(db, &a, 1, "listing", 0, 0, 0)
                .await
                .is_err(),
            jenkins::fail_scan(db, &a, 1, 1, "x").await.is_err(),
            jenkins::jobs(db, &a, 1).await.is_err(),
            jenkins::job(db, &a, 200).await.is_err(),
            jenkins::inventory(db, &a, 1).await.is_err(),
            jenkins::save_draft(db, &a, 1, 200, "x").await.is_err(),
            jenkins::candidates(db, &a, 1, &[200]).await.is_err(),
            jenkins::taken_names(db, &a).await.is_err(),
            jenkins::still_free(db, &a, 200, "n").await.is_err(),
            jenkins::mark_imported(db, &a, 1, 200, f.projects[0])
                .await
                .is_err(),
        ];
        assert!(refused.iter().all(|r| *r), "{who:?}: {refused:?}");
        let (connections, jobs): (i64, i64) = sqlx::query_as(
            "SELECT (SELECT COUNT(*) FROM jenkins_connections), (SELECT COUNT(*) FROM jenkins_jobs WHERE status = 'imported')",
        )
        .fetch_one(f.pool())
        .await?;
        assert_eq!((connections, jobs), (1, 3), "{who:?} changed something");
    }
    Ok(())
}

/// The matrix runs this entry too; alone, another area's failing entry does not hide it.
#[tokio::test]
async fn the_project_a_job_became_is_seen_only_by_whoever_sees_the_project() -> anyhow::Result<()> {
    let entries = entries();
    let entry = entries
        .iter()
        .find(|e| e.method == "jenkins::project_names")
        .ok_or_else(|| anyhow::anyhow!("no entry"))?;
    assert_eq!(super::check_read(entry).await?, EVERYONE.len());
    Ok(())
}
