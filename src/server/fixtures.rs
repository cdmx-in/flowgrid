//! Rows for the tests, made the way the schema wants them: a project with its source row and its
//! labels, a runner with its labels. One place, so that a change of the schema is a change here.
//! `labels` is comma-separated, as the API takes it. Every function takes the pool.

use sqlx::SqlitePool;

/// A project by URL. Its id.
pub async fn project(
    db: &SqlitePool,
    name: &str,
    repo_url: &str,
    labels: &str,
    pipeline: &str,
) -> sqlx::Result<i64> {
    let id: i64 = sqlx::query_scalar("INSERT INTO projects (name) VALUES (?) RETURNING id")
        .bind(name)
        .fetch_one(db)
        .await?;
    finish_url_project(db, id, repo_url, labels, pipeline).await?;
    Ok(id)
}

/// The same with an id of the test's choosing.
pub async fn project_with_id(
    db: &SqlitePool,
    id: i64,
    name: &str,
    repo_url: &str,
    labels: &str,
    pipeline: &str,
) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO projects (id, name) VALUES (?, ?)")
        .bind(id)
        .bind(name)
        .execute(db)
        .await?;
    finish_url_project(db, id, repo_url, labels, pipeline).await
}

async fn finish_url_project(
    db: &SqlitePool,
    id: i64,
    repo_url: &str,
    labels: &str,
    pipeline: &str,
) -> sqlx::Result<()> {
    // The row of the source was made by the database, empty.
    sqlx::query("UPDATE project_url_sources SET repo_url = ?, pipeline = ? WHERE project_id = ?")
        .bind(repo_url)
        .bind(pipeline)
        .bind(id)
        .execute(db)
        .await?;
    project_labels(db, id, labels).await
}

/// The labels of a project, replacing none: for a project that has none yet.
pub async fn project_labels(db: &SqlitePool, id: i64, labels: &str) -> sqlx::Result<()> {
    for label in labels.split(',').filter(|l| !l.is_empty()) {
        sqlx::query("INSERT OR IGNORE INTO project_labels (project_id, label) VALUES (?, ?)")
            .bind(id)
            .bind(label)
            .execute(db)
            .await?;
    }
    Ok(())
}

/// A project that follows a GitHub repository (and its poll row, which the database makes).
pub async fn github_project(
    db: &SqlitePool,
    name: &str,
    github_repo_id: i64,
    github_installation_id: i64,
) -> sqlx::Result<i64> {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO projects (name, source_kind) VALUES (?, 'github') RETURNING id",
    )
    .bind(name)
    .fetch_one(db)
    .await?;
    sqlx::query(
        "INSERT INTO project_github_sources
           (project_id, github_repo_id, github_installation_id, full_name) VALUES (?, ?, ?, ?)",
    )
    .bind(id)
    .bind(github_repo_id)
    .bind(github_installation_id)
    .bind(name)
    .execute(db)
    .await?;
    Ok(id)
}

/// A project that follows a Bitbucket repository (and its poll row, which the database makes).
pub async fn bitbucket_project(
    db: &SqlitePool,
    name: &str,
    bitbucket_repo_uuid: &str,
) -> sqlx::Result<i64> {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO projects (name, source_kind) VALUES (?, 'bitbucket') RETURNING id",
    )
    .bind(name)
    .fetch_one(db)
    .await?;
    sqlx::query(
        "INSERT INTO project_bitbucket_sources (project_id, bitbucket_repo_uuid, full_name)
         VALUES (?, ?, ?)",
    )
    .bind(id)
    .bind(bitbucket_repo_uuid)
    .bind(name)
    .execute(db)
    .await?;
    Ok(id)
}

/// A runner. Its id.
pub async fn runner(
    db: &SqlitePool,
    name: &str,
    labels: &str,
    capacity: i64,
    credential_hash: &str,
) -> sqlx::Result<i64> {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO runners (name, capacity, credential_hash, protocol_version)
         VALUES (?, ?, ?, ?) RETURNING id",
    )
    .bind(name)
    .bind(capacity)
    .bind(credential_hash)
    .bind(crate::protocol::VERSION)
    .fetch_one(db)
    .await?;
    runner_labels(db, id, labels).await?;
    Ok(id)
}

/// The labels of a runner, replacing none: for a runner that has none yet.
pub async fn runner_labels(db: &SqlitePool, id: i64, labels: &str) -> sqlx::Result<()> {
    for label in labels.split(',').filter(|l| !l.is_empty()) {
        sqlx::query("INSERT OR IGNORE INTO runner_labels (runner_id, label) VALUES (?, ?)")
            .bind(id)
            .bind(label)
            .execute(db)
            .await?;
    }
    Ok(())
}
