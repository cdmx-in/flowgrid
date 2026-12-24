//! THE LEAK MATRIX: no repository function shows or changes another project's data.
//!
//! One fixture: three projects (A, B, C), five users, two runners, four API tokens, and rows of
//! every project-owned table in each project (each area's `seed`). Every repository function that
//! takes an [`Access`] has an [`Entry`] in its area's file here, and a meta-test fails for a
//! function that has none:
//!
//! * `Entry::read`: run as every access in [`Who`]; what comes back must be exactly the rows of
//!   the projects that access may see (`per_project` of each), no more and no fewer.
//! * `Entry::write`: tried by every access on every project, and on one that does not exist,
//!   each on a fresh copy of the fixture. It changes something only for an access that sees the
//!   project and holds at least the role, and says the same ("nothing changed") for a project
//!   it may not touch as for one that is not there.
//! * `Entry::open`: not project-owned data (an admin-only table, the caller's own rows, ...),
//!   with the reason.
//!
//! How to add a repository function: see docs/CODING_STANDARDS.md ("How to add a query").

use super::{Access, Db};
use crate::server::auth::Role;
use sqlx::SqlitePool;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

mod ai;
mod artifacts;
mod audit;
mod forge;
mod gate;
mod health;
mod jenkins;
mod notify;
mod projects;
mod registries;
mod runners;
mod runs;
mod secrets;
mod sessions;
mod shipping;
mod sso;
mod tokens;
mod users;

/// Who asks. Every row of this list runs against every entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    Admin,
    /// Maintainer of A.
    MemberA,
    /// Viewer of B.
    MemberB,
    /// Operator of A and viewer of B.
    MemberAB,
    NoProjects,
    /// A restricted runner that serves A.
    RunnerA,
    /// A runner that is not restricted.
    RunnerAny,
    /// A write token of `MemberAB`, with no project list: A and B, as operator and viewer.
    TokenAllAB,
    /// A write token of `MemberAB` limited to A.
    TokenA,
    /// A write token of the admin with no project list.
    TokenAdminAll,
    /// A write token of the admin limited to A.
    TokenAdminA,
    System,
}

pub const EVERYONE: [Who; 12] = [
    Who::Admin,
    Who::MemberA,
    Who::MemberB,
    Who::MemberAB,
    Who::NoProjects,
    Who::RunnerA,
    Who::RunnerAny,
    Who::TokenAllAB,
    Who::TokenA,
    Who::TokenAdminAll,
    Who::TokenAdminA,
    Who::System,
];

/// Who may do admin work: an admin by session, and the system. An admin's API token may not, whatever
/// its scope and project list: a token acts as an operator at most, and the second lock of the data
/// layer (`require_admin`) must hold even if a route were ever declared open to tokens.
pub fn administers(who: Who) -> bool {
    matches!(who, Who::Admin | Who::System)
}

/// The ids of the base fixture. A clone is cheap; `db` is its own copy of the database.
#[derive(Clone)]
pub struct Fixture {
    pub db: Db,
    /// A, B and C.
    pub projects: [i64; 3],
    pub admin: i64,
    pub user_a: i64,
    pub user_b: i64,
    pub user_ab: i64,
    pub user_none: i64,
    pub runner_a: i64,
    pub runner_any: i64,
    pub token_all_ab: i64,
    pub token_a: i64,
    pub token_admin_all: i64,
    pub token_admin_a: i64,
    /// The directory of this copy of the database: removed when the last clone is gone. A matrix
    /// makes thousands of copies in a run, 600 KB each, and used to leave every one behind.
    _dir: Option<Arc<Dir>>,
}

struct Dir(std::path::PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A project id that does not exist.
pub const MISSING: i64 = 9_999;

impl Fixture {
    /// A fresh copy of the seeded database.
    pub async fn new() -> anyhow::Result<Fixture> {
        static TEMPLATE: tokio::sync::OnceCell<(std::path::PathBuf, Arc<Fixture>)> =
            tokio::sync::OnceCell::const_new();
        let (template, ids) = TEMPLATE
            .get_or_try_init(|| async {
                let dir = test_dir()?;
                let db = Db::open(&dir).await?;
                let fixture = seed(db).await?;
                // Everything into the main file, so that it can be copied alone.
                sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
                    .execute(fixture.pool())
                    .await?;
                fixture.pool().close().await;
                anyhow::Ok((dir, Arc::new(Fixture { ..fixture })))
            })
            .await?;
        let dir = test_dir()?;
        std::fs::copy(template.join("flowgrid.db"), dir.join("flowgrid.db"))?;
        let db = Db::open(&dir).await?;
        // The directory is the database's, and goes with the last clone of this fixture.
        Ok(Fixture {
            db,
            _dir: Some(Arc::new(Dir(dir))),
            ..(**ids).clone()
        })
    }

    pub fn pool(&self) -> &SqlitePool {
        self.db.pool()
    }

    /// The project with this index (0 = A, 1 = B, 2 = C); 3 is one that does not exist.
    pub fn pid(&self, index: usize) -> i64 {
        self.projects.get(index).copied().unwrap_or(MISSING)
    }

    pub fn access(&self, who: Who) -> Access {
        let token = |user, token, all_projects, admin| Access::Token {
            user,
            token,
            all_projects,
            admin,
            cap: Role::Operator,
        };
        match who {
            Who::Admin => Access::Admin { user: self.admin },
            Who::MemberA => Access::Member { user: self.user_a },
            Who::MemberB => Access::Member { user: self.user_b },
            Who::MemberAB => Access::Member { user: self.user_ab },
            Who::NoProjects => Access::Member {
                user: self.user_none,
            },
            Who::RunnerA => Access::Runner {
                runner: self.runner_a,
            },
            Who::RunnerAny => Access::Runner {
                runner: self.runner_any,
            },
            Who::TokenAllAB => token(self.user_ab, self.token_all_ab, true, false),
            Who::TokenA => token(self.user_ab, self.token_a, false, false),
            Who::TokenAdminAll => token(self.admin, self.token_admin_all, true, true),
            Who::TokenAdminA => token(self.admin, self.token_admin_a, false, true),
            Who::System => Access::System,
        }
    }

    /// The role `who` has in project `index`, as far as the access goes. `None`: the project is
    /// not visible, or the access has no role (a runner).
    pub fn role(&self, who: Who, index: usize) -> Option<Role> {
        let clamp = |r: Role| r.min(Role::Operator);
        match (who, index) {
            (_, 3..) => None,
            (Who::Admin | Who::System, _) => Some(Role::Admin),
            (Who::MemberA, 0) => Some(Role::Maintainer),
            (Who::MemberB, 1) => Some(Role::Viewer),
            (Who::MemberAB, 0) => Some(Role::Operator),
            (Who::MemberAB, 1) => Some(Role::Viewer),
            (Who::TokenAllAB, 0) => Some(clamp(Role::Operator)),
            (Who::TokenAllAB, 1) => Some(Role::Viewer),
            (Who::TokenA, 0) => Some(clamp(Role::Operator)),
            (Who::TokenAdminAll, _) => Some(clamp(Role::Admin)),
            (Who::TokenAdminA, 0) => Some(clamp(Role::Admin)),
            _ => None,
        }
    }

    /// Whether a runner of this kind serves project `index`.
    fn runner_sees(&self, who: Who, index: usize) -> bool {
        index < 3 && matches!((who, index), (Who::RunnerAny, _) | (Who::RunnerA, 0))
    }

    /// The projects `who` may see, by index.
    pub fn sees(&self, who: Who) -> Vec<usize> {
        (0..3)
            .filter(|&i| self.role(who, i).is_some() || self.runner_sees(who, i))
            .collect()
    }
}

fn test_dir() -> anyhow::Result<std::path::PathBuf> {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/test-data")
        .join(crate::server::auth::random_token("leak")?);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// The base rows by plain SQL, then every area's own.
async fn seed(db: Db) -> anyhow::Result<Fixture> {
    let pool = db.pool().clone();
    for (id, name, admin) in [
        (1, "admin", 1),
        (2, "user_a", 0),
        (3, "user_b", 0),
        (4, "user_ab", 0),
        (5, "user_none", 0),
    ] {
        sqlx::query("INSERT INTO users (id, email, password_hash, is_admin) VALUES (?, ?, 'x', ?)")
            .bind(id)
            .bind(name)
            .bind(admin)
            .execute(&pool)
            .await?;
    }
    let names = ["alpha", "bravo", "charlie"];
    for (i, name) in names.iter().enumerate() {
        let id = 10 + i as i64;
        crate::server::fixtures::project_with_id(
            &pool,
            id,
            name,
            &format!("https://git.example/{name}.git"),
            "linux",
            "steps: []",
        )
        .await?;
    }
    for (user, project, role) in [
        (2, 10, "maintainer"),
        (3, 11, "viewer"),
        (4, 10, "operator"),
        (4, 11, "viewer"),
    ] {
        sqlx::query("INSERT INTO members (user_id, project_id, role) VALUES (?, ?, ?)")
            .bind(user)
            .bind(project)
            .bind(role)
            .execute(&pool)
            .await?;
    }
    let runner_a =
        crate::server::fixtures::runner(&pool, "runner-a", "linux", 2, &"a".repeat(64)).await?;
    let runner_any =
        crate::server::fixtures::runner(&pool, "runner-any", "linux", 2, &"b".repeat(64)).await?;
    sqlx::query("UPDATE runners SET restricted = 1 WHERE id = ?")
        .bind(runner_a)
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO runner_projects (runner_id, project_id) VALUES (?, 10)")
        .bind(runner_a)
        .execute(&pool)
        .await?;
    let mut tokens = Vec::new();
    for (i, (user, all)) in [(4, 1), (4, 0), (1, 1), (1, 0)].into_iter().enumerate() {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO api_tokens (user_id, name, public_id, secret_hash, scope, all_projects, created_at)
             VALUES (?, ?, ?, ?, 'write', ?, 0) RETURNING id",
        )
        .bind(user)
        .bind(format!("token {i}"))
        .bind(format!("pub{i:09}"))
        .bind(format!("{i:064}"))
        .bind(all)
        .fetch_one(&pool)
        .await?;
        if all == 0 {
            sqlx::query("INSERT INTO api_token_projects (api_token_id, project_id) VALUES (?, 10)")
                .bind(id)
                .execute(&pool)
                .await?;
        }
        tokens.push(id);
    }
    let fixture = Fixture {
        db,
        projects: [10, 11, 12],
        admin: 1,
        user_a: 2,
        user_b: 3,
        user_ab: 4,
        user_none: 5,
        runner_a,
        runner_any,
        token_all_ab: tokens[0],
        token_a: tokens[1],
        token_admin_all: tokens[2],
        token_admin_a: tokens[3],
        _dir: None,
    };
    audit::seed(&fixture).await?;
    forge::seed(&fixture).await?;
    gate::seed(&fixture).await?;
    health::seed(&fixture).await?;
    jenkins::seed(&fixture).await?;
    notify::seed(&fixture).await?;
    projects::seed(&fixture).await?;
    registries::seed(&fixture).await?;
    runners::seed(&fixture).await?;
    runs::seed(&fixture).await?;
    secrets::seed(&fixture).await?;
    artifacts::seed(&fixture).await?;
    sessions::seed(&fixture).await?;
    shipping::seed(&fixture).await?;
    sso::seed(&fixture).await?;
    tokens::seed(&fixture).await?;
    users::seed(&fixture).await?;
    Ok(fixture)
}

// ---- Entries --------------------------------------------------------------------------------

type ReadFuture = Pin<Box<dyn Future<Output = anyhow::Result<Vec<i64>>> + Send>>;
type WriteFuture = Pin<Box<dyn Future<Output = anyhow::Result<bool>> + Send>>;

pub enum Kind {
    Read {
        /// Rows each visible project has in what the function returns.
        per_project: usize,
        /// Whether a runner sees the rows (of the projects it serves). `false` for what only a
        /// user has, such as a role.
        runners: bool,
        run: Box<dyn Fn(Fixture, Access) -> ReadFuture + Send + Sync>,
    },
    Write {
        /// The least role that may do it. A runner has none.
        min: Role,
        /// Whether a runner that serves the project may do it (a claim, a heartbeat).
        runner_ok: bool,
        /// Tries it on project `index` (3: one that does not exist). `true`: it changed a row.
        attempt: Box<dyn Fn(Fixture, Access, usize) -> WriteFuture + Send + Sync>,
    },
    Open(&'static str),
}

pub struct Entry {
    /// `module::function`, as the file names it: `audit::read::audit_page`.
    pub method: &'static str,
    pub kind: Kind,
}

impl Entry {
    /// A read. `run` returns the project id of every row the function returned, one per row.
    pub fn read<F, Fut>(method: &'static str, per_project: usize, run: F) -> Entry
    where
        F: Fn(Fixture, Access) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = anyhow::Result<Vec<i64>>> + Send + 'static,
    {
        Entry {
            method,
            kind: Kind::Read {
                per_project,
                runners: true,
                run: Box::new(move |f, a| Box::pin(run(f, a))),
            },
        }
    }

    /// For what only a user has (a role): a runner gets nothing.
    pub fn users_only(mut self) -> Entry {
        if let Kind::Read { runners, .. } = &mut self.kind {
            *runners = false;
        }
        self
    }

    pub fn write<F, Fut>(method: &'static str, min: Role, runner_ok: bool, attempt: F) -> Entry
    where
        F: Fn(Fixture, Access, usize) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = anyhow::Result<bool>> + Send + 'static,
    {
        Entry {
            method,
            kind: Kind::Write {
                min,
                runner_ok,
                attempt: Box::new(move |f, a, i| Box::pin(attempt(f, a, i))),
            },
        }
    }

    pub fn open(method: &'static str, reason: &'static str) -> Entry {
        Entry {
            method,
            kind: Kind::Open(reason),
        }
    }
}

pub fn entries() -> Vec<Entry> {
    let mut all = Vec::new();
    all.extend(ai::entries());
    all.extend(artifacts::entries());
    all.extend(audit::entries());
    all.extend(forge::entries());
    all.extend(gate::entries());
    all.extend(health::entries());
    all.extend(jenkins::entries());
    all.extend(notify::entries());
    all.extend(projects::entries());
    all.extend(registries::entries());
    all.extend(runners::entries());
    all.extend(runs::entries());
    all.extend(secrets::entries());
    all.extend(sessions::entries());
    all.extend(shipping::entries());
    all.extend(sso::entries());
    all.extend(tokens::entries());
    all.extend(users::entries());
    all
}

// ---- The tests ------------------------------------------------------------------------------

#[tokio::test]
async fn the_fixture_has_the_visibility_the_matrix_assumes() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    let sees = |who| f.sees(who);
    assert_eq!(sees(Who::Admin), [0, 1, 2]);
    assert_eq!(sees(Who::MemberA), [0]);
    assert_eq!(sees(Who::MemberB), [1]);
    assert_eq!(sees(Who::MemberAB), [0, 1]);
    assert!(sees(Who::NoProjects).is_empty());
    assert_eq!(sees(Who::RunnerA), [0]);
    assert_eq!(sees(Who::RunnerAny), [0, 1, 2]);
    assert_eq!(sees(Who::TokenAllAB), [0, 1]);
    assert_eq!(sees(Who::TokenA), [0]);
    assert_eq!(sees(Who::TokenAdminAll), [0, 1, 2]);
    assert_eq!(sees(Who::TokenAdminA), [0]);
    assert_eq!(sees(Who::System), [0, 1, 2]);
    Ok(())
}

/// Runs a read entry as everyone and compares. The number of runs.
async fn check_read(entry: &Entry) -> anyhow::Result<usize> {
    let Kind::Read {
        per_project,
        runners,
        run,
    } = &entry.kind
    else {
        return Ok(0);
    };
    let base = Fixture::new().await?;
    for who in EVERYONE {
        let mut got = run(base.clone(), base.access(who)).await?;
        got.sort_unstable();
        let runner = matches!(who, Who::RunnerA | Who::RunnerAny);
        let mut want: Vec<i64> = base
            .sees(who)
            .into_iter()
            .filter(|_| *runners || !runner)
            .flat_map(|i| std::iter::repeat_n(base.projects[i], *per_project))
            .collect();
        want.sort_unstable();
        anyhow::ensure!(
            got == want,
            "{} as {who:?}: the project ids of the rows it returned are {got:?}, and that access may see {want:?}",
            entry.method
        );
    }
    Ok(EVERYONE.len())
}

/// Tries a write entry as everyone on every project and on one that is not there, each on a
/// fresh fixture. The number of attempts.
async fn check_write(entry: &Entry) -> anyhow::Result<usize> {
    let Kind::Write {
        min,
        runner_ok,
        attempt,
    } = &entry.kind
    else {
        return Ok(0);
    };
    let mut ran = 0;
    for who in EVERYONE {
        for index in 0..=3 {
            let f = Fixture::new().await?;
            let changed = attempt(f.clone(), f.access(who), index).await?;
            let allowed = match who {
                Who::RunnerA | Who::RunnerAny => *runner_ok && f.runner_sees(who, index),
                _ => f.role(who, index).is_some_and(|r| r >= *min),
            };
            anyhow::ensure!(
                changed == allowed,
                "{} as {who:?} on project {index}: it changed something: {changed}; the access may: {allowed}",
                entry.method
            );
            ran += 1;
        }
    }
    Ok(ran)
}

#[tokio::test]
async fn every_scoped_read_returns_exactly_what_the_access_may_see() -> anyhow::Result<()> {
    let mut ran = 0;
    for entry in entries() {
        ran += check_read(&entry).await?;
    }
    eprintln!("leak matrix: {ran} read runs");
    Ok(())
}

#[tokio::test]
async fn a_write_changes_only_what_the_access_may_change_and_says_nothing_else()
-> anyhow::Result<()> {
    let mut ran = 0;
    for entry in entries() {
        ran += check_write(&entry).await?;
    }
    eprintln!("leak matrix: {ran} write attempts");
    Ok(())
}

#[tokio::test]
async fn the_matrix_itself_catches_a_function_that_forgets_the_rule() -> anyhow::Result<()> {
    use crate::server::db::Sql;
    // A read that lists every project, whoever asks.
    let leaky_read = Entry::read("x::leaky", 1, |f, _a| async move {
        let ids: Vec<i64> = Sql::new("SELECT id FROM projects WHERE 1 = 1")
            .column(&f.db)
            .await?;
        Ok(ids)
    });
    assert!(check_read(&leaky_read).await.is_err());
    let guarded_read = Entry::read("x::guarded", 1, |f, a| async move {
        let ids: Vec<i64> = Sql::new("SELECT id FROM projects WHERE 1 = 1")
            .within(&a, "id")
            .column(&f.db)
            .await?;
        Ok(ids)
    });
    assert_eq!(check_read(&guarded_read).await?, EVERYONE.len());
    // A write that checks nothing, one that checks visibility only, and one that checks the role.
    let write = |min: Option<Role>| {
        move |f: Fixture, a: Access, i: usize| async move {
            let mut q = Sql::new("UPDATE projects SET name = name WHERE id = ").bind(f.pid(i));
            q = match min {
                None => q,
                Some(min) => q.within_role(&a, "id", min),
            };
            Ok(q.exec(&f.db).await? > 0)
        }
    };
    assert!(
        check_write(&Entry::write("x::open", Role::Operator, false, write(None)))
            .await
            .is_err()
    );
    for min in [Role::Viewer, Role::Operator, Role::Maintainer, Role::Admin] {
        let entry = Entry::write("x::checked", min, false, write(Some(min)));
        assert_eq!(check_write(&entry).await?, EVERYONE.len() * 4, "{min:?}");
    }
    // Declaring a lower role than the function checks is caught too.
    let wrong = Entry::write("x::wrong", Role::Viewer, false, write(Some(Role::Operator)));
    assert!(check_write(&wrong).await.is_err());
    Ok(())
}

/// Every `pub async fn` of the repositories, which are free functions: each takes an `Access`, or
/// is listed with `Entry::open` and the reason it does not (a lookup before anyone is signed in).
fn repository_functions() -> Vec<String> {
    fn walk(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<String>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .expect("db dir")
            .map(|e| e.expect("entry").path())
            .collect();
        entries.sort();
        for path in entries {
            let name = path
                .file_name()
                .expect("name")
                .to_string_lossy()
                .into_owned();
            if path.is_dir() {
                if !matches!(name.as_str(), "entity" | "leak_tests") {
                    walk(&path, root, out);
                }
                continue;
            }
            let skip = !name.ends_with(".rs")
                || name.ends_with("_tests.rs")
                || matches!(name.as_str(), "access.rs" | "sql.rs" | "tests.rs")
                || (path.parent() == Some(root) && name == "mod.rs");
            if skip {
                continue;
            }
            let rel = path
                .strip_prefix(root)
                .expect("under root")
                .with_extension("");
            let mut module: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            if module.last().is_some_and(|m| m == "mod") {
                module.pop();
            }
            let text = std::fs::read_to_string(&path).expect("read");
            // Only the code above the tests of the file.
            let code = text.split("\n#[cfg(test)]").next().unwrap_or_default();
            let lines: Vec<&str> = code.lines().collect();
            for line in &lines {
                assert!(
                    !line.trim_start().starts_with("pub async fn ") || !line.starts_with(' '),
                    "{}: repositories are free functions, not methods: {line}",
                    path.display()
                );
                let Some(rest) = line.strip_prefix("pub async fn ") else {
                    continue;
                };
                let fn_name: String = rest
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                out.push(format!("{}::{fn_name}", module.join("::")));
            }
        }
    }
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/server/db");
    let mut out = Vec::new();
    walk(&root, &root, &mut out);
    out.sort();
    out
}

#[test]
fn every_open_entry_says_why() {
    for entry in entries() {
        if let Kind::Open(why) = entry.kind {
            assert!(why.len() > 8, "{} is open without a reason", entry.method);
        }
    }
}

#[test]
fn every_repository_function_is_in_the_matrix() {
    let found = repository_functions();
    let listed: Vec<&str> = {
        let mut v: Vec<&str> = entries().iter().map(|e| e.method).collect();
        v.sort_unstable();
        v
    };
    let all = entries();
    let count = |f: fn(&Kind) -> bool| all.iter().filter(|e| f(&e.kind)).count();
    eprintln!(
        "leak matrix: {} repository functions, {} reads, {} writes, {} open",
        found.len(),
        count(|k| matches!(k, Kind::Read { .. })),
        count(|k| matches!(k, Kind::Write { .. })),
        count(|k| matches!(k, Kind::Open(_)))
    );
    let mut seen = std::collections::BTreeSet::new();
    for name in &listed {
        assert!(seen.insert(*name), "{name} is in the matrix twice");
    }
    let missing: Vec<&String> = found
        .iter()
        .filter(|f| !listed.contains(&f.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "repository functions that are not in the leak matrix (add an Entry in db/leak_tests/<area>.rs: read, write, or open with the reason): {missing:#?}"
    );
    let stale: Vec<&&str> = listed
        .iter()
        .filter(|l| !found.iter().any(|f| f == **l))
        .collect();
    assert!(
        stale.is_empty(),
        "matrix entries without a repository function (renamed or removed?): {stale:#?}"
    );
}

#[test]
fn the_matrix_is_not_empty_once_the_repositories_exist() {
    // A guard against a scanner that finds nothing and passes: the repositories of the access
    // layer itself are always there.
    assert!(
        !repository_functions().is_empty() || entries().is_empty(),
        "entries without functions"
    );
}
