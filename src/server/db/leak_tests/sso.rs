//! The leak-matrix entries and seed rows of `db::sso`.
//!
//! Providers and linked identities are not project data. A sign-in in progress reads them before
//! anyone is signed in (no access); the admin's configuration and the list of who is linked to
//! whom are `require_admin`; a user sees only their own linked providers.

use super::{EVERYONE, Entry, Fixture};
use crate::server::db::{Access, sso};

/// A provider, and a linked identity of the user `user_a`.
pub async fn seed(f: &Fixture) -> anyhow::Result<()> {
    let provider: i64 = sqlx::query_scalar(
        "INSERT INTO sso_providers (name, kind, issuer_url, client_id, enabled, created_at)
         VALUES ('Example', 'generic', 'https://idp.example', 'client', 1, 0) RETURNING id",
    )
    .fetch_one(f.pool())
    .await?;
    sqlx::query("INSERT INTO sso_provider_scopes (sso_provider_id, position, scope) VALUES (?, 0, 'openid')")
        .bind(provider)
        .execute(f.pool())
        .await?;
    sqlx::query(
        "INSERT INTO user_identities (user_id, sso_provider_id, issuer_url, sub, email, created_at, last_login_at)
         VALUES (?, ?, 'https://idp.example', 'sub-a', 'a@example.com', 0, 0)",
    )
    .bind(f.user_a)
    .bind(provider)
    .execute(f.pool())
    .await?;
    Ok(())
}

pub fn entries() -> Vec<Entry> {
    vec![
        Entry::open(
            "sso::provider",
            "a sign-in reads its provider before anyone is signed in",
        ),
        Entry::open(
            "sso::buttons",
            "the sign-in page lists the enabled providers before anyone is signed in",
        ),
        Entry::open(
            "sso::provider_name",
            "a failed sign-in is audited for a real provider only, before anyone is signed in",
        ),
        Entry::open(
            "sso::admin_list",
            "admin-only: require_admin (a test below)",
        ),
        Entry::open("sso::add", "admin-only: require_admin (a test below)"),
        Entry::open("sso::update", "admin-only: require_admin (a test below)"),
        Entry::open(
            "sso::set_secret",
            "admin-only: require_admin (a test below)",
        ),
        Entry::open("sso::delete", "admin-only: require_admin (a test below)"),
        Entry::open("sso::overview", "admin-only: require_admin (a test below)"),
        Entry::open("sso::unlink", "admin-only: require_admin (a test below)"),
        Entry::open(
            "sso::linked_names",
            "admin-only: require_admin (a test below)",
        ),
        Entry::open(
            "sso::own_sign_ins",
            "the caller's own linked providers, by access.user() (a test below)",
        ),
        Entry::open(
            "sso::identity",
            "a sign-in finds the user of a subject before anyone is signed in",
        ),
        Entry::open(
            "sso::touch_identity",
            "a sign-in notes the address it was given, before anyone is signed in",
        ),
        Entry::open(
            "sso::link_identity",
            "a first sign-in links its subject, before anyone is signed in",
        ),
        Entry::open(
            "sso::password_login",
            "the sign-in page asks before anyone is signed in",
        ),
        Entry::open(
            "sso::set_password_login",
            "admin-only: require_admin (a test below)",
        ),
    ]
}

#[tokio::test]
async fn only_an_admin_configures_providers_or_sees_who_is_linked() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    let form = sso::Form {
        name: "Other",
        kind: "generic",
        issuer_url: "https://other.example",
        client_id: "c",
        create_users: false,
        link_by_email: false,
        enabled: false,
        scopes: "openid",
        domains: "",
        allowed_groups: &[],
        admin_groups: &[],
    };
    for who in EVERYONE {
        let a = f.access(who);
        let refused = [
            sso::admin_list(&f.db, &a).await.is_err(),
            sso::add(&f.db, &a, &form, 20, 0).await.is_err(),
            sso::update(&f.db, &a, 9999, &form).await.is_err(),
            sso::set_secret(&f.db, &a, 9999, b"x").await.is_err(),
            sso::delete(&f.db, &a, 9999).await.is_err(),
            sso::overview(&f.db, &a).await.is_err(),
            sso::unlink(&f.db, &a, 9999).await.is_err(),
            sso::linked_names(&f.db, &a).await.is_err(),
            sso::set_password_login(&f.db, &a, true).await.is_err(),
        ];
        assert_eq!(refused, [!super::administers(who); 9], "{who:?}");
    }
    Ok(())
}

#[tokio::test]
async fn a_user_sees_only_their_own_linked_providers() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    assert_eq!(
        sso::own_sign_ins(&f.db, &Access::Member { user: f.user_a })
            .await?
            .len(),
        1
    );
    assert!(
        sso::own_sign_ins(&f.db, &Access::Member { user: f.user_b })
            .await?
            .is_empty()
    );
    for who in [super::Who::RunnerA, super::Who::System] {
        assert!(
            sso::own_sign_ins(&f.db, &f.access(who)).await?.is_empty(),
            "{who:?}"
        );
    }
    Ok(())
}
