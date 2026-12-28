use crate::error::{Error, Result};
use serde::{Serialize, de::DeserializeOwned};
use sqlx::{SqlitePool, sqlite::SqlitePoolOptions};
pub async fn init(url: &str) -> Result<SqlitePool> {
    let options = url
        .parse::<sqlx::sqlite::SqliteConnectOptions>()
        .map_err(|e| Error::bad("DATABASE_URL", e))?
        .create_if_missing(true)
        .foreign_keys(true);
    let db = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS records (kind TEXT NOT NULL, id TEXT NOT NULL, data TEXT NOT NULL, PRIMARY KEY(kind,id))").execute(&db).await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS profile_history (revision INTEGER PRIMARY KEY AUTOINCREMENT, profile_id TEXT NOT NULL, saved_at TEXT NOT NULL, data TEXT NOT NULL)").execute(&db).await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS profile_history_lookup ON profile_history(profile_id, revision DESC)").execute(&db).await?;
    sqlx::query("INSERT INTO profile_history(profile_id,saved_at,data) SELECT id,COALESCE(json_extract(data,'$.updated_at'),strftime('%Y-%m-%dT%H:%M:%fZ','now')),json_remove(data,'$.subscription_token') FROM records WHERE kind='profile' AND NOT EXISTS (SELECT 1 FROM profile_history WHERE profile_id=records.id)").execute(&db).await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS source_cache (url TEXT PRIMARY KEY NOT NULL, network_key TEXT NOT NULL, generation INTEGER NOT NULL, fetched_at REAL NOT NULL, data TEXT NOT NULL)").execute(&db).await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS source_cache_state (id INTEGER PRIMARY KEY CHECK(id=1), generation INTEGER NOT NULL)").execute(&db).await?;
    sqlx::query("INSERT OR IGNORE INTO source_cache_state(id,generation) VALUES(1,0)")
        .execute(&db)
        .await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS vpn_traffic (time INTEGER PRIMARY KEY, up INTEGER, down INTEGER)").execute(&db).await?;
    Ok(db)
}
pub async fn get<T: DeserializeOwned>(db: &SqlitePool, kind: &str, id: &str) -> Result<T> {
    let row: Option<(String,)> = sqlx::query_as("SELECT data FROM records WHERE kind=? AND id=?")
        .bind(kind)
        .bind(id)
        .fetch_optional(db)
        .await?;
    let row = row.ok_or_else(|| {
        Error::new(
            axum::http::StatusCode::NOT_FOUND,
            "NOT_FOUND",
            format!("{kind} {id} not found"),
        )
    })?;
    Ok(serde_json::from_str(&row.0)?)
}
pub async fn list<T: DeserializeOwned>(db: &SqlitePool, kind: &str) -> Result<Vec<T>> {
    let rows: Vec<(String,)> = sqlx::query_as("SELECT data FROM records WHERE kind=? ORDER BY id")
        .bind(kind)
        .fetch_all(db)
        .await?;
    rows.into_iter()
        .map(|r| Ok(serde_json::from_str(&r.0)?))
        .collect()
}
pub async fn put<T: Serialize>(
    db: &SqlitePool,
    kind: &str,
    id: &str,
    value: &T,
    create: bool,
) -> Result<()> {
    let mut tx = db.begin().await?;
    put_in(&mut tx, kind, id, value, create).await?;
    tx.commit().await?;
    Ok(())
}
/// The caller owns the transaction so saves, history and receipts commit together.
pub async fn put_in<T: Serialize>(
    tx: &mut sqlx::SqliteConnection,
    kind: &str,
    id: &str,
    value: &T,
    create: bool,
) -> Result<()> {
    let json = serde_json::to_string(value)?;
    let query = if create {
        "INSERT INTO records(kind,id,data) VALUES(?,?,?)"
    } else {
        "INSERT INTO records(kind,id,data) VALUES(?,?,?) ON CONFLICT(kind,id) DO UPDATE SET data=excluded.data"
    };
    sqlx::query(query)
        .bind(kind)
        .bind(id)
        .bind(&json)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            if e.as_database_error()
                .is_some_and(|e| e.is_unique_violation() || e.message() == "RECYCLED_ID")
            {
                Error::new(
                    axum::http::StatusCode::CONFLICT,
                    "ID_EXISTS",
                    "This ID already exists".into(),
                )
            } else {
                e.into()
            }
        })?;
    if kind == "profile" {
        sqlx::query("INSERT INTO profile_history(profile_id,saved_at,data) VALUES(?,strftime('%Y-%m-%dT%H:%M:%fZ','now'),json_remove(?,'$.subscription_token'))")
            .bind(id).bind(&json).execute(&mut *tx).await?;
    }
    Ok(())
}
/// Replace only fields owned by the current Settings API; keep newer or legacy
/// top-level members in SQLite without deserializing them into public responses.
pub async fn save_settings(db: &SqlitePool, settings: &crate::models::Settings) -> Result<()> {
    let mut tx = db.begin().await?;
    let marker = crate::operations::versions::marker(&mut tx).await?;
    let json = serde_json::to_string(settings)?;
    sqlx::query(
        "INSERT INTO records(kind,id,data) VALUES('settings','global',?1)
         ON CONFLICT(kind,id) DO UPDATE SET data=json_set(records.data,
             '$.base_url', json(?2),
             '$.template', json(?3),
             '$.subscription_proxy_enabled', json(?4),
             '$.subscription_http_proxy', json(?5))",
    )
    .bind(json)
    .bind(serde_json::to_string(&settings.base_url)?)
    .bind(serde_json::to_string(&settings.template)?)
    .bind(serde_json::to_string(&settings.subscription_proxy_enabled)?)
    .bind(serde_json::to_string(&settings.subscription_http_proxy)?)
    .execute(&mut *tx)
    .await?;
    crate::operations::versions::shared(&mut tx, marker, None, "更新共享模板").await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
pub async fn delete(db: &SqlitePool, kind: &str, id: &str) -> Result<()> {
    let mut tx = db.begin().await?;
    let r = sqlx::query("DELETE FROM records WHERE kind=? AND id=?")
        .bind(kind)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    if r.rows_affected() == 0 {
        return Err(Error::new(
            axum::http::StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "Record not found".into(),
        ));
    }
    if kind == "profile" {
        sqlx::query("DELETE FROM profile_history WHERE profile_id=?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}
pub async fn now(db: &SqlitePool) -> Result<String> {
    let (s,): (String,) = sqlx::query_as("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')")
        .fetch_one(db)
        .await?;
    Ok(s)
}

// Update only the fetched snapshot and only while its URL is still current.
// A concurrent URL edit/delete must never be overwritten or resurrected by a slow fetch.
pub async fn update_snapshot(db: &SqlitePool, sub: &crate::models::Subscription) -> Result<()> {
    let last_error = sub
        .last_error
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    sqlx::query(
        "UPDATE records SET data=CASE WHEN ? IS NULL \
         THEN json_remove(json_set(data, '$.status', ?, '$.traffic', json(?), '$.nodes_count', ?), '$.last_error') \
         ELSE json_set(data, '$.status', ?, '$.traffic', json(?), '$.nodes_count', ?, '$.last_error', json(?)) END \
         WHERE kind='subscription' AND id=? AND json_extract(data, '$.url')=?",
    )
    .bind(last_error.as_deref())
    .bind(&sub.status)
    .bind(serde_json::to_string(&sub.traffic)?)
    .bind(sub.nodes_count as i64)
    .bind(&sub.status)
    .bind(serde_json::to_string(&sub.traffic)?)
    .bind(sub.nodes_count as i64)
    .bind(last_error.as_deref())
    .bind(&sub.id)
    .bind(&sub.url)
    .execute(db)
    .await?;
    Ok(())
}

#[derive(Serialize)]
pub struct HistoryEntry {
    revision: i64,
    saved_at: String,
    name: String,
}
pub async fn history(db: &SqlitePool, id: &str, before: i64) -> Result<Vec<HistoryEntry>> {
    let _: crate::models::Profile = get(db, "profile", id).await?;
    let rows: Vec<(i64, String, String)> = sqlx::query_as("SELECT revision,saved_at,json_extract(data,'$.name') FROM profile_history WHERE profile_id=? AND revision<? ORDER BY revision DESC LIMIT 50")
        .bind(id).bind(before).fetch_all(db).await?;
    Ok(rows
        .into_iter()
        .map(|(revision, saved_at, name)| HistoryEntry {
            revision,
            saved_at,
            name,
        })
        .collect())
}
#[cfg(test)]
mod history_tests {
    use super::*;
    use serde_json::{Value, json};
    #[tokio::test]
    async fn history_failure_rolls_back_save_and_delete_clears_versions() {
        let db = init("sqlite::memory:").await.unwrap();
        let original = json!({"name":"original"});
        put(&db, "profile", "home", &original, true).await.unwrap();
        sqlx::query("CREATE TRIGGER reject_history BEFORE INSERT ON profile_history BEGIN SELECT RAISE(ABORT, 'test failure'); END").execute(&db).await.unwrap();
        assert!(
            put(&db, "profile", "home", &json!({"name":"changed"}), false)
                .await
                .is_err()
        );
        assert_eq!(
            get::<Value>(&db, "profile", "home").await.unwrap(),
            original
        );
        let (count,): (i64,) = sqlx::query_as("SELECT count(*) FROM profile_history")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(count, 1);
        sqlx::query("DROP TRIGGER reject_history")
            .execute(&db)
            .await
            .unwrap();
        put(&db, "profile", "home", &original, false).await.unwrap();
        let (count,): (i64,) = sqlx::query_as("SELECT count(*) FROM profile_history")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(count, 2);
        delete(&db, "profile", "home").await.unwrap();
        let (count,): (i64,) = sqlx::query_as("SELECT count(*) FROM profile_history")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(count, 0);
    }
}
