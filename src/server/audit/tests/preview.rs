//! Not a test: it fills a data directory with a log that has a past, to look at the pages.
//!
//! ```text
//! PREVIEW_DIR=/tmp/preview cargo test --offline --bin millgate audit::tests::preview -- --ignored --nocapture
//! ```
//!
//! The entries go through the real `audit` and `events` code, so the chain is real; only
//! their times are chosen. Then it deletes a user, a project and a runner that entries name.
//! The admin is `priya`, a maintainer of api-server is `sam`, both with the password
//! `preview-password-1`.

use super::super::events::{self, Event};
use super::super::insert_at;
use super::super::types::{ActorKind, ErrorKind, Outcome, TargetKind, Via};
use super::super::{Actor, Changes, Entry, Req, Subject};
use super::*;
use crate::server::db::Access;

const PASSWORD: &str = "preview-password-1";
const AGENTS: [&str; 4] = [
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36",
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Safari/605.1.15",
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:121.0) Gecko/20100101 Firefox/121.0",
    "curl/8.5.0",
];

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }
    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % n as u64).unwrap_or(0)
    }
}

fn who(
    id: i64,
    name: &str,
    role: &'static str,
    admin: bool,
    via: Via,
    credential: Option<i64>,
) -> Actor {
    Actor {
        kind: ActorKind::User,
        id: Some(id),
        name: name.to_owned(),
        role,
        is_admin: admin,
        via,
        credential_id: credential,
    }
}

/// Forty lines of pipeline, as they were and as they became.
fn pipelines() -> (String, String) {
    let mut before = String::from("clone: { depth: 1 }\ncache: [.cargo-home]\nsteps:\n");
    let mut after = before.clone();
    for k in 0..9 {
        let step = |image: &str, run: &str, timeout: Option<&str>| {
            let mut s = format!("  - name: step-{k}\n    image: {image}\n    run: {run}\n");
            if let Some(t) = timeout {
                s.push_str(&format!("    timeout: {t}\n"));
            }
            s
        };
        before.push_str(&step(
            "rust:1-slim",
            &format!("cargo test --locked -p crate-{k}"),
            None,
        ));
        after.push_str(&match k {
            1 => step(
                "rust:1-slim",
                "cargo test --locked --all-features -p crate-1",
                None,
            ),
            6 => step(
                "rust:1.100-slim",
                "cargo test --locked -p crate-6",
                Some("20m"),
            ),
            7 => String::new(),
            _ => step(
                "rust:1-slim",
                &format!("cargo test --locked -p crate-{k}"),
                None,
            ),
        });
    }
    after.push_str("  - name: publish\n    image: alpine:3.20\n    run: ./publish.sh --dry-run\n");
    (before, after)
}

#[tokio::test]
#[ignore = "fills a directory for looking at: set PREVIEW_DIR"]
async fn fill_a_data_directory_for_the_pages() -> anyhow::Result<()> {
    let target = PathBuf::from(std::env::var("PREVIEW_DIR")?);
    let (app, dir) = test_app().await?;
    let hash = auth::hash_password(&app, PASSWORD.into())
        .await
        .map_err(|_| anyhow::anyhow!("hash"))?;
    for (id, name, admin) in [
        (1, "priya", 1),
        (2, "raj", 0),
        (3, "sam", 0),
        (4, "wei", 0),
        (5, "temp-contractor", 0),
        (6, "zoe", 0),
    ] {
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, is_admin) VALUES (?, ?, ?, ?)",
        )
        .bind(id)
        .bind(name)
        .bind(&hash)
        .bind(admin)
        .execute(&app.db)
        .await?;
    }
    let pipeline = pipelines().0;
    for (id, name) in [
        (1, "api-server"),
        (2, "billing"),
        (3, "web-frontend"),
        (4, "old-experiment"),
        (
            5,
            "data-pipeline-with-a-very-long-name-to-see-how-narrow-cells-wrap-in-the-table-and-the-dialog",
        ),
    ] {
        crate::server::fixtures::project_with_id(
            &app.db,
            id,
            name,
            "https://example.com/r",
            "linux",
            &pipeline,
        )
        .await?;
    }
    for (id, name) in [
        (1, "build-01"),
        (2, "build-02"),
        (3, "retired-runner"),
        (4, "deploy-eu"),
    ] {
        sqlx::query("INSERT INTO runners (id, name, capacity, credential_hash, protocol_version, last_seen_at) VALUES (?, ?, 2, ?, 2, ?)")
            .bind(id).bind(name).bind(auth::hash_token(name)).bind(now()).execute(&app.db).await?;
        crate::server::fixtures::runner_labels(&app.db, id, "linux").await?;
    }
    for (u, p, role) in [
        (2, 1, "operator"),
        (3, 1, "maintainer"),
        (4, 1, "viewer"),
        (3, 2, "viewer"),
        (5, 4, "viewer"),
    ] {
        member(&app, u, p, role).await?;
    }
    for run in 1..=60 {
        sqlx::query("INSERT INTO runs (id, project_id, state, created_at, number, kind, ref_name) VALUES (?1, ?2, 'success', ?3, ?1, 'manual', '')")
            .bind(run).bind(1 + run % 3).bind(now()).execute(&app.db).await?;
    }

    let priya = who(1, "priya", "admin", true, Via::Session, None);
    let people = [
        who(1, "priya", "admin", true, Via::Session, None),
        who(2, "raj", "operator", false, Via::Session, None),
        who(3, "sam", "maintainer", false, Via::Sso, None),
        who(4, "wei", "viewer", false, Via::ApiToken, Some(3)),
        who(6, "Zoë 🚀", "member", false, Via::Session, None),
        who(5, "temp-contractor", "viewer", false, Via::Session, None),
    ];
    let projects = [
        (1, "api-server"),
        (2, "billing"),
        (3, "web-frontend"),
        (4, "old-experiment"),
        (
            5,
            "data-pipeline-with-a-very-long-name-to-see-how-narrow-cells-wrap-in-the-table-and-the-dialog",
        ),
    ];
    let runners = [
        (1, "build-01"),
        (2, "build-02"),
        (3, "retired-runner"),
        (4, "deploy-eu"),
    ];
    let (before_yaml, after_yaml) = pipelines();
    let mut rng = Rng(7);
    let end = now();
    let day = 86_400;

    // What happens, in the order it was done: (time, entry).
    let mut entries: Vec<(i64, Entry)> = Vec::new();
    let mut at = end - 14 * day;
    let mut n = 0u32;
    while at < end - 20 {
        at += 600 + i64::try_from(rng.below(5400))?;
        if at >= end - 20 {
            break;
        }
        n += 1;
        let who_ = people[rng.below(people.len())].clone();
        let (pid, pname) = projects[rng.below(projects.len())];
        let (rid, rname) = runners[rng.below(runners.len())];
        let user = people[rng.below(people.len())].clone();
        let address = format!("10.0.{}.{}", rng.below(4), 2 + rng.below(200));
        let agent = AGENTS[rng.below(AGENTS.len())];
        let mut c = Changes::default();
        let entry = match n % 29 {
            0..=3 => Entry::new("auth.login", who_.clone())
                .target(Subject::user(who_.id.unwrap_or(0), &who_.name)),
            4 => {
                c.number("attempts", None, Some(i64::try_from(1 + rng.below(6))?));
                Entry::new("auth.login_failed", Actor::anonymous())
                    .target(Subject::user(user.id.unwrap_or(0), &user.name))
                    .outcome(Outcome::Failed, ErrorKind::WrongPassword)
                    .changes(c)
            }
            5 => Entry::new("auth.login_failed", Actor::anonymous())
                .outcome(Outcome::Failed, ErrorKind::UnknownUser),
            6 => Entry::new("auth.logout", who_.clone())
                .target(Subject::user(who_.id.unwrap_or(0), &who_.name)),
            7 => {
                c.bool("disabled", Some(false), Some(true));
                Entry::new("user.disabled", priya.clone())
                    .target(Subject::user(user.id.unwrap_or(0), &user.name))
                    .changes(c)
            }
            8 => {
                c.bool("disabled", Some(true), Some(false));
                Entry::new("user.enabled", priya.clone())
                    .target(Subject::user(user.id.unwrap_or(0), &user.name))
                    .changes(c)
            }
            9 => {
                c.role(
                    "role",
                    None,
                    Some(["viewer", "operator", "maintainer"][rng.below(3)]),
                );
                Entry::new("member.added", priya.clone())
                    .target(Subject::user(user.id.unwrap_or(0), &user.name))
                    .project(pid, pname)
                    .changes(c)
            }
            10 => {
                c.role("role", Some("viewer"), Some("maintainer"));
                Entry::new("member.role_changed", priya.clone())
                    .target(Subject::user(user.id.unwrap_or(0), &user.name))
                    .project(pid, pname)
                    .changes(c)
            }
            11 => {
                c.role("role", Some("operator"), None);
                Entry::new("member.removed", priya.clone())
                    .target(Subject::user(user.id.unwrap_or(0), &user.name))
                    .project(pid, pname)
                    .changes(c)
            }
            12 => {
                c.text("name", Some(pname), Some(&format!("{pname}-v2")));
                c.csv(
                    "labels",
                    Some("linux"),
                    Some(["linux,gpu", "linux,arm64", "arm64"][rng.below(3)]),
                );
                Entry::new("project.updated", priya.clone())
                    .target(Subject::project(pid, pname))
                    .project(pid, pname)
                    .changes(c)
            }
            13 | 14 => {
                c.long_text("pipeline", Some(&before_yaml), Some(&after_yaml));
                Entry::new("project.pipeline_changed", people[2].clone())
                    .target(Subject::project(pid, pname))
                    .project(pid, pname)
                    .note("10 steps")
                    .changes(c)
            }
            15 => Entry::new("run.triggered", who_.clone())
                .target(Subject::run(1 + i64::from(n) % 60, 1 + i64::from(n) % 60))
                .project(pid, pname),
            16 => Entry::new("run.cancel_requested", who_.clone())
                .target(Subject::run(1 + i64::from(n) % 60, 1 + i64::from(n) % 60))
                .project(pid, pname),
            17 => {
                c.bool("paused", Some(false), Some(true));
                Entry::new("runner.paused", priya.clone())
                    .target(Subject::runner(rid, rname))
                    .changes(c)
            }
            18 => {
                c.bool("paused", Some(true), Some(false));
                Entry::new("runner.resumed", priya.clone())
                    .target(Subject::runner(rid, rname))
                    .changes(c)
            }
            19 => {
                c.bool("dedicated", Some(false), Some(true));
                c.list(
                    "projects",
                    Some(&["api-server".to_owned()]),
                    Some(&["api-server".to_owned(), "billing".to_owned()]),
                );
                Entry::new("runner.scope_changed", priya.clone())
                    .target(Subject::runner(rid, rname))
                    .changes(c)
            }
            20 => {
                c.text("scope", None, Some(["shared", "dedicated"][rng.below(2)]));
                Entry::new("runner.token_created", priya.clone()).changes(c)
            }
            21 => Entry::new("access.denied", user.clone())
                .target(Subject::project(pid, pname))
                .project(pid, pname)
                .outcome(Outcome::Denied, ErrorKind::NotFound)
                .note("POST /api/v1/projects/{id}/runs"),
            22 => {
                c.number("event_retention_days", Some(90), Some(60));
                c.number("audit_retention_days", Some(0), Some(0));
                Entry::new("settings.log_retention_changed", priya.clone())
                    .target(Subject::new(TargetKind::Setting, None, "Log retention"))
                    .changes(c)
            }
            23 => {
                c.secret("password");
                Entry::new("user.password_reset", priya.clone())
                    .target(Subject::user(user.id.unwrap_or(0), &user.name))
                    .changes(c)
            }
            24 => {
                c.secret("password");
                Entry::new("auth.password_changed", who_.clone())
                    .target(Subject::user(who_.id.unwrap_or(0), &who_.name))
                    .changes(c)
            }
            25 => Entry::new("auth.password_change_failed", who_.clone())
                .target(Subject::user(who_.id.unwrap_or(0), &who_.name))
                .outcome(Outcome::Failed, ErrorKind::WrongPassword),
            26 => Entry::new("login.widget_created", priya.clone())
                .target(Subject::new(TargetKind::SsoProvider, Some(1), "Okta"))
                .note("a name no one registered"),
            27 => {
                c.bool("admin", Some(false), Some(true));
                Entry::new("user.admin_granted", priya.clone())
                    .target(Subject::user(user.id.unwrap_or(0), &user.name))
                    .changes(c)
            }
            _ => {
                c.text("format", None, Some(["csv", "json"][rng.below(2)]));
                Entry::new("audit.exported", priya.clone())
                    .target(Subject::new(TargetKind::AuditLog, None, "Audit log"))
                    .note("no filter")
                    .changes(c)
            }
        };
        let mut entry = entry;
        entry.req = Req {
            id: format!("{:016x}", rng.next() << 8 | rng.next()),
            address: Some(address),
            user_agent: agent.to_owned(),
        };
        entries.push((at, entry));
    }

    // A few that show what the page does with what is odd.
    let odd = end - 3 * 3600;
    let mut c = Changes::default();
    c.text("name", Some("api-server"), Some(&"x".repeat(2400)));
    entries.push((
        odd,
        Entry::new("project.updated", priya.clone())
            .target(Subject::project(1, "api-server"))
            .project(1, "api-server")
            .changes(c),
    ));
    for (k, name) in [
        "<script>alert(1)</script>",
        "עמית \u{202e}reversed\u{202c} text",
        "Zoë 🚀 \"quotes\" & <b>bold</b>",
        "=HYPERLINK(\"http://evil.example\")",
    ]
    .iter()
    .enumerate()
    {
        let mut c = Changes::default();
        c.text("name", Some("before"), Some(name));
        let odd_actor = who(7, name, "member", false, Via::Session, None);
        entries.push((
            odd + 60 * (k as i64 + 1),
            Entry::new("project.updated", odd_actor)
                .target(Subject::project(2, name))
                .project(2, name)
                .changes(c),
        ));
    }
    let mut c = Changes::default();
    c.secret("password");
    c.text("username", None, Some("temp-contractor"));
    c.bool("admin", None, Some(false));
    entries.push((
        end - 13 * day,
        Entry::new("user.created", priya.clone())
            .target(Subject::user(5, "temp-contractor"))
            .changes(c),
    ));
    let mut c = Changes::default();
    c.text("name", None, Some("old-experiment"));
    c.text("repo_url", None, Some("https://example.com/old"));
    entries.push((
        end - 12 * day,
        Entry::new("project.created", priya.clone())
            .target(Subject::project(4, "old-experiment"))
            .project(4, "old-experiment")
            .changes(c),
    ));
    entries.push((
        end - 12 * day + 5,
        Entry::new("runner.registered", Actor::runner(3, "retired-runner"))
            .target(Subject::runner(3, "retired-runner")),
    ));
    entries.push((
        end - 2 * day,
        Entry::new("auth.lockout", Actor::anonymous())
            .target(Subject::user(2, "raj"))
            .outcome(Outcome::Denied, ErrorKind::LockedOut),
    ));
    entries.push((
        end - 2 * day + 30,
        Entry::new("auth.setup_completed", Actor::system()).target(Subject::user(1, "priya")),
    ));
    entries.push((
        end - 90,
        Entry::new("runner.revoked", priya.clone())
            .target(Subject::runner(3, "retired-runner"))
            .changes({
                let mut c = Changes::default();
                c.bool("revoked", Some(false), Some(true));
                c
            }),
    ));
    entries.push((
        end - 60,
        Entry::new("auth.login", priya.clone()).target(Subject::user(1, "priya")),
    ));
    entries.sort_by_key(|e| e.0);

    // The older part of a long log, so that the list is longer than a count can be.
    let many: usize = std::env::var("PREVIEW_MANY")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut old = Vec::new();
    for i in 0..many {
        let t = end - 31 * day - i64::try_from(i)? * 1700;
        let p = &people[i % 4];
        let mut e =
            Entry::new("auth.login", p.clone()).target(Subject::user(p.id.unwrap_or(0), &p.name));
        e.req = Req {
            id: format!("{i:016x}"),
            address: Some(format!("10.1.{}.{}", i % 7, 2 + i % 200)),
            user_agent: AGENTS[i % 4].to_owned(),
        };
        old.push((t, e));
    }
    old.sort_by_key(|e| e.0);
    old.append(&mut entries);

    let db = &app.store;
    for (t, e) in old {
        insert_at(db, e, t).await?;
    }

    // The events: runs and their lives, runners, polling, sign-ins, a flood.
    let mut at = end - 14 * day;
    let mut run = 0i64;
    let db = &app.store;
    let put = |t: i64, ev: Event| (t, ev);
    let mut list: Vec<(i64, Event)> = Vec::new();
    while at < end - 20 {
        at += 400 + i64::try_from(rng.below(3600))?;
        if at + 1000 >= end - 20 {
            break;
        }
        run += 1;
        let id = 1 + run % 60;
        let (pid, pname) = projects[rng.below(3)];
        let (rid, rname) = runners[rng.below(2)];
        let dur = 30 + i64::try_from(rng.below(900))?;
        let trigger = [
            "push to branch main",
            "pull request #12",
            "tag v1.4.0",
            "started by hand",
        ][rng.below(4)];
        list.push(put(
            at,
            Event::new("run.created")
                .target(Subject::run(id, run))
                .project(pid, pname)
                .value(trigger),
        ));
        list.push(put(
            at + 4,
            Event::new("run.started")
                .actor(Actor::runner(rid, rname))
                .target(Subject::run(id, run))
                .project(pid, pname),
        ));
        let ending = match rng.below(10) {
            0 | 1 => "run.failed",
            2 => "run.cancelled",
            3 => "run.timed_out",
            4 if run % 7 == 0 => "run.lost",
            _ => "run.succeeded",
        };
        let mut ev = Event::new(ending)
            .target(Subject::run(id, run))
            .project(pid, pname)
            .duration(dur);
        if ending == "run.failed" {
            ev = ev.value("step test exited with 101");
        }
        list.push(put(at + 4 + dur, ev));
        if run % 23 == 0 {
            list.push(put(
                at + 60,
                Event::new("runner.offline").target(Subject::runner(rid, rname)),
            ));
            list.push(put(
                at + 900,
                Event::new("runner.online").target(Subject::runner(rid, rname)),
            ));
        }
        if run % 31 == 0 {
            list.push(put(
                at,
                Event::new("poll.failed")
                    .target(Subject::project(pid, pname))
                    .project(pid, pname)
                    .value("GitHub answered 502"),
            ));
            list.push(put(
                at + 1800,
                Event::new("poll.recovered")
                    .target(Subject::project(pid, pname))
                    .project(pid, pname),
            ));
        }
        if run % 17 == 0 {
            list.push(put(
                at,
                Event::new("auth.signed_in").actor(people[rng.below(4)].clone()),
            ));
        }
        if run % 41 == 0 {
            list.push(put(
                at,
                Event::new("auth.unknown_user_attempts")
                    .address(Some("203.0.113.9"))
                    .count(30 + i64::try_from(rng.below(300))?),
            ));
        }
        if run % 53 == 0 {
            list.push(put(
                at,
                Event::new("access.denied")
                    .actor(people[3].clone())
                    .target(Subject::project(2, "billing"))
                    .value("GET /api/v1/projects/{id}")
                    .count(4),
            ));
        }
    }
    list.push(put(
        end - 14 * day,
        Event::new("system.started")
            .target(Subject::new(TargetKind::System, None, "MillGate"))
            .value("0.1.0"),
    ));
    list.push(put(
        end - 600,
        Event::new("forge.rate_limited")
            .target(Subject::new(TargetKind::Integration, None, "GitHub"))
            .duration(540),
    ));
    list.push(put(
        end - 60,
        Event::new("forge.rate_limit_ended").target(Subject::new(
            TargetKind::Integration,
            None,
            "GitHub",
        )),
    ));
    list.sort_by_key(|e| e.0);
    for (t, ev) in list {
        events::record(db, ev).await?;
        sqlx::query("UPDATE events SET created_at = ?1, last_occurred_at = ?1 WHERE id = (SELECT MAX(id) FROM events)").bind(t).execute(&app.db).await?;
    }

    // What the entries name, and is gone.
    sqlx::raw_sql("DELETE FROM members WHERE user_id = 5; DELETE FROM sessions WHERE user_id = 5; DELETE FROM users WHERE id = 5;
                   DELETE FROM projects WHERE id = 4; DELETE FROM runners WHERE id = 3;").execute(&app.db).await?;
    super::super::maintain::verify(&app, &Access::system(), true, true).await?;
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&app.db)
        .await?;
    std::fs::create_dir_all(target.join("logs"))?;
    std::fs::copy(dir.join("millgate.db"), target.join("millgate.db"))?;
    eprintln!(
        "filled {} (admin priya, maintainer sam, password {PASSWORD}): {} entries, {} events",
        target.display(),
        count(&app, "SELECT COUNT(*) FROM audit_entries").await?,
        count(&app, "SELECT COUNT(*) FROM events").await?
    );
    done(dir)
}

/// What a person with a hold of the database file could do to a copy: change one entry
/// behind the chain's back, so that the page that shows the chain has something to say.
#[tokio::test]
#[ignore = "changes a copy of the preview directory: set PREVIEW_DIR"]
async fn change_an_entry_of_a_copy_behind_the_chains_back() -> anyhow::Result<()> {
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    let target = PathBuf::from(std::env::var("PREVIEW_DIR")?);
    let db = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(target.join("millgate.db")))
        .await?;
    sqlx::raw_sql(
        "DROP TRIGGER audit_entries_no_update;
         UPDATE audit_entries SET actor_name = 'mallory' WHERE id = (SELECT MAX(id) - 40 FROM audit_entries);",
    )
    .execute(&db)
    .await?;
    Ok(())
}
