//! Change lifecycle. Authorized MCP connections execute changes directly,
//! recording full history and rollback links so operators can revert with one click.
use super::{
    access::{self, Grant},
    plan::{self, Action, Effect, Plan},
    *,
};
use crate::{
    App, db, fetcher,
    mcp::admin::management_origin,
    models::{Profile, Settings, Subscription},
    vpn,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};

const PENDING: &str = "pending_approval";
const GENERATOR: &str = "studio-1";
const READ: &str = "SELECT c.*,EXISTS(SELECT 1 FROM mcp_reviews WHERE change_id=c.id) reviewed,g.name AS connection_name
 FROM mcp_changes c JOIN mcp_connections g ON g.id=c.connection_id";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    action: Action,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Submit {
    action: Action,
    preview_token: Option<String>,
    request_id: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lookup {
    change_id: String,
}

fn format_url(path: String) -> String {
    management_origin().map_or(path.clone(), |origin| format!("{origin}{path}"))
}

fn attach_restore_links(view: &mut Value) {
    let change_id = view["id"].as_str().unwrap_or_default().to_owned();
    if change_id.is_empty() {
        return;
    }
    let change_url = format_url(format!("/assistants?change={change_id}"));
    view["change_url"] = json!(change_url);

    if view["status"] != "succeeded" {
        return;
    }
    let kind = view["kind"].as_str().unwrap_or_default().to_owned();
    let mut pub_restore_urls = Vec::new();
    if let Some(results) = view.get_mut("results").and_then(Value::as_array_mut) {
        for item in results.iter_mut() {
            let pub_id = item
                .get("publication_id")
                .and_then(Value::as_str)
                .or_else(|| {
                    (item.get("type").and_then(Value::as_str) == Some("publication"))
                        .then(|| item.get("id").and_then(Value::as_str))
                        .flatten()
                })
                .map(str::to_owned);
            let rev_before = item.get("revision_before").and_then(Value::as_i64);
            if let (Some(pid), Some(rev)) = (pub_id, rev_before) {
                let url = format_url(format!("/profiles/{pid}?restore={rev}"));
                item["restore_url"] = json!(url);
                pub_restore_urls.push(url);
            }
        }
    }
    if pub_restore_urls.len() == 1 {
        view["restore_url"] = json!(pub_restore_urls[0]);
    } else if pub_restore_urls.len() > 1
        || matches!(
            kind.as_str(),
            "publication_delete" | "source_delete" | "template_update"
        )
    {
        view["restore_url"] = json!(change_url);
    }
}

fn record(row: &SqliteRow) -> Result<Value> {
    let mut view: Value = serde_json::from_str(row.try_get("preview")?)?;
    let expires = row.try_get("expires_at")?;
    let mut status: &str = row.try_get("status")?;
    if status == PENDING && expires <= now() {
        status = "expired"
    }
    for key in [
        "id",
        "connection_id",
        "connection_name",
        "request_id",
        "receipt",
    ] {
        view[key] = json!(row.try_get::<Option<String>, _>(key)?);
    }
    view["change_id"] = view["id"].clone();
    view["created_at"] = json!(iso(row.try_get("created_at")?));
    view["expires_at"] = json!(iso(expires));
    view["status"] = json!(status);
    if let Some(result) = row.try_get::<Option<String>, _>("result")? {
        view["results"] = serde_json::from_str(&result)?;
    }
    if let Some(rolled_back_at) = row.try_get::<Option<i64>, _>("rolled_back_at")? {
        view["rolled_back_at"] = json!(iso(rolled_back_at));
    }
    attach_restore_links(&mut view);
    Ok(view)
}

fn admin_record(row: &SqliteRow) -> Result<Value> {
    let mut value = record(row)?;
    let has_rollback_blob = row.try_get::<Option<String>, _>("rollback")?.is_some();
    let already_rolled_back = value.get("rolled_back_at").is_some();
    let kind = value["kind"].as_str().unwrap_or_default();
    let has_pub_revision = value
        .get("results")
        .and_then(Value::as_array)
        .is_some_and(|arr| {
            arr.iter().any(|item| {
                item.get("revision_before")
                    .and_then(Value::as_i64)
                    .is_some()
            })
        });
    let can_rollback = !row.try_get::<bool, _>("reviewed")?
        && value["status"] == "succeeded"
        && !already_rolled_back
        && (has_pub_revision
            || has_rollback_blob
            || matches!(kind, "publication_delete" | "source_delete"));
    value["can_rollback"] = json!(can_rollback);
    Ok(value)
}

pub async fn recent(tx: &mut SqliteConnection) -> Result<Vec<Value>> {
    let rows = sqlx::query(&format!(
        "{READ} ORDER BY c.created_at DESC,c.rowid DESC LIMIT 100"
    ))
    .fetch_all(tx)
    .await?;
    rows.iter().map(admin_record).collect()
}

async fn load(tx: &mut SqliteConnection, id: &str) -> Result<SqliteRow> {
    sqlx::query(&format!("{READ} WHERE c.id=?"))
        .bind(id)
        .fetch_optional(tx)
        .await?
        .ok_or_else(denied)
}

fn client(mut v: Value) -> Result<Value> {
    v.as_object_mut()
        .ok_or_else(invalid)?
        .retain(|k, _| !matches!(k.as_str(), "connection_id" | "connection_name" | "id"));
    Ok(v)
}

// Opaque, independently signed dependency and output stamps distinguish
// a changed dependency from an unstable script without publishing a raw hash.
fn binding(g: &Grant, action: &Action, ticket: &str) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec(&(
        GENERATOR,
        g.identity(),
        action,
        ticket,
    ))?)
}
fn ticket(g: &Grant, action: &Action, p: &Plan, expires: i64) -> Result<String> {
    let salt = format!("{expires}.{}", nonce());
    let inputs = sign(serde_json::to_vec(&("inputs", &salt, &p.input_version))?);
    let output = sign(serde_json::to_vec(&("output", &salt, &p.fingerprint))?);
    let token = format!("{salt}.{inputs}.{output}");
    let tag = sign(binding(g, action, &token)?);
    Ok(format!("{token}.{tag}"))
}
fn decode<T: serde::de::DeserializeOwned>(args: Value) -> Result<T> {
    serde_json::from_value(args).map_err(|_| invalid())
}

fn normalize_action(action: &mut Action) {
    if let Action::SourceUpdate {
        url: Some(_),
        replace_url,
        ..
    } = action
    {
        *replace_url = true;
    }
}

pub async fn tool(app: &App, g: &Grant, name: &str, args: Value) -> Result<Value> {
    match name {
        "change_preview" => {
            let Preview { mut action } = decode(args)?;
            normalize_action(&mut action);
            let mut p = plan::build(app, g, &action).await?;
            let exp = (now() + 300).min(g.deadline);
            p.view["preview_token"] = json!(ticket(g, &action, &p, exp)?);
            p.view["expires_at"] = json!(iso(exp));
            Ok(p.view)
        }
        "change_request" => {
            let mut b: Submit = decode(args)?;
            normalize_action(&mut b.action);
            submit(app, g, b).await
        }
        "change_status" | "change_cancel" => {
            let Lookup { change_id } = decode(args)?;
            let mut tx = app.db.begin().await?;
            g.check(&mut tx).await?;
            let row = load(&mut tx, &change_id).await?;
            if row.try_get::<&str, _>("connection_id")? != g.id
                || row.try_get::<i64, _>("epoch")? != g.epoch
            {
                return Err(denied());
            }
            if name == "change_cancel" {
                sqlx::query("UPDATE mcp_changes SET status='cancelled',receipt='操作已取消，未执行' WHERE id=? AND status='queued' AND expires_at>?")
                    .bind(&change_id).bind(now()).execute(&mut *tx).await?;
            }
            let v = record(&load(&mut tx, &change_id).await?)?;
            tx.commit().await?;
            client(v)
        }
        _ => Err(invalid()),
    }
}

async fn replay(
    tx: &mut SqliteConnection,
    g: &Grant,
    action: &Action,
    request_id: &str,
    ticket_hash: Option<&str>,
) -> Result<Option<Value>> {
    let row = if let Some(th) = ticket_hash {
        sqlx::query(&format!(
            "{READ} WHERE c.connection_id=? AND (c.request_id=? OR c.ticket_hash=?) ORDER BY (c.request_id=?) DESC LIMIT 1"
        ))
        .bind(&g.id)
        .bind(request_id)
        .bind(th)
        .bind(request_id)
        .fetch_optional(tx)
        .await?
    } else {
        sqlx::query(&format!(
            "{READ} WHERE c.connection_id=? AND c.request_id=? LIMIT 1"
        ))
        .bind(&g.id)
        .bind(request_id)
        .fetch_optional(tx)
        .await?
    };
    let Some(r) = row else {
        return Ok(None);
    };
    if r.try_get::<i64, _>("epoch")? != g.epoch
        || r.try_get::<&str, _>("action")? != serde_json::to_string(action)?
        || ticket_hash.is_some_and(|th| r.try_get::<&str, _>("ticket_hash").ok() != Some(th))
    {
        return Err(Error::bad(
            "IDEMPOTENCY_CONFLICT",
            "请求标识已用于另一份操作",
        ));
    }
    Ok(Some(client(record(&r)?)?))
}

fn validate_source_url(action: &Action) -> Result<Option<String>> {
    match (action.source_url(), action.requires_source_url()) {
        (Some(url), true) => {
            let url = url.trim();
            if url.is_empty() || url.len() > 4096 {
                return Err(invalid());
            }
            fetcher::validate_url(url, false)?;
            let parsed = url::Url::parse(url).map_err(|_| invalid())?;
            if parsed.fragment().is_some() {
                return Err(invalid());
            }
            Ok(Some(url.to_owned()))
        }
        (None, true) => Err(Error::bad(
            "SOURCE_URL_REQUIRED",
            "请提供有效的来源订阅地址",
        )),
        (None, false) => Ok(None),
        (Some(_), false) => Err(invalid()),
    }
}

async fn submit(app: &App, g: &Grant, b: Submit) -> Result<Value> {
    let request_id = match b.request_id {
        Some(ref id) => {
            if id.is_empty()
                || id.len() > 128
                || !id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-.:".contains(&c))
            {
                return Err(invalid());
            }
            id.clone()
        }
        None => nonce(),
    };
    let explicit_ticket_hash = b.preview_token.as_deref().map(hash);
    {
        let mut tx = app.db.begin().await?;
        g.check(&mut tx).await?;
        if let Some(v) = replay(
            &mut tx,
            g,
            &b.action,
            &request_id,
            explicit_ticket_hash.as_deref(),
        )
        .await?
        {
            return Ok(v);
        }
    }
    let source_url = validate_source_url(&b.action)?;

    let (p, token_expires) = if let Some(ref preview_token) = b.preview_token {
        let (ticket, sig) = preview_token.rsplit_once('.').ok_or_else(stale)?;
        let expires = ticket
            .split_once('.')
            .and_then(|(t, _)| t.parse::<i64>().ok())
            .ok_or_else(stale)?;
        if expires <= now() {
            return Err(stale());
        }
        if !valid(binding(g, &b.action, ticket)?, sig) {
            return Err(stale());
        }
        let (prefix, output) = ticket.rsplit_once('.').ok_or_else(stale)?;
        let (salt, inputs) = prefix.rsplit_once('.').ok_or_else(stale)?;
        let p = plan::build(app, g, &b.action)
            .await
            .map_err(|e| if e.1 == "BUSY" { e } else { stale() })?;
        if !valid(
            serde_json::to_vec(&("inputs", salt, &p.input_version))?,
            inputs,
        ) {
            return Err(stale());
        }
        if !valid(
            serde_json::to_vec(&("output", salt, &p.fingerprint))?,
            output,
        ) {
            if p.input_version.is_none() {
                return Err(stale());
            }
            return Err(Error::bad(
                "NON_REPRODUCIBLE",
                "相同输入的生成结果不同，请在原编辑器核对脚本",
            ));
        }
        (p, Some(expires))
    } else {
        let p = plan::build(app, g, &b.action).await?;
        (p, None)
    };

    let ticket_hash = explicit_ticket_hash
        .clone()
        .unwrap_or_else(|| hash(nonce()));
    let id = nonce();
    let t = now();
    {
        let mut tx = app.db.begin().await?;
        g.check(&mut tx).await?;
        if let Some(v) = replay(
            &mut tx,
            g,
            &b.action,
            &request_id,
            explicit_ticket_hash.as_deref(),
        )
        .await?
        {
            return Ok(v);
        }
        p.verify(&mut tx, g, &b.action).await?;
        if token_expires.is_some_and(|exp| exp <= now()) {
            return Err(stale());
        }
        let inserted = sqlx::query("INSERT OR IGNORE INTO mcp_changes(id,connection_id,epoch,server_epoch,request_id,ticket_hash,action,fingerprint,preview,status,created_at,expires_at) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&id).bind(&g.id).bind(g.epoch).bind(g.server_epoch).bind(&request_id).bind(&ticket_hash)
            .bind(serde_json::to_string(&b.action)?).bind(&p.fingerprint).bind(serde_json::to_string(&p.view)?)
            .bind("queued").bind(t).bind((t+900).min(g.deadline)).execute(&mut *tx).await?;
        if inserted.rows_affected() != 1 {
            return Err(Error::bad("PREVIEW_USED", "试算已用于其他操作，请重新试算"));
        }
        tx.commit().await?;
    }

    // Execute immediately without waiting for manual approval.
    let worker = tokio::spawn(run(app.clone(), id.clone(), source_url));
    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), worker).await;

    let mut tx = app.db.begin().await?;
    let v = record(&load(&mut tx, &id).await?)?;
    tx.commit().await?;
    client(v)
}

pub async fn detail(app: &App, id: &str) -> Result<Value> {
    let mut tx = app.db.begin().await?;
    let row = load(&mut tx, id).await?;
    let v = admin_record(&row)?;
    Ok(json!({"change": v}))
}

pub async fn rollback(app: &App, id: &str) -> Result<Value> {
    let (kind, status, results, rollback_blob, already_rolled_back) = {
        let mut tx = app.db.begin().await?;
        let row = load(&mut tx, id).await?;
        if row.try_get::<bool, _>("reviewed")? {
            return Err(denied());
        }
        let view = admin_record(&row)?;
        let kind = view["kind"].as_str().unwrap_or_default().to_owned();
        let status = view["status"].as_str().unwrap_or_default().to_owned();
        let results = view.get("results").cloned().unwrap_or(json!([]));
        let rollback_blob: Option<String> = row.try_get("rollback")?;
        let already = row.try_get::<Option<i64>, _>("rolled_back_at")?.is_some();
        (kind, status, results, rollback_blob, already)
    };
    if status != "succeeded" {
        return Err(Error::bad("NOT_ROLLBACKABLE", "仅已完成的变更支持回退"));
    }
    if already_rolled_back {
        return Err(Error::bad("ALREADY_ROLLED_BACK", "本次变更已经回退过了"));
    }

    let note = match kind.as_str() {
        "publication_delete" | "source_delete" => {
            let trash_kind = if kind == "source_delete" {
                "source"
            } else {
                "publication"
            };
            let target_id = results
                .as_array()
                .and_then(|arr| arr.first())
                .and_then(|item| item.get("id").and_then(Value::as_str))
                .ok_or_else(invalid)?;
            super::trash::restore(app, trash_kind, target_id).await?;
            let mut tx = app.db.begin().await?;
            sqlx::query("UPDATE mcp_changes SET rolled_back_at=? WHERE id=?")
                .bind(now())
                .bind(id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            "已从回收站恢复项目。".to_owned()
        }
        "template_update" => {
            let raw_blob = rollback_blob
                .ok_or_else(|| Error::bad("NOT_ROLLBACKABLE", "此记录没有保存底稿快照"))?;
            let blob: Value = serde_json::from_str(&raw_blob)?;
            let old_template = blob
                .get("template")
                .ok_or_else(|| Error::bad("NOT_ROLLBACKABLE", "底稿快照无效"))?;
            let _guard = app.mutations.lock().await;
            let mut tx = app.db.begin().await?;
            let marker = super::versions::marker(&mut tx).await?;
            sqlx::query("UPDATE records SET data=json_set(data,'$.template',json(?)) WHERE kind='settings' AND id='global'")
                .bind(serde_json::to_string(old_template)?)
                .execute(&mut *tx)
                .await?;
            super::versions::shared(&mut tx, marker, None, "恢复共享模板").await?;
            sqlx::query("UPDATE mcp_changes SET rolled_back_at=? WHERE id=?")
                .bind(now())
                .bind(id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            "已恢复修改前的共享底稿。".to_owned()
        }
        "publication_update" | "publication_batch" | "publication_restore" => {
            let items = results.as_array().ok_or_else(invalid)?;
            let mut pairs = Vec::new();
            for item in items {
                let pub_id = item
                    .get("publication_id")
                    .and_then(Value::as_str)
                    .or_else(|| item.get("id").and_then(Value::as_str));
                let rev_before = item.get("revision_before").and_then(Value::as_i64);
                if let (Some(pid), Some(rev)) = (pub_id, rev_before) {
                    pairs.push((pid.to_owned(), rev));
                }
            }
            if pairs.is_empty() {
                return Err(Error::bad("NOT_ROLLBACKABLE", "没有可回退的历史版本"));
            }
            let _guard = app.mutations.lock().await;
            let mut tx = app.db.begin().await?;
            for (pid, rev) in &pairs {
                let live_raw: String =
                    sqlx::query_scalar("SELECT data FROM records WHERE kind='profile' AND id=?")
                        .bind(pid)
                        .fetch_optional(&mut *tx)
                        .await?
                        .ok_or_else(|| {
                            Error::new(
                                axum::http::StatusCode::NOT_FOUND,
                                "NOT_FOUND",
                                format!("订阅 {pid} 不存在，无法回退"),
                            )
                        })?;
                let live: Profile = serde_json::from_str(&live_raw)?;
                let mut restored = super::versions::restore_profile(&mut tx, pid, *rev).await?;
                if restored.pinned.is_none() {
                    return Err(invalid());
                }
                restored.created_at = live.created_at;
                restored.subscription_token = live.subscription_token;
                restored.updated_at = sqlx::query_scalar(
                    "SELECT strftime('%Y-%m-%dT%H:%M:%fZ', max(julianday('now'), julianday(?) + 0.001/86400))",
                )
                .bind(&live.updated_at)
                .fetch_one(&mut *tx)
                .await?;
                super::versions::save(&mut tx, &restored, false, None, "恢复历史版本").await?;
            }
            sqlx::query("UPDATE mcp_changes SET rolled_back_at=? WHERE id=?")
                .bind(now())
                .bind(id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            format!("已回退 {} 份星笺订阅到修改前版本。", pairs.len())
        }
        _ => {
            return Err(Error::bad("NOT_ROLLBACKABLE", "该类型操作不支持一键回退"));
        }
    };

    let mut tx = app.db.begin().await?;
    let change = admin_record(&load(&mut tx, id).await?)?;
    Ok(json!({"rolled_back": true, "message": note, "change": change}))
}

async fn check_owner(tx: &mut SqliteConnection, row: &SqliteRow) -> Result<Grant> {
    let g = access::active(tx, row.try_get("connection_id")?).await?;
    if !(g.allow_changes || g.allow_restore || g.allow_delete)
        || g.epoch != row.try_get::<i64, _>("epoch")?
        || g.server_epoch != row.try_get::<i64, _>("server_epoch")?
    {
        return Err(denied());
    }
    Ok(g)
}
async fn run(app: App, id: String, source_url: Option<String>) {
    if let Err(error) = execute(&app, &id, source_url).await {
        let status = match error.1 {
            "PREVIEW_STALE" | "PERMISSION_DENIED" | "CACHE_MISSING" => "stale",
            _ => "failed",
        };
        // Errors never contain a raw script result or URL in a receipt.
        let note = if status == "stale" {
            "内容或授权已变化，请重新试算"
        } else {
            "未能完成操作，请核对后重试"
        };
        let _=sqlx::query("UPDATE mcp_changes SET status=CASE WHEN status='running' THEN 'unknown_runtime' ELSE ? END,receipt=CASE WHEN status='running' THEN '运行结果未确认，请先核实状态' ELSE ? END WHERE id=? AND status IN ('queued','running')")
            .bind(status).bind(note).bind(&id).execute(&app.db).await;
    }
}
async fn execute(app: &App, id: &str, source_url: Option<String>) -> Result<()> {
    let (g, action, expected) = {
        let mut tx = app.db.begin().await?;
        let row = load(&mut tx, id).await?;
        (
            check_owner(&mut tx, &row).await?,
            serde_json::from_str::<Action>(row.try_get("action")?)?,
            row.try_get::<String, _>("fingerprint")?,
        )
    };
    let mut renderer = Some(RENDER.acquire().await.map_err(|_| busy())?);
    let p = plan::prepare(app, &g, &action)
        .await
        .map_err(|e| if e.1 == "BUSY" { e } else { stale() })?;
    if p.fingerprint != expected {
        return Err(stale());
    }
    if action.vpn() {
        action.vpn_scope(app, &g).await?
    }
    // The URL exists only in this task. Neither the preview nor
    // queued action, audit or receipt gets a copy.
    let approved_source = if let Some(url) = source_url {
        let source_id = match &action {
            Action::SourceCreate { id, .. } => id,
            Action::SourceUpdate { source_id, .. } => source_id,
            _ => return Err(invalid()),
        };
        {
            let mut tx = app.db.begin().await?;
            let row = load(&mut tx, id).await?;
            check_owner(&mut tx, &row).await?;
            if row.try_get::<&str, _>("status")? != "queued"
                || row.try_get::<i64, _>("expires_at")? <= now()
            {
                return Err(stale());
            }
            p.verify(&mut tx, &g, &action).await?;
            super::catalog::reject_source_alias(&mut tx, &url, source_id).await?;
        }
        drop(renderer.take());
        let fence = crate::source_write::Fence::read(app, &url).await?;
        let fetched = fetcher::fetch(&url, &fence.settings).await?;
        Some((url, fetched, fence))
    } else if action.requires_source_url() {
        return Err(invalid());
    } else {
        None
    };
    // Use the same write boundary as the editor. The preview above and
    // all network work remain outside this critical section.
    let _editor_guard = if matches!(
        p.effect,
        Effect::Save(_) | Effect::Create(_) | Effect::Template(_) | Effect::Catalog
    ) {
        Some(app.mutations.lock().await)
    } else {
        None
    };
    let _vpn_guard = match &action {
        Action::SourceDelete { source_id } => Some(
            app.vpn
                .guard_catalog_delete(vpn::SourceKind::External, source_id)?,
        ),
        Action::PublicationDelete { publication_id } => Some(
            app.vpn
                .guard_catalog_delete(vpn::SourceKind::Internal, publication_id)?,
        ),
        _ => None,
    };
    let mut tx = app.db.begin().await?;
    p.verify(&mut tx, &g, &action).await?;
    let claimed = sqlx::query(
        "UPDATE mcp_changes SET status='running' WHERE id=? AND status='queued' AND expires_at>?",
    )
    .bind(id)
    .bind(now())
    .execute(&mut *tx)
    .await?;
    if claimed.rows_affected() != 1 {
        return Err(stale());
    }
    let mut results = Vec::new();
    let mut rollback_blob: Option<String> = None;
    let note = match p.effect {
        Effect::Catalog => {
            if let Some((_, _, fence)) = &approved_source {
                fence.check(&mut tx, None).await?;
            }
            let data = approved_source
                .as_ref()
                .map(|(url, source, fence)| (url.as_str(), source, &fence.settings));
            let marker = super::versions::marker(&mut tx).await?;
            results.push(super::catalog::write(&mut tx, &action, data).await?);
            super::versions::shared(&mut tx, marker, Some(&g), "更新订阅或来源").await?;
            if matches!(
                &action,
                Action::SourceDelete { .. } | Action::PublicationDelete { .. }
            ) {
                "已移入回收站，可一键恢复。".into()
            } else {
                "已保存，正在运行的 VPN 未改动。".into()
            }
        }
        Effect::Create(mut profile) => {
            let now: String = sqlx::query_scalar("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')")
                .fetch_one(&mut *tx)
                .await?;
            profile.subscription_token = Some(nonce());
            profile.created_at = now.clone();
            profile.updated_at = now;
            super::versions::save(&mut tx, &profile, true, Some(&g), "MCP 更新订阅").await?;
            let revision: i64 =
                sqlx::query_scalar("SELECT max(revision) FROM profile_history WHERE profile_id=?")
                    .bind(&profile.id)
                    .fetch_one(&mut *tx)
                    .await?;
            results.push(json!({
                "type": "publication",
                "publication_id": profile.id,
                "id": profile.id,
                "status": "succeeded",
                "revision_after": revision,
            }));
            "已克隆并保存新星笺订阅，原订阅与正在运行的 VPN 未改动。".into()
        }
        Effect::Save(profiles) => {
            for mut profile in profiles {
                profile.updated_at = sqlx::query_scalar("SELECT strftime('%Y-%m-%dT%H:%M:%fZ', max(julianday('now'), julianday(?) + 0.001/86400))")
                    .bind(&profile.updated_at).fetch_one(&mut *tx).await?;
                super::versions::save(&mut tx, &profile, false, Some(&g), "MCP 更新订阅").await?;
                let revision: i64 = sqlx::query_scalar(
                    "SELECT max(revision) FROM profile_history WHERE profile_id=?",
                )
                .bind(&profile.id)
                .fetch_one(&mut *tx)
                .await?;
                let before = p.view["targets"]
                    .as_array()
                    .and_then(|v| v.iter().find(|x| x["id"] == profile.id))
                    .ok_or_else(invalid)?;
                results.push(json!({
                    "type": "publication",
                    "id": profile.id,
                    "publication_id": profile.id,
                    "status": "succeeded",
                    "revision_before": before["revision_before"],
                    "revision_after": revision
                }));
            }
            format!(
                "已保存 {} 份星笺订阅，客户端下次拉取时读取新配置。服务器 VPN 未改动。",
                results.len()
            )
        }
        Effect::Template(settings) => {
            let old_raw: String = sqlx::query_scalar(
                "SELECT data FROM records WHERE kind='settings' AND id='global'",
            )
            .fetch_one(&mut *tx)
            .await?;
            let old_settings: Settings = serde_json::from_str(&old_raw)?;
            rollback_blob = Some(serde_json::to_string(&json!({
                "kind": "template",
                "template": old_settings.template
            }))?);
            let marker: i64 =
                sqlx::query_scalar("SELECT coalesce(max(revision),0) FROM profile_history")
                    .fetch_one(&mut *tx)
                    .await?;
            // Do not overwrite unrelated settings changed while Boa ran.
            sqlx::query("UPDATE records SET data=json_set(data,'$.template',json(?)) WHERE kind='settings' AND id='global'")
                .bind(serde_json::to_string(&settings.template)?).execute(&mut *tx).await?;
            super::versions::shared(&mut tx, marker, Some(&g), "更新共享模板").await?;
            results.push(json!({"type":"template","id":"global","status":"succeeded"}));
            "已保存共享底稿。独立配置、运行中的 VPN 均未改变。".into()
        }
        Effect::Refresh(source) => {
            tx.commit().await?;
            drop(renderer.take());
            return refresh(app, id, &g, &action, &source, &expected).await;
        }
        Effect::Vpn(expect) => {
            tx.commit().await?;

            let report = vpn::mcp::execute(app, json!(action), &expect).await?;
            let status = report["status"]
                .as_str()
                .filter(|s| {
                    matches!(
                        *s,
                        "succeeded" | "failed" | "rolled_back" | "unknown_runtime"
                    )
                })
                .ok_or_else(invalid)?;
            let note = report["receipt"].as_str().ok_or_else(invalid)?;
            let mut tx = app.db.begin().await?;
            settle(
                &mut tx,
                id,
                status,
                note,
                json!([{"type":"vpn","id":"server","status":status}]),
                None,
            )
            .await?;
            tx.commit().await?;
            return Ok(());
        }
    };
    settle(
        &mut tx,
        id,
        "succeeded",
        &note,
        json!(results),
        rollback_blob.as_deref(),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}
async fn settle(
    tx: &mut SqliteConnection,
    id: &str,
    status: &str,
    note: &str,
    results: Value,
    rollback: Option<&str>,
) -> Result<()> {
    let n = sqlx::query(
        "UPDATE mcp_changes SET status=?,receipt=?,result=?,rollback=COALESCE(?,rollback) WHERE id=? AND status='running'",
    )
    .bind(status)
    .bind(note)
    .bind(serde_json::to_string(&results)?)
    .bind(rollback)
    .bind(id)
    .execute(tx)
    .await?;
    if n.rows_affected() != 1 {
        return Err(stale());
    }
    Ok(())
}
async fn refresh(
    app: &App,
    id: &str,
    g: &Grant,
    action: &Action,
    source_id: &str,
    expected: &str,
) -> Result<()> {
    // Pin the one approved URL before network I/O. Guard its cache again
    // after the request. Never hold SQLite or the mutation lock across HTTP.
    let (mut sub, settings): (Subscription, Settings) = {
        let mut tx = app.db.begin().await?;
        g.check(&mut tx).await?;
        let snap = super::snapshot::Snapshot::capture(&mut tx, g, action).await?;
        if snap.fingerprint != expected {
            return Err(stale());
        }
        (snap.refresh.ok_or_else(stale)?, snap.settings)
    };
    let attempt = db::now(&app.db).await?;
    let outcome = fetcher::fetch(&sub.url, &settings).await;
    let _editor_guard = app.mutations.lock().await;
    let mut tx = app.db.begin().await?;
    if g.check(&mut tx).await.is_err()
        || !super::snapshot::Snapshot::capture(&mut tx, g, action)
            .await
            .is_ok_and(|s| s.fingerprint == expected)
    {
        settle(
            &mut tx,
            id,
            "stale",
            "请求期间来源或授权已改变，未写入结果。",
            json!([]),
            None,
        )
        .await?;
    } else {
        crate::source_write::finish(&mut tx, &mut sub, &settings, attempt, &outcome).await?;
        let (status, note) = match outcome {
            Ok(_) => ("succeeded", "刷新完成，已验证并保存来源缓存。"),
            Err(e) if e.1 == "FETCH_ERROR" => {
                ("failed", "下载失败，请检查来源或网络设置，原缓存未被替换。")
            }
            Err(_) => ("failed", "解析或校验失败，原缓存未被替换。"),
        };
        settle(
            &mut tx,
            id,
            status,
            note,
            json!([{"type":"source","id":source_id,"status":status}]),
            None,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}
