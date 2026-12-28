//! Cache-only authoring previews and direct catalog writes.
use super::{
    access::Grant,
    plan::{Action, Effect, Plan},
    trash, *,
};
use crate::{
    db,
    fetcher::Source,
    models::{Profile, Subscription, TemplateMode},
};
use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::SqliteConnection;

pub fn validate_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name != name.trim()
        || name.chars().count() > 100
        || name.chars().any(char::is_control)
    {
        return Err(invalid());
    }
    Ok(())
}
fn validate_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 32
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    {
        return Err(invalid());
    }
    Ok(())
}
fn validate_hours(hours: Option<u32>) -> Result<()> {
    if hours.is_some_and(|v| v > 8760) {
        return Err(invalid());
    }
    Ok(())
}
async fn current(tx: &mut SqliteConnection, kind: &str, id: &str) -> Result<String> {
    validate_id(id)?;
    sqlx::query_scalar("SELECT data FROM records WHERE kind=? AND id=?")
        .bind(kind)
        .bind(id)
        .fetch_optional(tx)
        .await?
        .ok_or_else(denied)
}
pub(super) async fn vacant(tx: &mut SqliteConnection, kind: &str, id: &str) -> Result<()> {
    validate_id(id)?;
    let occupied: bool=sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM records WHERE kind=?1 AND id=?2 UNION ALL SELECT 1 FROM record_trash WHERE kind=?1 AND id=?2)"
    ).bind(kind).bind(id).fetch_one(tx).await?;
    if occupied {
        return Err(Error::new(
            StatusCode::CONFLICT,
            "ID_EXISTS",
            "该 ID 已使用或保留在回收站".into(),
        ));
    }
    Ok(())
}
fn in_use(g: &Grant, dependencies: &[(String, String)]) -> Error {
    let visible: Vec<_> = dependencies
        .iter()
        .filter(|(id, _)| g.publication(id).is_ok())
        .map(|(id, _)| json!({"id":id}))
        .collect();
    let mut error = Error::new(
        StatusCode::CONFLICT,
        "SUBSCRIPTION_IN_USE",
        "该来源仍被订阅引用；未删除任何内容".into(),
    );
    error.3 =
        json!({"dependencies":visible,"hidden_dependencies":visible.len()!=dependencies.len()});
    error
}
pub fn selected_vpn() -> Error {
    Error::new(
        StatusCode::CONFLICT,
        "VPN_TARGET_IN_USE",
        "该记录仍由服务器 VPN 使用或选中，请先在网站切换。".into(),
    )
}

async fn check_saved_vpn(tx: &mut SqliteConnection, kind: &str, id: &str) -> Result<()> {
    let selected: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM records
        WHERE kind='vpn_selection' AND id='current'
        AND json_extract(data,'$.source')=? AND json_extract(data,'$.id')=?)",
    )
    .bind(kind)
    .bind(id)
    .fetch_one(tx)
    .await?;
    if selected {
        return Err(selected_vpn());
    }
    Ok(())
}
pub async fn prepare(tx: &mut SqliteConnection, g: &Grant, action: &Action) -> Result<Plan> {
    let mut proof = Vec::new();
    let mut warnings: Vec<&str> = vec!["不改动正在运行的 VPN。"];
    let (kind, id, name, title, summary, details) = match action {
        Action::SourceCreate {
            id,
            name,
            url,
            auto_update_hours,
        } => {
            if !g.source_scope.is_all() {
                return Err(denied());
            }
            validate_name(name)?;
            validate_hours(*auto_update_hours)?;
            vacant(tx, "subscription", id).await?;
            if let Some(u) = url {
                let u = u.trim();
                if u.len() > 4096 {
                    return Err(invalid());
                }
                crate::fetcher::validate_url(u, false)?;
                let parsed = url::Url::parse(u).map_err(|_| invalid())?;
                if parsed.fragment().is_some() {
                    return Err(invalid());
                }
                reject_source_alias(tx, u, id).await?;
            }
            (
                "source",
                id,
                name.clone(),
                "创建外部来源",
                "创建新的外部订阅来源并拉取验证；预览阶段不发送请求。",
                vec![format!(
                    "自动更新间隔：{} 小时",
                    auto_update_hours.unwrap_or_default()
                )],
            )
        }
        Action::SourceUpdate {
            source_id,
            name,
            url,
            auto_update_hours,
            replace_url,
        } => {
            g.source(source_id)?;
            if let Some(name) = name {
                validate_name(name)?;
            }
            validate_hours(*auto_update_hours)?;
            let raw = current(tx, "subscription", source_id).await?;
            let previous: Subscription = serde_json::from_str(&raw)?;
            proof.push(sign(raw));
            let replacing = *replace_url || url.is_some();
            if replacing {
                let deps = trash::dependents(tx, source_id).await?;
                for (id, _) in &deps {
                    g.publication(id)?;
                }
                proof.push(sign(serde_json::to_vec(&deps)?));
                if let Some(u) = url {
                    let u = u.trim();
                    if u.len() > 4096 {
                        return Err(invalid());
                    }
                    crate::fetcher::validate_url(u, false)?;
                    let parsed = url::Url::parse(u).map_err(|_| invalid())?;
                    if parsed.fragment().is_some() {
                        return Err(invalid());
                    }
                    reject_source_alias(tx, u, source_id).await?;
                }
            }
            if !replacing
                && name.as_ref().is_none_or(|n| &previous.name == n)
                && auto_update_hours.is_none_or(|h| previous.auto_update_hours == h)
            {
                return Err(Error::bad("NO_CHANGE", "没有需要保存的变化"));
            }
            let mut details = vec![];
            if let Some(name) = name {
                details.push(format!("名称改为：{name}"));
            }
            if let Some(hours) = auto_update_hours {
                details.push(format!("自动更新间隔改为：{hours} 小时"));
            }
            if replacing {
                details.push("将替换来源地址并立即验证一次。".into());
            }
            (
                "source",
                source_id,
                source_id.clone(),
                "更新外部来源",
                "更新外部来源的登记信息。",
                details,
            )
        }
        Action::SourceDelete { source_id } => {
            g.source(source_id)?;
            proof.push(sign(current(tx, "subscription", source_id).await?));
            let dependencies = trash::dependents(tx, source_id).await?;
            if !dependencies.is_empty() {
                return Err(in_use(g, &dependencies));
            }
            check_saved_vpn(tx, "external", source_id).await?;
            (
                "source",
                source_id,
                source_id.clone(),
                "删除外部来源",
                "删除后移入回收站，可一键恢复；不级联删除。",
                vec![],
            )
        }
        Action::PublicationCreate {
            id,
            name,
            source_ids,
        } => {
            if !g.publication_scope.is_all() {
                return Err(denied());
            }
            validate_name(name)?;
            vacant(tx, "profile", id).await?;
            if source_ids.is_empty()
                || source_ids.len() > 32
                || source_ids
                    .iter()
                    .collect::<std::collections::HashSet<_>>()
                    .len()
                    != source_ids.len()
            {
                return Err(invalid());
            }
            for source in source_ids {
                g.source(source)?;
                proof.push(sign(current(tx, "subscription", source).await?));
            }
            let template = current(tx, "settings", "global").await?;
            proof.push(sign(template));
            warnings
                .push("创建时复用共享底稿，不执行脚本预览或请求上游；请在网站检查实际生成结果。");
            (
                "publication",
                id,
                name.clone(),
                "创建内部订阅",
                "生成一份新订阅，来源顺序保持不变。",
                vec![format!("来源顺序：{}", source_ids.join("、"))],
            )
        }
        Action::PublicationDelete { publication_id } => {
            g.publication(publication_id)?;
            proof.push(sign(current(tx, "profile", publication_id).await?));
            check_saved_vpn(tx, "internal", publication_id).await?;
            (
                "publication",
                publication_id,
                publication_id.clone(),
                "删除内部订阅",
                "删除后移入回收站，旧订阅地址暂停；恢复后原地址及凭据重新有效。",
                vec![],
            )
        }
        _ => return Err(invalid()),
    };
    let fingerprint = sign(serde_json::to_vec(&(action, &proof))?);
    Ok(Plan {
        view: json!({"kind":json!(action)["kind"],"title":title,"action_label":title,"summary":summary,
            "warnings":warnings,"targets":[{"type":kind,"id":id,"name":name,"details":details}],
            "requires_source_url":action.requires_source_url()}),
        input_version: Some(fingerprint.clone()),
        fingerprint,
        effect: Effect::Catalog,
    })
}
pub async fn reject_source_alias(tx: &mut SqliteConnection, url: &str, id: &str) -> Result<()> {
    // New/replacement URL updates must not replace another source's cache.
    let alias: bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM records WHERE kind='subscription' AND id<>?1 AND json_extract(data,'$.url')=?2 UNION ALL SELECT 1 FROM record_trash WHERE kind='subscription' AND json_extract(data,'$.url')=?2)")
        .bind(id).bind(url).fetch_one(tx).await?;
    if alias {
        return Err(Error::bad("SHARED_CACHE", "不能使用已登记的来源地址"));
    }
    Ok(())
}
pub async fn write(
    tx: &mut SqliteConnection,
    action: &Action,
    source: Option<(&str, &Source, &crate::models::Settings)>,
) -> Result<Value> {
    let (kind, id) = match action {
        Action::SourceDelete { source_id } => {
            trash::soft_delete(tx, "source", source_id).await?;
            ("source", source_id)
        }
        Action::PublicationDelete { publication_id } => {
            trash::soft_delete(tx, "publication", publication_id).await?;
            ("publication", publication_id)
        }
        Action::PublicationCreate {
            id,
            name,
            source_ids,
        } => {
            let now: String = sqlx::query_scalar("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')")
                .fetch_one(&mut *tx)
                .await?;
            let profile = Profile {
                overrides: vec![],
                pinned: None,
                subscription_token: Some(nonce()),
                id: id.clone(),
                name: name.clone(),
                subscription_ids: source_ids.clone(),
                yaml_config: json!({}),
                template_mode: TemplateMode::Reuse,
                script: "function main(config) { return config; }".into(),
                node_filter: None,
                node_filters: Some(vec![]),
                created_at: now.clone(),
                updated_at: now,
            };
            db::put_in(tx, "profile", id, &profile, true).await?;
            ("publication", id)
        }
        Action::SourceCreate {
            id,
            name,
            auto_update_hours,
            ..
        } => {
            let (url, source, settings) = source.ok_or_else(invalid)?;
            reject_source_alias(tx, url, id).await?;
            let now: String = sqlx::query_scalar("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')")
                .fetch_one(&mut *tx)
                .await?;
            let row = Subscription {
                keep_proxy_groups: false,
                auto_update_hours: auto_update_hours.unwrap_or_default(),
                last_update_attempt: Some(now.clone()),
                last_error: None,
                id: id.clone(),
                url: url.into(),
                name: name.clone(),
                display_name_override: Some(name.clone()),
                created_at: now.clone(),
                updated_at: now,
                status: "healthy".into(),
                traffic: source.traffic.clone(),
                nodes_count: source.nodes.len(),
            };
            db::put_in(tx, "subscription", id, &row, true).await?;
            crate::fetcher::store_current(tx, url, settings, source).await?;
            ("source", id)
        }
        Action::SourceUpdate {
            source_id,
            name,
            auto_update_hours,
            ..
        } => {
            let old: Subscription =
                serde_json::from_str(&current(tx, "subscription", source_id).await?)?;
            sqlx::query("UPDATE records SET data=json_set(data,'$.name',?,'$.display_name_override',?,'$.auto_update_hours',?,
                     '$.updated_at', strftime('%Y-%m-%dT%H:%M:%fZ',max(julianday('now'),COALESCE(julianday(?),0)+0.001/86400)))
                     WHERE kind='subscription' AND id=?")
                .bind(name.as_deref().unwrap_or(&old.name)).bind(name.as_deref().or(old.display_name_override.as_deref()))
                .bind(auto_update_hours.unwrap_or(old.auto_update_hours))
                .bind(&old.updated_at).bind(source_id).execute(&mut *tx).await?;
            if let Some((url, source, settings)) = source {
                reject_source_alias(tx, url, source_id).await?;
                sqlx::query("UPDATE records SET data=json_remove(json_set(data,'$.url',?,'$.status','healthy',
                    '$.traffic',json(?),'$.nodes_count',?,'$.last_update_attempt',json_extract(data,'$.updated_at')),'$.last_error')
                    WHERE kind='subscription' AND id=?")
                    .bind(url).bind(serde_json::to_string(&source.traffic)?)
                    .bind(source.nodes.len() as i64).bind(source_id).execute(&mut *tx).await?;
                crate::fetcher::store_current(tx, url, settings, source).await?;
                if url != old.url {
                    sqlx::query("DELETE FROM source_cache WHERE url=? AND NOT EXISTS(
                        SELECT 1 FROM records WHERE kind='subscription' AND json_extract(data,'$.url')=source_cache.url)
                        AND NOT EXISTS(SELECT 1 FROM record_trash WHERE kind='subscription' AND json_extract(data,'$.url')=source_cache.url)")
                        .bind(&old.url).execute(&mut *tx).await?;
                }
            }
            ("source", source_id)
        }
        _ => return Err(invalid()),
    };
    Ok(json!({"type":kind,"id":id,"status":"succeeded"}))
}
