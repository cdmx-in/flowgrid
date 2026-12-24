//! Webhooks, an accelerator and nothing more. A delivery is checked against the secret of the
//! repository its URL names, before any of it is parsed, and then it only makes the poller
//! look at that repository now. Every run still comes from the forge's own answer to a request
//! of ours, so a forged, replayed or duplicated delivery cannot make one.
//!
//! Also here: registering a hook when a repository is connected, and removing it when the
//! repository is disconnected.

use super::auth::{self, Caller};
use super::db::{self, Access};
use super::poll::{self, Project};
use super::repo::Repo;
use super::{App, Fail, audit, now, queue};
use crate::forge::Error;
use aws_lc_rs::hmac;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Json;
use serde::Serialize;

/// Largest delivery taken. The signature covers all of it, so it has to be read whole. A
/// larger one is refused, and the safety poll finds what it announced.
pub const MAX_BODY: usize = 1 << 20;

/// A missing hook is tried again after this long.
const RETRY_SECS: i64 = 3600;

/// What a hook's sealed secret is bound to, so that it cannot be moved to another project.
pub(super) fn purpose(project: i64) -> String {
    format!("project.{project}.hook_secret")
}

/// The base of our own address, if hooks can be used at all: forges call https only.
fn base(app: &App) -> Option<&str> {
    app.external_url
        .as_deref()
        .filter(|u| u.starts_with("https://"))
}

/// `sha256=` and 64 hexadecimal characters, as bytes. A SHA-1 signature, which GitHub sends
/// beside this one for old receivers, is not accepted.
fn tag(value: &str) -> Option<Vec<u8>> {
    let hex = value.strip_prefix("sha256=")?;
    // `from_str_radix` alone would take a leading `+`.
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..64)
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect()
}

/// What a key looks like: `fghook_` and 64 hexadecimal characters, as `auth::random_token`
/// makes them. Anything else cannot be one of ours, and costs no query.
fn key_shaped(key: &str) -> bool {
    key.strip_prefix("fghook_")
        // Registered at the forge under the old name, and not registered again.
        .or_else(|| key.strip_prefix("mghook_"))
        .is_some_and(|rest| rest.len() == 64 && rest.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The one door of the unauthenticated route. Anything that is not a correctly signed
/// delivery for a hook we registered gets the same answer: an unknown key, a wrong secret, a
/// missing or malformed signature, and a project that was disconnected.
pub async fn receive(
    State(app): State<App>,
    Path(key): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, Fail> {
    let refused = || Fail::Status(StatusCode::UNAUTHORIZED, "not a delivery we asked for");
    if !key_shaped(&key) {
        return Err(refused());
    }
    // Keys are 256 random bits, so which of them exist cannot be found out by asking. A
    // project that follows nothing any more has no hook, whatever a race left behind.
    let row = db::forge::hook_by_key(&app.store, &key)
        .await?
        .ok_or_else(refused)?;
    // Each forge's own header. The other's is not looked at.
    let header = if row.forge == "github" {
        "x-hub-signature-256"
    } else {
        "x-hub-signature"
    };
    // A secret that cannot be opened, such as after the master key changed, proves nothing.
    let Ok(secret) = app.key.open(&purpose(row.project), &row.secret) else {
        tracing::warn!(
            project_id = row.project,
            "webhook refused: its secret cannot be opened"
        );
        return Err(refused());
    };
    let tag = headers
        .get(header)
        .and_then(|v| v.to_str().ok())
        .and_then(tag);
    let signed = tag.as_deref().is_some_and(|tag| {
        // `verify` compares in constant time.
        hmac::verify(&hmac::Key::new(hmac::HMAC_SHA256, &secret), &body, tag).is_ok()
    });
    let Some(tag) = tag.filter(|_| signed) else {
        tracing::warn!(
            project_id = row.project,
            "webhook refused: bad or missing signature"
        );
        return Err(refused());
    };
    // The same delivery again, byte for byte: nothing to do the second time.
    let fresh = match app.clock.lock() {
        Ok(mut clock) => clock.fresh(&tag, now()),
        Err(_) => true,
    };
    if !fresh {
        return Ok(StatusCode::ACCEPTED);
    }
    // Nothing else of the delivery is used, not even to say what changed.
    let time = now();
    db::forge::hook_delivered(&app.store, row.project, &key, time).await?;
    poll::ask(&app, row.project);
    Ok(StatusCode::ACCEPTED)
}

/// What to tell an admin when the forge turned the hook down.
fn why(repo: &Repo, error: &Error) -> String {
    match (repo, error) {
        (Repo::Github { .. }, Error::Status(403 | 404 | 422)) => {
            "GitHub refused: the app needs the repository permission Webhooks (read and write). \
             Approve it in the app's settings."
                .into()
        }
        (Repo::Bitbucket { .. }, Error::Status(401 | 403)) => {
            "Bitbucket refused: the token needs the Webhooks scope.".into()
        }
        _ => format!("{error}"),
    }
}

/// Asks the forge to call us for this repository, with a secret made for it. Only when the
/// server has an https address to give out. A refusal is kept for the project page, and
/// polling carries on at its own rate.
pub async fn register(app: &App, access: &Access, p: &Project) -> anyhow::Result<()> {
    let Some(base) = base(app) else {
        return Ok(());
    };
    if let Ok(mut clock) = app.clock.lock() {
        clock.hook_tried.insert(p.id, now());
    }
    let key = auth::random_token("fghook")?;
    let secret = auth::random_token("fgsec")?;
    let sealed = app.key.seal(&purpose(p.id), secret.as_bytes())?;
    let repo = p.repo.key();
    // In the database first: the forge may call before it has finished answering. Only while
    // the project still follows this very repository: it may have been disconnected since it
    // was loaded.
    let tx = app.store.begin().await?;
    if !db::forge::hook_start(&tx, access, p.id, &repo, &key, &sealed).await? {
        return Ok(());
    }
    tx.commit().await?;
    let url = format!("{base}/api/v1/hooks/{key}");
    let made = async {
        let token = p.repo.hook_token(app).await?;
        let name = p.repo.name(app, &token).await?;
        // A hook of ours that the forge made but we never heard of, because a request timed
        // out: it would call us twice. Ours are told by the address.
        let ours = format!("{base}/api/v1/hooks/");
        for (id, address) in p.repo.hooks(app, &name, &token).await? {
            if address.starts_with(&ours) {
                p.repo.delete_hook(app, &name, &token, &id).await?;
            }
        }
        let id = p
            .repo
            .create_hook(app, &name, &token, &url, &secret)
            .await?;
        Ok::<_, Error>((id, name, token))
    }
    .await;
    match made {
        Ok((id, name, token)) => {
            let kept = db::forge::hook_made(&app.store, access, p.id, &key, &id).await?;
            if !kept {
                // Disconnected meanwhile: no key will ever match this hook.
                p.repo.delete_hook(app, &name, &token, &id).await.ok();
            }
        }
        Err(error) => {
            let reason = why(&p.repo, &error);
            // Only if the registration is still ours: it may be a newer one by now.
            let tx = app.store.begin().await?;
            db::forge::hook_failed(&tx, access, p.id, &key, &reason).await?;
            tx.commit().await?;
            tracing::warn!(project_id = p.id, %error, "no webhook registered: polling instead");
        }
    }
    Ok(())
}

/// Registers the hooks that are missing, at most once an hour for each: for repositories
/// connected before hooks existed, or where the forge said no.
pub async fn ensure(app: &App) {
    if base(app).is_none() {
        return;
    }
    let access = Access::system();
    let Ok(projects) = poll::load(app, &access, None).await else {
        return;
    };
    for p in projects.into_iter().filter(|p| !p.has_hook) {
        let due = app.clock.lock().is_ok_and(|clock| {
            let ago = now() - clock.hook_tried.get(&p.id).copied().unwrap_or(0);
            ago >= RETRY_SECS
        });
        if due && let Err(error) = register(app, &access, &p).await {
            tracing::warn!(
                project_id = p.id,
                error = format!("{error:#}"),
                "webhook not registered"
            );
        }
    }
}

#[derive(Serialize)]
pub struct Disconnected {
    /// What the admin has to do by hand, if anything.
    note: String,
}

/// The repository stops being followed: its hook is removed (or, if the forge cannot be
/// reached, left to be ignored: its key is gone from here), polling ends and what was seen
/// of it is forgotten. The project and its runs stay, as one added by URL.
pub async fn disconnect(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
) -> Result<Json<Disconnected>, Fail> {
    let access = Access::of(&user);
    let Some(p) = poll::load(&app, &access, Some(id)).await?.pop() else {
        return Err(Fail::Status(
            StatusCode::CONFLICT,
            "this project does not follow a repository",
        ));
    };
    let mut note = String::new();
    if p.has_hook {
        let hook = db::forge::hook_forge_id(&app.store, &access, id)
            .await?
            .unwrap_or_default();
        let removed = async {
            let token = p.repo.hook_token(&app).await?;
            let name = p.repo.name(&app, &token).await?;
            p.repo.delete_hook(&app, &name, &token, &hook).await
        }
        .await;
        if let Err(error) = removed {
            tracing::warn!(project_id = id, %error, "webhook not removed");
            note = format!(
                "The webhook could not be removed ({error}). Flowgrid ignores it from now on: \
                 delete it in the repository's settings."
            );
        }
    }
    let tx = app.store.begin().await?;
    // The project keeps its address, as an ordinary one by URL.
    if !db::forge::disconnect(&tx, &access, id).await? {
        return Err(Fail::Status(
            StatusCode::CONFLICT,
            "this project does not follow a repository",
        ));
    }
    let target = audit::project(id);
    audit::record(
        &tx,
        audit::by(&user),
        "project_disconnected",
        target,
        &p.full_name,
    )
    .await?;
    tx.commit().await?;
    queue::cancel_checks(&app, id).await?;
    if let Ok(mut clock) = app.clock.lock() {
        clock.asked.remove(&id);
    }
    Ok(Json(Disconnected { note }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_whole_sha256_tag_is_read() {
        let hex = "ab".repeat(32);
        assert_eq!(
            super::tag(&format!("sha256={hex}")).map(|t| t.len()),
            Some(32)
        );
        // Wrong scheme, wrong length, not hexadecimal, and bytes that are not characters of
        // their own: none of them may panic.
        for bad in [
            format!("sha1={}", "ab".repeat(20)),
            format!("sha256={}", "ab".repeat(31)),
            format!("sha256={}", "zz".repeat(32)),
            format!("sha256={}", "é".repeat(32)),
            hex.clone(),
            String::new(),
            // `from_str_radix` takes a sign.
            format!("sha256={}", "+a".repeat(32)),
        ] {
            assert_eq!(super::tag(&bad), None, "{bad}");
        }
    }

    #[test]
    fn only_a_key_we_made_is_looked_up() {
        assert!(super::key_shaped(&format!("fghook_{}", "0f".repeat(32))));
        assert!(super::key_shaped(&format!("mghook_{}", "0f".repeat(32))));
        for bad in ["", "fghook_", "fghook_zz", "short"] {
            assert!(!super::key_shaped(bad), "{bad}");
        }
    }
}
