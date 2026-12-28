use super::*;
use crate::App;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use url::Url;

pub fn admin_configured() -> bool {
    ["ADMIN_USERNAME", "ADMIN_PASSWORD"]
        .iter()
        .all(|k| std::env::var(k).is_ok_and(|s| !s.trim().is_empty()))
}
pub fn endpoint_misconfigured() -> bool {
    std::env::var("MCP_PUBLIC_URL").is_ok_and(|s| !s.trim().is_empty()) && endpoint().is_none()
}

pub fn endpoint() -> Option<Url> {
    let u = Url::parse(&std::env::var("MCP_PUBLIC_URL").ok()?).ok()?;
    let local = match u.host()? {
        url::Host::Domain(h) => h == "localhost",
        url::Host::Ipv4(ip) => ip.is_loopback(),
        url::Host::Ipv6(ip) => ip.is_loopback(),
    };
    ((u.scheme() == "https" || local && u.scheme() == "http")
        && u.path() == "/mcp"
        && u.username().is_empty()
        && u.password().is_none()
        && u.query().is_none()
        && u.fragment().is_none())
    .then_some(u)
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    #[default]
    Selected,
    All,
}
impl Scope {
    pub fn is_all(self) -> bool {
        self == Self::All
    }
}

#[derive(Clone, Serialize)]
pub struct Grant {
    pub id: String,
    pub name: String,
    pub source_scope: Scope,
    pub publication_scope: Scope,
    pub source_ids: Vec<String>,
    pub publication_ids: Vec<String>,
    pub vpn: bool,
    pub allow_read: bool,
    pub allow_restore: bool,
    pub allow_delete: bool,
    pub allow_changes: bool,
    pub allow_probes: bool,
    pub created_at: String,
    pub expires_at: String,
    pub revoked_at: Option<String>,
    pub last_used_at: Option<String>,
    pub epoch: i64,
    #[serde(skip)]
    pub server_epoch: i64,
    #[serde(skip)]
    pub deadline: i64,
}
impl Grant {
    pub fn source(&self, id: &str) -> Result<()> {
        if self.source_scope.is_all() || self.source_ids.iter().any(|i| i == id) {
            Ok(())
        } else {
            Err(denied())
        }
    }
    pub fn publication(&self, id: &str) -> Result<()> {
        if self.publication_scope.is_all() || self.publication_ids.iter().any(|i| i == id) {
            Ok(())
        } else {
            Err(denied())
        }
    }
    pub fn identity(&self) -> (&str, i64, i64) {
        (&self.id, self.epoch, self.server_epoch)
    }
    pub async fn check(&self, tx: &mut SqliteConnection) -> Result<()> {
        let g = active(tx, &self.id).await?;
        if g.identity() != self.identity() {
            return Err(denied());
        }
        Ok(())
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewGrant {
    name: String,
    #[serde(default)]
    source_scope: Scope,
    #[serde(default)]
    publication_scope: Scope,
    source_ids: Vec<String>,
    publication_ids: Vec<String>,
    vpn: bool,
    #[serde(default)]
    allow_read: Option<bool>,
    #[serde(default)]
    allow_restore: Option<bool>,
    #[serde(default)]
    allow_delete: Option<bool>,
    #[serde(default)]
    allow_changes: bool,
    #[serde(default)]
    allow_probes: bool,
    expires_in_days: i64,
}
// Keep last use & budgets out of SQLite, including for pure previews.
static USAGE: LazyLock<Mutex<HashMap<(String, i64), Usage>>> = LazyLock::new(Mutex::default);
#[derive(Default)]
struct Usage {
    last: i64,
    window: i64,
    n: u32,
}
pub fn account(g: &Grant) -> Result<()> {
    let mut map = USAGE.lock().map_err(|_| busy())?;
    let u = map.entry((g.id.clone(), g.epoch)).or_default();
    let t = now();
    if t - u.window >= 60 {
        u.window = t;
        u.n = 0
    }
    if u.n >= 120 {
        return Err(busy());
    }
    u.n += 1;
    u.last = t;
    Ok(())
}
fn read(row: SqliteRow) -> Result<Grant> {
    let id: String = row.try_get("id")?;
    let used = USAGE
        .lock()
        .map_err(|_| busy())?
        .get(&(id.clone(), row.try_get("epoch")?))
        .map(|u| iso(u.last));
    Ok(Grant {
        id,
        name: row.try_get("name")?,
        source_scope: if row.try_get::<bool, _>("all_sources")? {
            Scope::All
        } else {
            Scope::Selected
        },
        publication_scope: if row.try_get::<bool, _>("all_publications")? {
            Scope::All
        } else {
            Scope::Selected
        },
        source_ids: serde_json::from_str(row.try_get("source_ids")?)?,
        publication_ids: serde_json::from_str(row.try_get("publication_ids")?)?,
        vpn: row.try_get("vpn")?,
        allow_read: row.try_get("allow_read")?,
        allow_restore: row.try_get("allow_restore")?,
        allow_delete: row.try_get("allow_delete")?,
        allow_changes: row.try_get("allow_changes")?,
        allow_probes: row.try_get("allow_probes")?,
        created_at: iso(row.try_get("created_at")?),
        expires_at: iso(row.try_get("expires_at")?),
        deadline: row.try_get("expires_at")?,
        revoked_at: row.try_get::<Option<i64>, _>("revoked_at")?.map(iso),
        last_used_at: used,
        epoch: row.try_get("epoch")?,
        server_epoch: row.try_get("server_epoch")?,
    })
}
pub async fn active(tx: &mut SqliteConnection, id: &str) -> Result<Grant> {
    if endpoint_misconfigured() {
        return Err(denied());
    }
    let row=sqlx::query("SELECT c.*,s.epoch AS server_epoch FROM mcp_connections c,mcp_settings s WHERE c.id=? AND c.revoked_at IS NULL AND c.expires_at>? AND s.enabled=1")
        .bind(id).bind(now()).fetch_optional(tx).await?.ok_or_else(denied)?;
    read(row)
}
pub async fn authenticate(app: &App, secret: &str) -> Result<Grant> {
    if !secret.starts_with("cs_mcp_") || secret.len() != 50 {
        return Err(denied());
    }
    let mut tx = app.db.begin().await?;
    let id: String = sqlx::query_scalar("SELECT id FROM mcp_connections WHERE secret_hash=?")
        .bind(hash(secret))
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(denied)?;
    active(&mut tx, &id).await
}
async fn refs(tx: &mut SqliteConnection, kind: &str) -> Result<Vec<Value>> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT id,json_extract(data,'$.name') FROM records WHERE kind=? ORDER BY id",
    )
    .bind(kind)
    .fetch_all(tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name)| json!({"id":id,"name":name}))
        .collect())
}
pub async fn settings(app: &App, operator_verified: bool) -> Result<Value> {
    let mut data = json!({"enabled":false,"admin_configured":operator_verified,"endpoint":null,"reason":null,"connections":[],"changes":[],"sources":[],"publications":[]});
    if !operator_verified {
        data["reason"] = json!("请从受保护的网站入口打开 MCP 接入；这里不会要求再登录一次。");
        return Ok(data);
    }
    let mut tx = app.db.begin().await?;
    data["enabled"] = json!(
        sqlx::query_scalar::<_, bool>("SELECT enabled FROM mcp_settings")
            .fetch_one(&mut *tx)
            .await?
    );
    if let Some(u) = endpoint() {
        data["endpoint"] = json!(u.as_str());
    } else if endpoint_misconfigured() {
        data["reason"] =
            json!("自定义 MCP 地址无效。请修正 MCP_PUBLIC_URL，或移除它以使用当前网站的 /mcp。");
    }
    let rows=sqlx::query("SELECT c.*,s.epoch AS server_epoch FROM mcp_connections c,mcp_settings s ORDER BY c.created_at DESC,c.rowid DESC").fetch_all(&mut *tx).await?;
    data["connections"] = json!(rows.into_iter().map(read).collect::<Result<Vec<_>>>()?);
    data["sources"] = json!(refs(&mut tx, "subscription").await?);
    data["publications"] = json!(refs(&mut tx, "profile").await?);
    data["changes"] = json!(changes::recent(&mut tx).await?);
    Ok(data)
}
pub async fn toggle(app: &App, enabled: bool) -> Result<Value> {
    if enabled && endpoint_misconfigured() {
        return Err(Error::bad("INVALID_ENDPOINT", "请正确设置 MCP_PUBLIC_URL"));
    }
    let mut tx = app.db.begin().await?;
    sqlx::query("UPDATE mcp_settings SET enabled=?,epoch=epoch+1 WHERE enabled<>?")
        .bind(enabled)
        .bind(enabled)
        .execute(&mut *tx)
        .await?;
    if !enabled {
        sqlx::query("UPDATE mcp_changes SET status='cancelled',receipt='接口已关闭，未执行' WHERE status IN ('pending_approval','queued')").execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(json!({"enabled":enabled}))
}
pub async fn create(app: &App, b: NewGrant) -> Result<Value> {
    if !(1..=365).contains(&b.expires_in_days)
        || b.name.trim().is_empty()
        || b.name.chars().count() > 64
        || b.name.chars().any(char::is_control)
        || (b.source_ids.is_empty()
            && b.publication_ids.is_empty()
            && !b.vpn
            && !b.source_scope.is_all()
            && !b.publication_scope.is_all())
        || b.source_scope.is_all() && !b.source_ids.is_empty()
        || b.publication_scope.is_all() && !b.publication_ids.is_empty()
        || b.allow_probes && !(b.vpn && b.allow_changes)
    {
        return Err(invalid());
    }
    let mut tx = app.db.begin().await?;
    for (kind, ids) in [
        ("profile", &b.publication_ids),
        ("subscription", &b.source_ids),
    ] {
        if ids.len() > 512 || ids.iter().collect::<HashSet<_>>().len() != ids.len() {
            return Err(invalid());
        }
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM records WHERE kind=? AND id IN (SELECT value FROM json_each(?))",
        )
        .bind(kind)
        .bind(serde_json::to_string(ids)?)
        .fetch_one(&mut *tx)
        .await?;
        if count != ids.len() as i64 {
            return Err(denied());
        }
    }
    let id = nonce();
    let secret = format!("cs_mcp_{}", nonce());
    let t = now();
    sqlx::query("INSERT INTO mcp_connections(id,name,secret_hash,source_ids,publication_ids,all_sources,all_publications,vpn,allow_changes,allow_probes,created_at,expires_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?)")
    .bind(&id).bind(b.name.trim()).bind(hash(&secret)).bind(serde_json::to_string(&b.source_ids)?).bind(serde_json::to_string(&b.publication_ids)?)
    .bind(b.source_scope.is_all()).bind(b.publication_scope.is_all())
    .bind(b.vpn).bind(b.allow_changes).bind(b.allow_probes).bind(t).bind(t+b.expires_in_days*86400).execute(&mut *tx).await?;
    sqlx::query(
        "UPDATE mcp_connections SET allow_read=?,allow_restore=?,allow_delete=? WHERE id=?",
    )
    .bind(b.allow_read.unwrap_or(true))
    .bind(b.allow_restore.unwrap_or(false))
    .bind(b.allow_delete.unwrap_or(false))
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    let connection = active(&mut tx, &id).await?;
    tx.commit().await?;
    Ok(json!({"connection":connection,"secret":secret}))
}
pub async fn retire(app: &App, id: String, rotate: bool) -> Result<Value> {
    let mut tx = app.db.begin().await?;
    let secret = format!("cs_mcp_{}", nonce());
    let rows=sqlx::query("UPDATE mcp_connections SET epoch=epoch+1,revoked_at=?,secret_hash=? WHERE id=? AND revoked_at IS NULL")
        .bind((!rotate).then(now)).bind(rotate.then(||hash(&secret))).bind(&id).execute(&mut *tx).await?;
    if rows.rows_affected() != 1 {
        return Err(denied());
    }
    let result = if rotate {
        json!({"connection":active(&mut tx,&id).await?,"secret":secret})
    } else {
        json!({"revoked":true})
    };
    tx.commit().await?;
    Ok(result)
}
