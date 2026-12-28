//! The recovery area is website-only; bearer results never contain archived data.
use super::*;
use crate::App;
use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::SqliteConnection;

fn kind_key(kind: &str) -> Result<&'static str> {
    match kind {
        "source" => Ok("subscription"),
        "publication" => Ok("profile"),
        _ => Err(invalid()),
    }
}
fn missing() -> Error {
    Error::new(
        StatusCode::NOT_FOUND,
        "NOT_FOUND",
        "Record not found".into(),
    )
}
fn conflict(code: &'static str, message: &str) -> Error {
    Error::new(StatusCode::CONFLICT, code, message.into())
}
pub async fn dependents(tx: &mut SqliteConnection, id: &str) -> Result<Vec<(String, String)>> {
    Ok(sqlx::query_as(
        "SELECT p.id, COALESCE(json_extract(p.data,'$.name'),p.id)
      FROM records p WHERE p.kind='profile' AND EXISTS
      (SELECT 1 FROM json_each(p.data,'$.subscription_ids') WHERE value=?)
      ORDER BY p.id",
    )
    .bind(id)
    .fetch_all(tx)
    .await?)
}
pub async fn precheck(db: &sqlx::SqlitePool, key: &str, id: &str) -> Result<()> {
    let used: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM record_trash WHERE kind=? AND id=?)")
            .bind(key)
            .bind(id)
            .fetch_one(db)
            .await?;
    if used {
        return Err(conflict(
            "ID_EXISTS",
            "This ID is reserved in the recycle bin",
        ));
    }
    Ok(())
}
pub async fn list(app: &App) -> Result<Value> {
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT kind,id,COALESCE(json_extract(data,'$.name'),id),deleted_at
         FROM record_trash ORDER BY deleted_at DESC, kind, id LIMIT 1000",
    )
    .fetch_all(&app.db)
    .await?;
    Ok(
        json!({"items":rows.into_iter().map(|(kind,id,name,deleted_at)|
        json!({"kind":if kind=="subscription" {"source"} else {"publication"},"id":id,"name":name,"deleted_at":deleted_at})).collect::<Vec<_>>() }),
    )
}
pub async fn soft_delete(tx: &mut SqliteConnection, kind: &str, id: &str) -> Result<()> {
    let key = kind_key(kind)?;
    if kind == "source" && !dependents(tx, id).await?.is_empty() {
        return Err(conflict(
            "SUBSCRIPTION_IN_USE",
            "Remove this source from its configs before deleting it",
        ));
    }
    let row = sqlx::query(
        "INSERT INTO record_trash(kind,id,data,deleted_at)
         SELECT kind,id,data,strftime('%Y-%m-%dT%H:%M:%fZ','now') FROM records WHERE kind=? AND id=?",
    ).bind(key).bind(id).execute(&mut *tx).await?;
    if row.rows_affected() != 1 {
        return Err(missing());
    }
    sqlx::query("DELETE FROM records WHERE kind=? AND id=?")
        .bind(key)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    // The shared URL cache stays keyed to the original URL and generation.
    // Active endpoints always resolve a live record before reading this cache.
    // Restoring the record can recover its last successful data without I/O.
    Ok(())
}
pub async fn restore(app: &App, kind: &str, id: &str) -> Result<Value> {
    let key = kind_key(kind)?;
    let _guard = app.mutations.lock().await;
    let mut tx = app.db.begin().await?;
    let raw: String = sqlx::query_scalar("SELECT data FROM record_trash WHERE kind=? AND id=?")
        .bind(key)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(missing)?;
    let collision: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM records WHERE kind=? AND id=?)")
            .bind(key)
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    if collision {
        return Err(conflict(
            "RESTORE_CONFLICT",
            "已有同 ID 的活动记录，未覆盖任何内容",
        ));
    }
    if kind == "publication" {
        let unavailable: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM json_each(?,'$.subscription_ids') s WHERE NOT EXISTS (SELECT 1 FROM records r WHERE r.kind='subscription' AND r.id=s.value))")
            .bind(&raw).fetch_one(&mut *tx).await?;
        if unavailable {
            return Err(conflict(
                "RESTORE_DEPENDENCIES",
                "请先恢复此订阅所引用的来源",
            ));
        }
    }
    // Bump the version relative to both previous timestamp and time of approval:
    // a pre-delete optimistic write must never update the recovered record.
    let data: String = sqlx::query_scalar("SELECT json_set(?1,'$.updated_at',strftime('%Y-%m-%dT%H:%M:%fZ',max(julianday('now'),COALESCE(julianday(json_extract(?1,'$.updated_at')),0)+0.001/86400)))")
        .bind(&raw).fetch_one(&mut *tx).await?;
    sqlx::query("DELETE FROM record_trash WHERE kind=? AND id=?")
        .bind(key)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO records(kind,id,data) VALUES(?,?,?)")
        .bind(key)
        .bind(id)
        .bind(&data)
        .execute(&mut *tx)
        .await?;
    if kind == "publication" {
        let marker = versions::marker(&mut tx).await?;
        sqlx::query("INSERT INTO profile_history(profile_id,saved_at,data) VALUES(?,strftime('%Y-%m-%dT%H:%M:%fZ','now'),json_remove(?,'$.subscription_token'))")
            .bind(id).bind(&data).execute(&mut *tx).await?;
        versions::shared(&mut tx, marker, None, "从回收站恢复").await?;
    }
    tx.commit().await?;
    Ok(json!({"restored":true}))
}
