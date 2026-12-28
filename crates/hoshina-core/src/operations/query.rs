use super::{access::Grant, denied, diagnostics, invalid, now, sign, valid};
use crate::{
    App,
    error::{Error, Result},
    models::{Profile, Settings, Subscription, TemplateMode},
};
use serde_json::{Value, json};
use sqlx::SqliteConnection;

fn validate(args: &Value, keys: &[&str]) -> Result<()> {
    let map = args.as_object().ok_or_else(invalid)?;
    if map.keys().any(|k| !keys.contains(&k.as_str())) {
        return Err(invalid());
    }
    Ok(())
}
fn string<'a>(args: &'a Value, field: &str) -> Result<Option<&'a str>> {
    args.get(field)
        .map(|v| {
            v.as_str()
                .filter(|s| !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control))
                .ok_or_else(invalid)
        })
        .transpose()
}
fn choice<'a>(args: &'a Value, field: &str, values: &[&str], default: &'a str) -> Result<&'a str> {
    let val = string(args, field)?.unwrap_or(default);
    if values.contains(&val) {
        Ok(val)
    } else {
        Err(invalid())
    }
}
fn missing() -> Error {
    Error::new(
        axum::http::StatusCode::CONFLICT,
        "CURSOR_STALE",
        "数据已变化，请从第一页重新读取".into(),
    )
}

// Names are labels, not URLs or credentials. Source labels may come from an
// upstream header, so always use the registered ID instead of echoing upstream text.
pub(super) fn safe_label<'a>(name: &'a str, id: &'a str) -> &'a str {
    if !name.is_empty()
        && name.chars().count() <= 100
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || " ._()-（）·".contains(c))
    {
        name
    } else {
        id
    }
}
fn mode(p: &Profile) -> &'static str {
    match p.template_mode {
        TemplateMode::Independent => "independent",
        TemplateMode::Reuse => "reuse",
        TemplateMode::Merge => "merge",
    }
}
async fn profiles(tx: &mut SqliteConnection, g: &Grant) -> Result<Vec<(Profile, i64)>> {
    let rows: Vec<(String,i64)> = sqlx::query_as("SELECT r.data,COALESCE((SELECT max(h.revision) FROM profile_history h WHERE h.profile_id=r.id),0) FROM records r WHERE r.kind='profile' AND (? OR r.id IN(SELECT value FROM json_each(?))) ORDER BY r.id")
        .bind(g.publication_scope.is_all()).bind(serde_json::to_string(&g.publication_ids)?).fetch_all(tx).await?;
    rows.into_iter()
        .map(|(raw, rev)| Ok((serde_json::from_str(&raw)?, rev)))
        .collect()
}
struct SourceRow {
    sub: Subscription,
    last_success: Option<String>,
    current: bool,
}
async fn sources(tx: &mut SqliteConnection, g: &Grant) -> Result<Vec<SourceRow>> {
    let settings: String =
        sqlx::query_scalar("SELECT data FROM records WHERE kind='settings' AND id='global'")
            .fetch_one(&mut *tx)
            .await?;
    let network = crate::fetcher::network_key(&serde_json::from_str(&settings)?)?;
    let rows:Vec<(String,Option<String>,bool)>=sqlx::query_as("SELECT r.data,strftime('%Y-%m-%dT%H:%M:%fZ',c.fetched_at),COALESCE(c.generation=s.generation AND c.network_key=?,0) FROM records r CROSS JOIN source_cache_state s LEFT JOIN source_cache c ON c.url=json_extract(r.data,'$.url') WHERE r.kind='subscription' AND (? OR r.id IN(SELECT value FROM json_each(?))) ORDER BY r.id")
        .bind(network).bind(g.source_scope.is_all()).bind(serde_json::to_string(&g.source_ids)?).fetch_all(tx).await?;
    rows.into_iter()
        .map(|(raw, last_success, current)| {
            Ok(SourceRow {
                sub: serde_json::from_str(&raw)?,
                last_success,
                current,
            })
        })
        .collect()
}
impl SourceRow {
    fn state(&self) -> &str {
        match self.sub.status.as_str() {
            "healthy" => "healthy",
            "error" => "error",
            "failed" => "failed",
            _ => "unknown",
        }
    }
    fn view(&self) -> Value {
        let state = self.state();
        let mut v = json!({"id":self.sub.id,"name":self.sub.id,"state":state,"last_attempt":self.sub.last_update_attempt,"last_success":self.last_success,"refresh_interval_hours":self.sub.auto_update_hours,"cache_status":if self.last_success.is_none(){"missing"}else if self.current{"cached"}else{"invalidated"},"traffic_complete":self.sub.traffic.is_some(),"nodes_count":self.sub.nodes_count});
        if matches!(state, "failed" | "error") {
            v["last_error"] = match &self.sub.last_error {
                Some(err) => json!(err),
                None => json!({"category":"UNKNOWN","summary":"最近一次同步失败，无详细分类记录"}),
            };
        }
        v
    }
}
fn pub_view(p: &Profile, rev: i64, g: &Grant) -> Value {
    json!({"pinned":p.pinned.is_some(),"id":p.id,"name":safe_label(&p.name,&p.id),"revision":rev,"source_count":p.subscription_ids.iter().filter(|id|g.source(id).is_ok()).count(),"template_mode":mode(p)})
}

fn page_with_cursor(
    args: &Value,
    identity: (&str, i64, i64),
    tool: &str,
    items: Vec<Value>,
    cursor_value: Option<&str>,
    prefix: &str,
) -> Result<Value> {
    let limit = args
        .get("limit")
        .map(|v| {
            v.as_u64()
                .filter(|n| (1..=50).contains(n))
                .ok_or_else(invalid)
        })
        .transpose()?
        .unwrap_or(20) as usize;
    let mut filters = args.clone();
    let filter_obj = filters.as_object_mut().ok_or_else(invalid)?;
    filter_obj.remove("cursor");
    filter_obj.remove("nodes_cursor");
    filter_obj.remove("limit");
    let basis = sign(serde_json::to_vec(&(identity, tool, filters, &items))?);
    let at = if let Some(raw_cur) = cursor_value {
        let cur = raw_cur.strip_prefix(prefix).unwrap_or(raw_cur);
        let (at, tag) = cur.split_once('.').ok_or_else(invalid)?;
        let at: usize = at.parse().map_err(|_| invalid())?;
        if at >= items.len() || !valid(format!("{basis}.{at}"), tag) {
            return Err(missing());
        }
        at
    } else {
        0
    };
    let end = (at + limit).min(items.len());
    let next =
        (end < items.len()).then(|| format!("{prefix}{end}.{}", sign(format!("{basis}.{end}"))));
    Ok(json!({"items":&items[at..end],"next_cursor":next}))
}

fn page(args: &Value, identity: (&str, i64, i64), tool: &str, items: Vec<Value>) -> Result<Value> {
    page_with_cursor(args, identity, tool, items, string(args, "cursor")?, "")
}

fn template_projection(cfg: &Value) -> Value {
    json!({"mode":cfg["mode"].as_str().filter(|v|matches!(*v,"rule"|"global"|"direct")),
         "ipv6":cfg["ipv6"].as_bool(),
         "log_level":cfg["log-level"].as_str().filter(|v|matches!(*v,"silent"|"error"|"warning"|"info"|"debug")),
         "group_count":cfg["proxy-groups"].as_array().map_or(0,Vec::len),
         "rule_count":cfg["rules"].as_array().map_or(0,Vec::len)})
}
fn candidate(value: &Value, base: &Value) -> Result<Value> {
    let patch: super::plan::TemplatePatch =
        serde_json::from_value(value.clone()).map_err(|_| invalid())?;
    let mut result = base.clone();
    patch.apply(&mut result)?;
    Ok(result)
}
fn effective(profile: &Profile, global: &Value) -> Value {
    let global = profile
        .pinned
        .as_ref()
        .map(|d| &d["template"])
        .unwrap_or(global);
    match profile.template_mode {
        TemplateMode::Independent => profile.yaml_config.clone(),
        TemplateMode::Reuse => global.clone(),
        TemplateMode::Merge => {
            let mut merged = global.clone();
            crate::models::merge_template(&mut merged, &profile.yaml_config);
            merged
        }
    }
}

// Preserve the engine's cache-validity rules: the current cache generation
// and its network settings must both match the captured settings.
async fn load_inputs(
    tx: &mut SqliteConnection,
    p: &Profile,
    s: &Settings,
) -> Result<Vec<crate::fetcher::Source>> {
    if p.subscription_ids.is_empty() || p.subscription_ids.len() > 32 {
        return Err(invalid());
    }
    let network = crate::fetcher::network_key(s)?;
    let mut result = Vec::with_capacity(p.subscription_ids.len());
    let mut total = 0;
    for id in &p.subscription_ids {
        let cached:Option<(String, bool)>=sqlx::query_as("SELECT c.data,COALESCE(json_extract(r.data,'$.keep_proxy_groups'),0) FROM records r JOIN source_cache c ON c.url=json_extract(r.data,'$.url') JOIN source_cache_state state ON state.id=1 AND state.generation=c.generation WHERE r.kind='subscription' AND r.id=? AND c.network_key=?")
            .bind(id).bind(&network).fetch_optional(&mut *tx).await?;
        let (data, keep) = cached.ok_or_else(|| {
            let mut e = Error::bad("CACHE_MISSING", "缺少有效缓存，请先在管理端刷新来源");
            e.3 = json!({"source_id":id});
            e
        })?;
        total += data.len();
        if total > 64 * 1024 * 1024 {
            return Err(Error::bad("PREVIEW_LIMIT", "缓存过大，请减少试算对象"));
        }
        let mut source: crate::fetcher::Source = serde_json::from_str(&data)?;
        source.keep_proxy_groups = keep;
        result.push(source);
    }
    Ok(result)
}

async fn scope_count(
    tx: &mut SqliteConnection,
    kind: &str,
    scope: super::access::Scope,
    selected: usize,
) -> Result<usize> {
    if !scope.is_all() {
        return Ok(selected);
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM records WHERE kind=?")
        .bind(kind)
        .fetch_one(tx)
        .await?;
    Ok(count as usize)
}
pub async fn query(app: &App, g: &Grant, tool: &str, args: Value) -> Result<Value> {
    let mut tx = app.db.begin().await?;
    g.check(&mut tx).await?;
    let paged = |items| page(&args, g.identity(), tool, items);
    match tool {
        "studio_overview" => {
            validate(&args, &[])?;
            let mut publications = vec![];
            for (p, r) in profiles(&mut tx, g).await? {
                if p.subscription_ids.iter().any(|s| g.source(s).is_err()) {
                    continue;
                }
                let row:(String,String,Option<bool>)=sqlx::query_as("SELECT message,origin,json_extract(validation,'$.passed') FROM version_info WHERE revision=?").bind(r).fetch_one(&mut *tx).await?;
                publications.push(json!({"publication_id":p.id,"revision":r,"message":row.0,"source":row.1,"validated":row.2}));
            }
            publications.sort_by_key(|v| std::cmp::Reverse(v["revision"].as_i64()));
            let default = super::versions::default_publication(g)
                .filter(|id| publications.iter().any(|v| v["publication_id"] == *id));
            let ids: Vec<_> = publications.iter().map(|p| &p["publication_id"]).collect();
            let recent:Vec<String>=sqlx::query_scalar(
                "SELECT json_object('publication_id',profile_id,'revision',revision,'message',message,'source',origin,'saved_at',saved_at)
                 FROM profile_history JOIN version_info USING(revision)
                 WHERE profile_id IN (SELECT value FROM json_each(?))
                 AND (? OR NOT EXISTS(SELECT 1 FROM json_each(data,'$.subscription_ids') WHERE value NOT IN (SELECT value FROM json_each(?))))
                 ORDER BY revision DESC LIMIT 5")
              .bind(serde_json::to_string(&ids)?).bind(g.source_scope.is_all()).bind(serde_json::to_string(&g.source_ids)?).fetch_all(&mut *tx).await?;
            let recent = recent
                .into_iter()
                .map(|s| serde_json::from_str::<Value>(&s))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(
                json!({"default_publication":default,"revision":publications.iter().find(|v|v["publication_id"].as_str()==default.as_deref()).map(|v|&v["revision"]),"recent_changes":recent,"publications":publications,"aliases":super::versions::aliases(),"direct_apply":g.allow_changes,"history_restore":g.allow_restore,"permissions":{"read":g.allow_read,"write":g.allow_changes,"restore":g.allow_restore,"delete":g.allow_delete},"source_count":scope_count(&mut tx,"subscription",g.source_scope,g.source_ids.len()).await?,"publication_count":publications.len(),"vpn":g.vpn,"allow_changes":g.allow_changes,"allow_probes":g.allow_probes,"observed_at":super::iso(now())}),
            )
        }
        "source_list" => {
            validate(&args, &["cursor", "limit", "state"])?;
            let state = choice(
                &args,
                "state",
                &[
                    "all", "healthy", "error", "failed", "unknown", "cached", "missing",
                ],
                "all",
            )?;
            paged(
                sources(&mut tx, g)
                    .await?
                    .iter()
                    .filter(|s| match state {
                        "all" => true,
                        "cached" => s.current,
                        "missing" => s.last_success.is_none(),
                        v => s.state() == v,
                    })
                    .map(SourceRow::view)
                    .collect(),
            )
        }
        "source_inspect" => {
            validate(
                &args,
                &["source_id", "section", "cursor", "nodes_cursor", "limit"],
            )?;
            let id = string(&args, "source_id")?.ok_or_else(invalid)?;
            g.source(id)?;
            let s = sources(&mut tx, g)
                .await?
                .into_iter()
                .find(|s| s.sub.id == id)
                .ok_or_else(denied)?;
            match choice(
                &args,
                "section",
                &["summary", "references", "nodes"],
                "summary",
            )? {
                "references" => paged(
                    profiles(&mut tx, g)
                        .await?
                        .iter()
                        .filter(|(p, _)| p.subscription_ids.iter().any(|r| r == id))
                        .map(|(p, r)| pub_view(p, *r, g))
                        .collect(),
                ),
                "nodes" => {
                    // SQL projects only node name and protocol type. Never deserialize upstream
                    // node credentials, server addresses, ports, passwords or UUIDs.
                    let rows: Vec<(String, String)> = sqlx::query_as(
                        "SELECT COALESCE(json_extract(n.value,'$.name'),''), COALESCE(json_extract(n.value,'$.type'),'other') \
                         FROM source_cache c, json_each(c.data,'$.nodes') n \
                         WHERE c.url=?",
                    )
                    .bind(&s.sub.url)
                    .fetch_all(&mut *tx)
                    .await?;
                    let mut counts = std::collections::BTreeMap::new();
                    let mut node_items = Vec::new();
                    for (raw_name, kind) in rows {
                        if crate::parser::is_group_type(&kind) {
                            continue;
                        }
                        let ty = diagnostics::normalize_protocol(&kind);
                        *counts.entry(ty.to_owned()).or_insert(0i64) += 1;
                        node_items.push(json!({
                            "name": diagnostics::clean_node_name(&raw_name),
                            "protocol": ty,
                            "source_id": id,
                        }));
                    }
                    let protocol_items: Vec<Value> = counts
                        .into_iter()
                        .map(|(ty, count)| json!({"protocol": ty, "count": count}))
                        .collect();
                    let raw_cursor = string(&args, "cursor")?;
                    let explicit_nodes_cursor = string(&args, "nodes_cursor")?;
                    let (proto_cursor, nodes_cursor) = if let Some(nc) = explicit_nodes_cursor {
                        (raw_cursor, Some(nc))
                    } else if let Some(c) = raw_cursor
                        && c.starts_with("n.")
                    {
                        (None, Some(c))
                    } else {
                        (raw_cursor, None)
                    };
                    let mut out = page_with_cursor(
                        &args,
                        g.identity(),
                        tool,
                        protocol_items,
                        proto_cursor,
                        "",
                    )?;
                    let nodes_total = node_items.len();
                    let nodes_page = page_with_cursor(
                        &args,
                        g.identity(),
                        "source_inspect:nodes",
                        node_items,
                        nodes_cursor,
                        "n.",
                    )?;
                    out["nodes"] = nodes_page["items"].clone();
                    out["nodes_total"] = json!(nodes_total);
                    out["nodes_next_cursor"] = nodes_page["next_cursor"].clone();
                    out["last_success"] = json!(s.last_success);
                    Ok(out)
                }
                _ => Ok(s.view()),
            }
        }
        "publication_list" => {
            validate(&args, &["cursor", "limit"])?;
            paged(
                profiles(&mut tx, g)
                    .await?
                    .iter()
                    .map(|(p, r)| pub_view(p, *r, g))
                    .collect(),
            )
        }
        "publication_inspect" => {
            validate(
                &args,
                &[
                    "publication_id",
                    "scenario",
                    "section",
                    "redact_secrets",
                    "cursor",
                    "limit",
                ],
            )?;
            let id = string(&args, "publication_id")?.ok_or_else(invalid)?;
            g.publication(id)?;
            let (p, rev) = profiles(&mut tx, g)
                .await?
                .into_iter()
                .find(|(p, _)| p.id == id)
                .ok_or_else(denied)?;
            let scenario = string(&args, "scenario")?;
            if scenario.is_some_and(|v| v.len() > 128) {
                return Err(invalid());
            }
            let redact_secrets = match args.get("redact_secrets") {
                None => true,
                Some(v) => v.as_bool().ok_or_else(invalid)?,
            };
            let section = choice(
                &args,
                "section",
                &[
                    "summary", "sources", "filters", "script", "template", "groups", "rules",
                ],
                "summary",
            )?;
            let mut result = match section {
                "sources" => paged(
                    p.subscription_ids
                        .iter()
                        .filter(|id| g.source(id).is_ok())
                        .map(|id| json!({"id":id}))
                        .collect(),
                )?,
                "filters" => paged(
                    p.filters()
                        .iter()
                        .enumerate()
                        .map(|(index, f)| {
                            json!({
                                "id": index,
                                "index": index,
                                "enabled": f.enabled,
                                "mode": if f.mode == "include" { "include" } else { "exclude" },
                                "pattern": f.pattern,
                                "ignore_case": f.ignore_case,
                            })
                        })
                        .collect(),
                )?,
                "script" => {
                    let inspected = diagnostics::inspect_script(&p.script, redact_secrets);
                    let mut v = pub_view(&p, rev, g);
                    v["script"] = json!(inspected.script);
                    v["script_fingerprint"] = json!(sign(&p.script));
                    v["redacted"] = json!(inspected.redacted);
                    v["credential_warnings"] = json!(inspected.credential_warnings);
                    return Ok(v);
                }
                _ => {
                    let mut v = pub_view(&p, rev, g);
                    v["script_fingerprint"] = json!(sign(&p.script));
                    v
                }
            };
            if !matches!(section, "template" | "groups" | "rules") && scenario.is_none() {
                return Ok(result);
            }
            let raw: String = sqlx::query_scalar(
                "SELECT data FROM records WHERE kind='settings' AND id='global'",
            )
            .fetch_one(&mut *tx)
            .await?;
            let settings: Settings = serde_json::from_str(&raw)?;
            if matches!(section, "template" | "groups" | "rules") {
                result["configured"] = template_projection(&effective(&p, &settings.template));
            }
            result["evidence"] = json!("configuration_only");
            result["final_script_output_verified"] = json!(false);
            if section == "template" && scenario.is_none() {
                return Ok(result);
            }
            if p.subscription_ids.iter().any(|id| g.source(id).is_err()) {
                result["evidence"] = json!("authorization_limited");
                return Ok(result);
            }
            let _renderer = super::renderer()?;
            let _permit = app
                .jobs
                .clone()
                .try_acquire_owned()
                .map_err(|_| super::busy())?;
            let inputs = load_inputs(&mut tx, &p, &settings).await?;
            let library = crate::service::LegacyLibrary::capture(&raw)?;
            tx.commit().await?;
            let source_ids = p.subscription_ids.clone();
            let traffic_known = inputs.iter().all(|s| s.traffic.is_some());
            let raw: usize = inputs.iter().map(|s| s.nodes.len()).sum();
            let rendered = crate::service::render(
                p,
                settings,
                scenario.unwrap_or("default").to_owned(),
                inputs,
                &library,
            )
            .await
            .map_err(|e| {
                Error::new(
                    e.0,
                    e.1,
                    "当前场景的配置无法生成，请在管理端检查脚本和配置".into(),
                )
            })?;
            // A revoked connection must not receive render results accumulated
            // while Boa was running.
            let mut tx = app.db.begin().await?;
            g.check(&mut tx).await?;
            result["evidence"] = json!("cached_generation");
            result["final_script_output_verified"] = json!(true);
            result["counts"] = json!({"raw":raw,"filtered":rendered.nodes_count,
                "final":rendered.output["proxies"].as_array().map(Vec::len),
                "groups":rendered.output["proxy-groups"].as_array().map(Vec::len),
                "rules":rendered.output["rules"].as_array().map(Vec::len),
                "traffic_known":traffic_known});
            if section == "groups" {
                let analysis = diagnostics::analyze_output(&rendered.output, &source_ids);
                let group_items: Vec<Value> = analysis
                    .groups
                    .iter()
                    .map(|g| serde_json::to_value(g).unwrap_or_default())
                    .collect();
                let group_page = paged(group_items)?;
                result["items"] = group_page["items"].clone();
                result["next_cursor"] = group_page["next_cursor"].clone();
                result["diagnostics"] = analysis.diagnostics_json();
                result["warnings"] = json!(analysis.warnings);
            } else if section == "rules" {
                let (rule_items, summary) =
                    diagnostics::extract_rules(&rendered.output, &source_ids);
                let rule_page = paged(rule_items)?;
                result["items"] = rule_page["items"].clone();
                result["next_cursor"] = rule_page["next_cursor"].clone();
                result["summary"] = summary;
            }
            Ok(result)
        }
        "template_impact" => {
            validate(&args, &["candidate", "cursor", "limit"])?;
            let raw: String = sqlx::query_scalar(
                "SELECT data FROM records WHERE kind='settings' AND id='global'",
            )
            .fetch_one(&mut *tx)
            .await?;
            let s: Settings = serde_json::from_str(&raw)?;
            let next = args
                .get("candidate")
                .map(|v| candidate(v, &s.template))
                .transpose()?;
            paged(
                profiles(&mut tx, g)
                    .await?
                    .iter()
                    .map(|(p, r)| {
                        let before = effective(p, &s.template);
                        let mut v = pub_view(p, *r, g);
                        v["before"] = template_projection(&before);
                        if let Some(after) = &next {
                            let after = effective(p, after);
                            v["configured_changed"] = json!(before != after);
                            v["after"] = template_projection(&after);
                        }
                        v["final_script_output_verified"] = json!(false);
                        v
                    })
                    .collect(),
            )
        }
        _ => Err(invalid()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cursor_bound_to_scope_filters_and_projection_but_not_page_size() {
        let who = ("grant", 1, 1);
        let items = vec![json!({"id":"a"}), json!({"id":"b"}), json!({"id":"c"})];
        let p = page(
            &json!({"limit":1,"state":"healthy"}),
            who,
            "source_list",
            items.clone(),
        )
        .unwrap();
        let next = json!({"limit":2,"state":"healthy","cursor":p["next_cursor"]});
        assert_eq!(
            page(&next, who, "source_list", items.clone()).unwrap()["items"],
            json!([{"id":"b"},{"id":"c"}])
        );
        assert!(page(&next, ("grant", 2, 1), "source_list", items.clone()).is_err());
        assert!(page(&next, who, "source_list", items[1..].to_vec()).is_err());
        let mut next = next;
        next["state"] = json!("all");
        assert!(page(&next, who, "source_list", items).is_err());
    }
    #[test]
    fn candidate_is_typed_and_projection_excludes_credentials() {
        let base = json!({"mode":"rule","proxies":[{"password":"secret"}],"listeners":[{"proxy":"private"}],"rules":["private"]});
        let after = candidate(&json!({"mode":"direct","ipv6":true}), &base).unwrap();
        assert_eq!(after["mode"], "direct");
        let projected = template_projection(&after).to_string();
        assert!(!projected.contains("private") && !projected.contains("secret"));
        assert!(candidate(&json!({"proxies":[]}), &base).is_err());
        assert!(candidate(&json!({"mode":"unsafe"}), &base).is_err());
        assert!(validate(&json!({"unknown":true}), &["cursor"]).is_err());
    }
}
