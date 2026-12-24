//! The leak-matrix entries of `db::ai`: the endpoint's one row, which is no project's, and each
//! project's switch.

use super::{Entry, Fixture, Who};
use crate::server::auth::Role;
use crate::server::db::ai;

pub fn entries() -> Vec<Entry> {
    vec![
        Entry::open(
            "ai::settings",
            "the one endpoint row, with no project in it: the routes decide who is told what of it",
        ),
        Entry::open(
            "ai::save",
            "the admin's own configuration, behind `require_admin` (see `only_an_admin_saves_the_endpoint`)",
        ),
        Entry::read("ai::project_allowed", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                if ai::project_allowed(&f.db, &a, f.pid(index))
                    .await?
                    .is_some()
                {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::write(
            "ai::set_project_allowed",
            Role::Admin,
            false,
            |f, a, index| async move {
                Ok(ai::set_project_allowed(&f.db, &a, f.pid(index), false).await?)
            },
        ),
    ]
}

#[tokio::test]
async fn only_an_admin_saves_the_endpoint() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    let row = ai::Settings {
        enabled: true,
        base_url: "https://llm.example".into(),
        allow_plain_http: false,
        sealed_key: None,
        model: "m".into(),
        updated_at: 1,
    };
    for who in super::EVERYONE {
        let saved = ai::save(&f.db, &f.access(who), &row).await.is_ok();
        assert_eq!(saved, matches!(who, Who::Admin | Who::System), "{who:?}");
    }
    assert_eq!(ai::settings(&f.db).await?, Some(row));
    Ok(())
}
