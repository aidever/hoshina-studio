pub mod access;
pub mod artifact;
pub(crate) mod catalog;
pub mod changes;
pub(crate) mod diagnostics;
pub mod overlay;
mod plan;
pub mod query;
mod snapshot;
pub mod trash;
pub mod versions;
use crate::error::{Error, Result};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ring::{digest, hmac};
use std::sync::LazyLock;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub async fn init(db: &sqlx::SqlitePool) -> Result<()> {
    let mut tx = db.begin().await?;
    sqlx::raw_sql(include_str!("schema.sql"))
        .execute(&mut *tx)
        .await?;
    for column in ["all_sources", "all_publications"] {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('mcp_connections') WHERE name=?)",
        )
        .bind(column)
        .fetch_one(&mut *tx)
        .await?;
        if !exists {
            sqlx::query(&format!("ALTER TABLE mcp_connections ADD COLUMN {column} INTEGER NOT NULL DEFAULT 0 CHECK ({column} IN (0,1))"))
                .execute(&mut *tx).await?;
        }
    }
    for (column, ddl) in [
        (
            "rollback",
            "ALTER TABLE mcp_changes ADD COLUMN rollback TEXT",
        ),
        (
            "rolled_back_at",
            "ALTER TABLE mcp_changes ADD COLUMN rolled_back_at INTEGER",
        ),
    ] {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('mcp_changes') WHERE name=?)",
        )
        .bind(column)
        .fetch_one(&mut *tx)
        .await?;
        if !exists {
            sqlx::query(ddl).execute(&mut *tx).await?;
        }
    }
    for column in ["allow_restore", "allow_delete", "allow_read"] {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('mcp_connections') WHERE name=?)",
        )
        .bind(column)
        .fetch_one(&mut *tx)
        .await?;
        if !exists {
            let default = if column == "allow_read" { 1 } else { 0 };
            sqlx::query(&format!(
                "ALTER TABLE mcp_connections ADD COLUMN {column} INTEGER NOT NULL DEFAULT {default}"
            ))
            .execute(&mut *tx)
            .await?;
            if default == 0 {
                sqlx::query(&format!(
                    "UPDATE mcp_connections SET {column}=allow_changes"
                ))
                .execute(&mut *tx)
                .await?;
            }
        }
    }
    sqlx::raw_sql(include_str!("versions.sql"))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}
pub fn now() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}
pub fn iso(t: i64) -> String {
    OffsetDateTime::from_unix_timestamp(t)
        .unwrap()
        .format(&Rfc3339)
        .unwrap()
}
pub fn nonce() -> String {
    B64.encode(rand::random::<[u8; 32]>())
}
pub fn hash(b: impl AsRef<[u8]>) -> String {
    B64.encode(digest::digest(&digest::SHA256, b.as_ref()))
}
pub fn invalid() -> Error {
    Error::bad("INVALID_ARGUMENTS", "参数不符合工具定义")
}
pub fn denied() -> Error {
    Error::new(
        axum::http::StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "连接无权执行该操作，或目标不可用".into(),
    )
}
fn stale() -> Error {
    Error::new(
        axum::http::StatusCode::CONFLICT,
        "PREVIEW_STALE",
        "对象、缓存或权限已变化，请重新试算".into(),
    )
}
fn busy() -> Error {
    Error::new(
        axum::http::StatusCode::TOO_MANY_REQUESTS,
        "BUSY",
        "正在处理其他请求，请稍后重试".into(),
    )
}
// Process-local key: a restart invalidates cursors and unsigned work, not
// persisted proposals. Equal digests cannot be used to guess source secrets.
static KEY: LazyLock<hmac::Key> =
    LazyLock::new(|| hmac::Key::new(hmac::HMAC_SHA256, &rand::random::<[u8; 32]>()));
fn sign(bytes: impl AsRef<[u8]>) -> String {
    B64.encode(hmac::sign(&KEY, bytes.as_ref()))
}
fn valid(bytes: impl AsRef<[u8]>, sig: &str) -> bool {
    B64.decode(sig)
        .is_ok_and(|tag| hmac::verify(&KEY, bytes.as_ref(), &tag).is_ok())
}

// One MCP renderer at most. Three slots remain available for the original
// editor, subscriptions and VPN even when an assistant trials a large batch.
static RENDER: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
fn renderer() -> Result<tokio::sync::SemaphorePermit<'static>> {
    RENDER.try_acquire().map_err(|_| busy())
}
