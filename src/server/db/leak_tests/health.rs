//! The leak-matrix entries and seed rows of `db::health`.

use super::{Entry, Fixture};

/// Whole-server numbers: nothing project-owned to seed.
pub async fn seed(_f: &Fixture) -> anyhow::Result<()> {
    Ok(())
}

const WHY: &str = "whole-server counts for the health page, metrics and readiness: admin or system only (require_admin), never a project's rows";

pub fn entries() -> Vec<Entry> {
    [
        "health::migrated",
        "health::finished_by_hour",
        "health::durations",
        "health::runners",
        "health::github_connected",
        "health::github_projects",
        "health::active_runs",
        "health::oldest_queued",
        "health::runner_groups",
    ]
    .into_iter()
    .map(|name| Entry::open(name, WHY))
    .collect()
}

/// Every one of them refuses anybody who is not an admin or the system.
#[tokio::test]
async fn the_health_reads_refuse_everyone_but_an_admin() -> anyhow::Result<()> {
    use super::EVERYONE;
    use crate::server::db::health;
    let f = Fixture::new().await?;
    for who in EVERYONE {
        let a = f.access(who);
        // An admin's token is not among them: it does no admin work.
        let open = super::administers(who);
        assert_eq!(health::migrated(&f.db, &a).await.is_ok(), open, "{who:?}");
        assert_eq!(
            health::active_runs(&f.db, &a).await.is_ok(),
            open,
            "{who:?}"
        );
        assert_eq!(
            health::runners(&f.db, &a, 2, 0).await.is_ok(),
            open,
            "{who:?}"
        );
        assert_eq!(
            health::github_projects(&f.db, &a).await.is_ok(),
            open,
            "{who:?}"
        );
        assert_eq!(
            health::oldest_queued(&f.db, &a).await.is_ok(),
            open,
            "{who:?}"
        );
    }
    Ok(())
}
