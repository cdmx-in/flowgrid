//! The leak-matrix entries and seed rows of `db::users`.
//!
//! Accounts are not project data. The lookups before anyone is signed in take no access, a
//! user's own password is filtered by `access.user()`, and everything about other users (the
//! list, flags, resets, addresses, the grants of projects) is for an admin: `require_admin`.

use super::{EVERYONE, Entry, Fixture};
use crate::server::db::users;

/// The users and their memberships are the base fixture.
pub async fn seed(_f: &Fixture) -> anyhow::Result<()> {
    Ok(())
}

pub fn entries() -> Vec<Entry> {
    vec![
        Entry::open(
            "users::exists",
            "asked before anyone is signed in: whether the setup is done",
        ),
        Entry::open(
            "users::login_by_email",
            "a user is looked up by address before anyone is known",
        ),
        Entry::open("users::list", "admin-only: require_admin (a test below)"),
        Entry::open(
            "users::memberships",
            "admin-only listing of every grant: require_admin (a test below)",
        ),
        Entry::open("users::add", "admin-only: require_admin (a test below)"),
        Entry::open(
            "users::create_first_admin",
            "the setup, before anyone is signed in; it refuses once a user exists",
        ),
        Entry::open("users::flags", "admin-only: require_admin (a test below)"),
        Entry::open(
            "users::set_flags",
            "admin-only: require_admin (a test below)",
        ),
        Entry::open(
            "users::set_password",
            "admin-only: require_admin (a test below)",
        ),
        Entry::open(
            "users::password_hash",
            "the caller's own password, by access.user()",
        ),
        Entry::open(
            "users::change_password",
            "the caller's own password, by access.user()",
        ),
        Entry::open(
            "users::session_is_admin",
            "the caller's own session, asked again inside a change",
        ),
        Entry::open(
            "users::set_email",
            "admin-only: require_admin (a test below)",
        ),
        Entry::open(
            "users::set_name",
            "admin-only: require_admin (a test below)",
        ),
        Entry::open(
            "users::profile",
            "the caller's own name and picture, by access.user()",
        ),
        Entry::open(
            "users::avatar",
            "a picture is not project data: anyone signed in sees it (a test below)",
        ),
        Entry::open(
            "users::set_profile",
            "a single sign-on callback, before anyone is signed in",
        ),
        Entry::open(
            "users::link_candidate",
            "a single sign-on callback, before anyone is signed in",
        ),
        Entry::open(
            "users::create_sso",
            "a single sign-on callback, before anyone is signed in",
        ),
        Entry::open(
            "users::follow_admin_group",
            "a single sign-on callback, before anyone is signed in",
        ),
        Entry::open(
            "users::set_member",
            "an admin's edit of anyone's access, whatever the project: require_admin (a test below)",
        ),
    ]
}

#[tokio::test]
async fn only_an_admin_reads_or_changes_other_users() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    for who in EVERYONE {
        let a = f.access(who);
        let refused = [
            users::list(&f.db, &a, 0).await.is_err(),
            users::memberships(&f.db, &a).await.is_err(),
            users::add(&f.db, &a, "newcomer", "x", false).await.is_err(),
            users::flags(&f.db, &a, f.user_a).await.is_err(),
            users::set_flags(&f.db, &a, f.user_a, false, false)
                .await
                .is_err(),
            users::set_password(&f.db, &a, f.user_a, "x").await.is_err(),
            users::set_email(&f.db, &a, f.user_a, "a@example.com")
                .await
                .is_err(),
            users::set_member(&f.db, &a, f.user_a, f.projects[2], Some("viewer"))
                .await
                .is_err(),
            users::set_name(&f.db, &a, f.user_a, "A name")
                .await
                .is_err(),
        ];
        assert_eq!(refused, [!super::administers(who); 9], "{who:?}");
    }
    Ok(())
}

#[tokio::test]
async fn a_picture_is_for_people_and_a_profile_is_ones_own() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    users::set_profile(
        &f.db,
        f.user_a,
        Some("Ann"),
        Some(("image/png", vec![1], "hash-of-the-picture")),
    )
    .await?;
    for who in EVERYONE {
        let a = f.access(who);
        let seen = users::avatar(&f.db, &a, f.user_a).await?.is_some();
        assert_eq!(seen, a.user().is_some(), "{who:?}");
        let mine = users::profile(&f.db, &a).await?;
        let own = a.user() == Some(f.user_a);
        assert_eq!(mine.name == "Ann", own, "{who:?}");
        assert_eq!(
            mine.avatar.as_deref() == Some("hash-of-the-"),
            own,
            "{who:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_password_is_changed_only_by_its_owner() -> anyhow::Result<()> {
    use crate::server::db::Access;
    let f = Fixture::new().await?;
    let a = Access::Member { user: f.user_a };
    assert_eq!(users::password_hash(&f.db, &a).await?.as_deref(), Some("x"));
    // Someone who is not a user has none.
    for who in [super::Who::RunnerA, super::Who::System] {
        assert_eq!(users::password_hash(&f.db, &f.access(who)).await?, None);
        assert!(!users::change_password(&f.db, &f.access(who), "y", "x").await?);
    }
    assert!(!users::change_password(&f.db, &a, "y", "wrong").await?);
    assert!(users::change_password(&f.db, &a, "y", "x").await?);
    assert_eq!(users::password_hash(&f.db, &a).await?.as_deref(), Some("y"));
    Ok(())
}
