//! Kept files (`artifacts:`): received from the runner that holds the run, stored as they came,
//! handed to whoever may read the run, and removed when they are old. The server reads through
//! each one once, because a runner is not trusted to have looked, and never writes its files
//! out: what is inside is the build's, and only ever a download.

use super::audit::events::{self, Event};
use super::audit::{self, Actor, Entry, Subject};
use super::auth::{Caller, RunAccess, Runner};
use super::db::artifacts as repo;
use super::db::audit::names;
use super::db::{Access, runs};
use super::{App, Fail, Inner, api, edge, logs, metrics, now, runner_api};
use crate::protocol::ARTIFACT_ENTRIES;
use crate::runner::archive;
use axum::Extension;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};
use tokio::io::AsyncWriteExt;

const MIB: u64 = 1024 * 1024;
/// Free space an upload must leave on the data directory's disk: the database is there too.
const RESERVE: u64 = 1024 * MIB;
/// An upload file this old was left by a request that did not end properly.
const STALE: Duration = Duration::from_secs(24 * 60 * 60);

/// The limits of the store.
pub struct Store {
    /// The largest archive, and the most bytes of files, one step may keep.
    pub max: u64,
    /// The bytes all stored archives may take together.
    cap: u64,
    /// Days an archive is kept. 0: until someone deletes it.
    days: u32,
    /// Bytes of the uploads being received, which count against `cap` already.
    pending: Mutex<u64>,
}

impl Store {
    pub fn new(max_mb: u32, store_mb: u32, days: u32) -> Store {
        Store {
            max: u64::from(max_mb) * MIB,
            cap: u64::from(store_mb) * MIB,
            days,
            pending: Mutex::new(0),
        }
    }

    /// When an archive stored at `created_at` is removed, if ever.
    pub fn expires_at(&self, created_at: i64) -> Option<i64> {
        (self.days > 0).then(|| created_at + i64::from(self.days) * 86_400)
    }
}

impl Default for Store {
    fn default() -> Self {
        Store::new(100, 5120, 30)
    }
}

fn dir(app: &Inner) -> PathBuf {
    app.data_dir.join("artifacts")
}

fn path(app: &Inner, id: i64) -> PathBuf {
    dir(app).join(format!("{id}.tar.gz"))
}

/// The stored archive as a body. `None`: the file is gone.
pub(super) async fn open(app: &Inner, id: i64) -> std::io::Result<Option<Body>> {
    match tokio::fs::File::open(path(app, id)).await {
        Ok(file) => Ok(Some(logs::stream(Some(file)))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Room held for an upload in progress.
struct Reserved<'a>(&'a Store, u64);

impl Drop for Reserved<'_> {
    fn drop(&mut self) {
        if let Ok(mut pending) = self.0.pending.lock() {
            *pending = pending.saturating_sub(self.1);
        }
    }
}

/// Room for `len` more bytes, under the store's limit and with disk to spare.
async fn reserve(app: &App, len: u64) -> Result<Option<Reserved<'_>>, Fail> {
    let pending = {
        let mut pending = app
            .artifacts
            .pending
            .lock()
            .map_err(|_| anyhow::anyhow!("artifact store lock"))?;
        *pending = pending.saturating_add(len);
        *pending
    };
    let reserved = Reserved(&app.artifacts, len);
    let stored = u64::try_from(repo::total(&app.store).await?).unwrap_or(0);
    let disk = metrics::disk(app.data_dir.clone()).await;
    let fits = stored.saturating_add(pending) <= app.artifacts.cap
        && disk.is_none_or(|d| d.free.saturating_sub(pending) >= RESERVE);
    Ok(fits.then_some(reserved))
}

/// A temporary file, removed unless it was renamed away first.
struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[derive(serde::Deserialize)]
pub struct Claimed {
    sha256: String,
}

/// Reads what the client still sends, so that it gets the answer and not a broken connection.
/// Bounded: only for a body no larger than one that would have been taken.
async fn drain(body: Body) {
    let mut data = body.into_data_stream();
    while let Some(Ok(_)) = data.next().await {}
}

/// `POST /api/v1/runner/runs/{id}/steps/{idx}/artifact?sha256=`: the archive of a running step,
/// from the runner that holds the run. Nothing the runner says names a file or a step here, and
/// the bytes are stored only if they are as long and have the digest it said.
pub async fn upload(
    Extension(runner): Extension<Runner>,
    State(app): State<App>,
    Path((run_id, step_index)): Path<(i64, i64)>,
    Query(claimed): Query<Claimed>,
    headers: HeaderMap,
    body: Body,
) -> Result<(), Fail> {
    runner_api::holds(&app, &runner, run_id).await?;
    let len: u64 = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .filter(|&len| len > 0)
        .ok_or(Fail::Status(
            StatusCode::BAD_REQUEST,
            "Content-Length of the archive is required",
        ))?;
    if len > app.artifacts.max {
        return Err(Fail::Status(
            StatusCode::PAYLOAD_TOO_LARGE,
            "the archive is larger than the server takes (--artifact-max-mb)",
        ));
    }
    let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    if claimed.sha256.len() != 64 || !claimed.sha256.bytes().all(hex) {
        return Err(Fail::Status(
            StatusCode::BAD_REQUEST,
            "sha256: 64 hex digits",
        ));
    }
    let access = Access::runner(runner.id);
    // The pipeline as the run was made says which steps keep files.
    let job = runs::detail(&app.store, &access, run_id)
        .await?
        .ok_or_else(api::missing)?
        .job;
    let pipeline: crate::pipeline::Pipeline = serde_json::from_str(&job)?;
    let keeps = usize::try_from(step_index - 1)
        .ok()
        .and_then(|i| pipeline.steps.get(i))
        .is_some_and(|step| !step.artifacts.is_empty());
    let running = runs::steps(&app.store, &access, run_id)
        .await?
        .iter()
        .any(|s| s.idx == step_index && s.state == "running");
    if !keeps || !running {
        drain(body).await;
        return Err(Fail::Status(
            StatusCode::UNPROCESSABLE_ENTITY,
            "this step is not running or keeps no files",
        ));
    }
    let other = Fail::Status(
        StatusCode::UNPROCESSABLE_ENTITY,
        "this step's files are stored already, and these differ",
    );
    if let Some(stored) = repo::find(&app.store, &access, run_id, step_index).await? {
        drain(body).await;
        // Sent again after an answer that was lost.
        return if stored.sha256 == claimed.sha256 {
            Ok(())
        } else {
            Err(other)
        };
    }
    let Some(_room) = reserve(&app, len).await? else {
        drain(body).await;
        return Err(Fail::Status(
            StatusCode::INSUFFICIENT_STORAGE,
            "no room on the server for more kept files",
        ));
    };

    tokio::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir(&app))
        .await?;
    let temp = Temp(dir(&app).join(super::auth::random_token(".up")?));
    receive(&temp.0, body, len, &claimed.sha256).await?;
    let limits = archive::Limits {
        bytes: app.artifacts.max,
        entries: ARTIFACT_ENTRIES,
    };
    let read = temp.0.clone();
    tokio::task::spawn_blocking(move || archive::check(std::fs::File::open(read)?, limits))
        .await?
        .map_err(|_| {
            Fail::Status(
                StatusCode::UNPROCESSABLE_ENTITY,
                "not a .tar.gz of plain files within the limits",
            )
        })?;

    let size = i64::try_from(len)?;
    let id = repo::insert(
        &app.store,
        &access,
        run_id,
        step_index,
        &claimed.sha256,
        size,
        now(),
    )
    .await?
    .ok_or(other)?;
    // The row first: a file under a row's name is then never without its row.
    if let Err(error) = tokio::fs::rename(&temp.0, path(&app, id)).await {
        repo::delete(&app.store, &Access::system(), id).await?;
        return Err(error.into());
    }
    Ok(())
}

/// Writes the body to `to`, and refuses it unless it is `len` bytes with this digest.
async fn receive(to: &std::path::Path, body: Body, len: u64, sha256: &str) -> Result<(), Fail> {
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(to)
        .await?;
    let mut digest = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
    let mut size = 0u64;
    let mut data = body.into_data_stream();
    while let Some(chunk) = data.next().await {
        let chunk = chunk.map_err(|e| {
            if edge::timed_out(&e) {
                Fail::Status(StatusCode::REQUEST_TIMEOUT, "the upload took too long")
            } else {
                Fail::Status(StatusCode::BAD_REQUEST, "the upload broke off")
            }
        })?;
        size += chunk.len() as u64;
        if size > len {
            break;
        }
        digest.update(&chunk);
        file.write_all(&chunk).await?;
    }
    if size != len || crate::hash::hex(digest.finish().as_ref()) != sha256 {
        return Err(Fail::Status(
            StatusCode::BAD_REQUEST,
            "the bytes do not match their length and digest",
        ));
    }
    // On the disk before the row says it is.
    file.sync_all().await?;
    Ok(())
}

/// A name for the saved file that any system takes: ASCII, no separators, no quotes.
fn download_name(project: &str, number: i64, step: &str) -> String {
    let plain = |text: &str| -> String {
        text.chars()
            .take(60)
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_') {
                    c
                } else {
                    '-'
                }
            })
            .collect()
    };
    let name = format!("{}-{number}-{}.tar.gz", plain(project), plain(step));
    name.trim_start_matches(['.', '-']).to_owned()
}

/// `GET /api/v1/runs/{id}/steps/{idx}/artifact`: the archive, for whoever may read the run.
pub async fn download(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Extension(access): Extension<RunAccess>,
    Path((_, idx)): Path<(i64, i64)>,
) -> Result<Response, Fail> {
    let reader = Access::of(&user);
    let artifact = repo::find(&app.store, &reader, access.run_id, idx)
        .await?
        .ok_or_else(api::missing)?;
    let run = runs::detail(&app.store, &reader, access.run_id)
        .await?
        .ok_or_else(api::missing)?;
    let body = open(&app, artifact.id).await?.ok_or_else(api::missing)?;
    let name = download_name(&run.name, run.number, &artifact.name);
    Ok((
        [
            (header::CONTENT_TYPE, "application/gzip".to_owned()),
            (header::CONTENT_LENGTH, artifact.size.to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
            // A build wrote these bytes. Never a page of this origin, whatever a browser does.
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; sandbox".to_owned(),
            ),
        ],
        body,
    )
        .into_response())
}

/// `POST /api/v1/runs/{id}/steps/{idx}/artifact/delete`, for a maintainer. With nothing there
/// to remove it is done already, and nothing is recorded.
pub async fn delete(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Extension(access): Extension<RunAccess>,
    Path((_, idx)): Path<(i64, i64)>,
) -> Result<StatusCode, Fail> {
    let run_id = access.run_id;
    let actor = Actor::user_in(&user, access.role);
    let reader = Access::of(&user);
    audit::spawn(async move {
        let tx = app.store.begin().await?;
        let Some(artifact) = repo::find(&tx, &reader, run_id, idx).await? else {
            return Ok(StatusCode::NO_CONTENT);
        };
        let facts = names::run_facts(&tx, &reader, run_id)
            .await?
            .ok_or_else(api::missing)?;
        if !repo::delete(&tx, &reader, artifact.id).await? {
            return Err(api::missing());
        }
        let entry = Entry::new("artifact.deleted", actor)
            .target(Subject::run(run_id, facts.number))
            .project(facts.project_id, &facts.project_name)
            .note(&artifact.name);
        audit::change(&tx, entry).await?;
        tx.commit().await?;
        remove(&path(&app, artifact.id)).await;
        Ok(StatusCode::NO_CONTENT)
    })
    .await?
}

async fn remove(file: &std::path::Path) {
    if let Err(error) = tokio::fs::remove_file(file).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(%error, file = %file.display(), "cannot remove");
    }
}

/// Removes archives past their retention, except those in `keep`, and files that belong to no
/// row. `keep` is for what still needs an archive, such as a deploy.
pub async fn expire(app: &App, keep: &HashSet<i64>) -> anyhow::Result<()> {
    let system = Access::system();
    let mut removed = 0;
    if app.artifacts.days > 0 {
        let before = now() - i64::from(app.artifacts.days) * 86_400;
        for old in repo::stored_before(&app.store, &system, before).await? {
            if !keep.contains(&old.id) && repo::delete(&app.store, &system, old.id).await? {
                removed += 1;
            }
        }
    }
    sweep(app).await?;
    if removed > 0 {
        events::emit(app, Event::new("system.artifacts_expired").count(removed)).await;
    }
    Ok(())
}

/// Removes the files of rows that are gone, and uploads that never ended.
async fn sweep(app: &App) -> anyhow::Result<()> {
    let mut entries = match tokio::fs::read_dir(dir(app)).await {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let mut files = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        files.push(entry);
    }
    // Listed first, read second: a file gets its name only after its row is there.
    let ids: HashSet<i64> = repo::ids(&app.store, &Access::system())
        .await?
        .into_iter()
        .collect();
    for entry in files {
        let name = entry.file_name().to_string_lossy().into_owned();
        let gone = if name.starts_with(".up") {
            let written = entry.metadata().await.and_then(|m| m.modified());
            written.is_ok_and(|at| {
                SystemTime::now()
                    .duration_since(at)
                    .is_ok_and(|age| age > STALE)
            })
        } else {
            name.strip_suffix(".tar.gz")
                .and_then(|id| id.parse().ok())
                .is_some_and(|id| !ids.contains(&id))
        };
        if gone {
            remove(&entry.path()).await;
        }
    }
    Ok(())
}

/// Retention, at startup and every hour.
pub fn start(app: App) {
    tokio::spawn(async move {
        loop {
            if let Err(error) = expire(&app, &HashSet::new()).await {
                tracing::error!(error = format!("{error:#}"), "artifact retention failed");
            }
            tokio::time::sleep(Duration::from_secs(3600)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_download_name_is_plain() {
        assert_eq!(
            super::download_name("../My \"app\"", 7, "build: x/y"),
            "My--app--7-build--x-y.tar.gz"
        );
        assert_eq!(super::download_name("é", 1, "é"), "1--.tar.gz");
    }
}
