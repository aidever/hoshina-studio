use super::{access::Grant, overlay::field, *};
use crate::{
    App, db, fetcher,
    models::{Profile, Settings},
    service,
};
use axum::{
    Json,
    extract::{Path, State},
};
use serde_json::{Value, json};
use sqlx::{Row, SqliteConnection};

type Conn = SqliteConnection;
fn number(a: &Value, k: &str) -> Result<i64> {
    a[k].as_i64().filter(|n| *n > 0).ok_or_else(invalid)
}
fn conflict() -> Error {
    Error::new(
        axum::http::StatusCode::CONFLICT,
        "REVISION_CONFLICT",
        "配置已变化，请重新读取版本".into(),
    )
}
pub fn default_publication(g: &Grant) -> Option<String> {
    match std::env::var("STUDIO_DEFAULT_PUBLICATION")
        .ok()
        .filter(|s| !s.is_empty())
    {
        Some(id) => g.publication(&id).ok().map(|_| id),
        None if g.publication_ids.len() == 1 => Some(g.publication_ids[0].clone()),
        None => None,
    }
}
pub fn aliases() -> Value {
    std::env::var("STUDIO_ALIASES")
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .filter(Value::is_object)
        .unwrap_or(json!({}))
}
async fn head(tx: &mut Conn, id: &str) -> Result<i64> {
    sqlx::query_scalar("SELECT max(revision) FROM profile_history WHERE profile_id=?")
        .bind(id)
        .fetch_one(tx)
        .await
        .map_err(Into::into)
}
pub async fn restore_profile(tx: &mut Conn, id: &str, r: i64) -> Result<Profile> {
    let (p, _, _) = load(tx, id, r).await?;
    if p.id != id || p.pinned.is_none() {
        return Err(Error::bad("DEPENDENCIES_MISSING", "历史共享依赖缺失"));
    }
    let changed:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM version_sources v JOIN source_bindings b USING(id) WHERE v.revision=? AND b.generation<>v.generation)").bind(r).fetch_one(tx).await?;
    if changed {
        return Err(Error::bad(
            "SOURCE_CHANGED",
            "来源地址或导入方式已变更，无法安全恢复",
        ));
    }
    Ok(p)
}
async fn load(tx: &mut Conn, id: &str, r: i64) -> Result<(Profile, Value, Value)> {
    let row=sqlx::query("SELECT data,dependencies,generated,validation FROM profile_history JOIN version_info USING(revision) WHERE profile_id=? AND revision=?").bind(id).bind(r).fetch_optional(tx).await?.ok_or_else(denied)?;
    let mut p: Profile = serde_json::from_str(row.try_get("data")?)?;
    p.pinned = row
        .try_get::<Option<&str>, _>("dependencies")?
        .map(serde_json::from_str)
        .transpose()?;
    let generated = serde_json::from_str(
        row.try_get::<Option<&str>, _>("generated")?
            .unwrap_or("null"),
    )?;
    let report = serde_json::from_str(
        row.try_get::<Option<&str>, _>("validation")?
            .unwrap_or("null"),
    )?;
    Ok((p, generated, report))
}
fn authorize(g: Option<&Grant>, p: &Profile) -> Result<()> {
    if let Some(g) = g {
        g.publication(&p.id)?;
        for s in &p.subscription_ids {
            g.source(s)?
        }
    }
    Ok(())
}
pub async fn history(tx: &mut Conn, id: &str, a: &Value) -> Result<Value> {
    let limit = a
        .get("limit")
        .map(|_| number(a, "limit"))
        .transpose()?
        .unwrap_or(20)
        .min(50);
    let before = if !a["cursor"].is_null() {
        field(a, "cursor")?.parse().map_err(|_| invalid())?
    } else {
        a["before"].as_i64().unwrap_or(i64::MAX)
    };
    let current = head(tx, id).await?;
    for key in ["since", "until"] {
        if let Some(v) = a.get(key) {
            let valid: bool = sqlx::query_scalar("SELECT julianday(?) IS NOT NULL")
                .bind(v.as_str().ok_or_else(invalid)?)
                .fetch_one(&mut *tx)
                .await?;
            if !valid {
                return Err(invalid());
            }
        }
    }
    let since = a["since"].as_str();
    let until = a["until"].as_str();
    let rows=sqlx::query(
        "SELECT revision, EXISTS(SELECT 1 FROM version_artifacts a
             WHERE a.revision=profile_history.revision AND sealed_yaml IS NOT NULL) archived,
             saved_at,previous_revision,origin,actor,message,json_extract(data,'$.name') AS name
          FROM profile_history JOIN version_info USING(revision)
          WHERE profile_id=? AND revision<?
            AND instr(lower(message||' '||actor||' '||coalesce(json_extract(data,'$.name'),'')),lower(?))>0
            AND (? IS NULL OR julianday(saved_at)>=julianday(?))
            AND (? IS NULL OR julianday(saved_at)<=julianday(?))
          ORDER BY revision DESC LIMIT ?")
        .bind(id).bind(before).bind(a["keyword"].as_str().unwrap_or(""))
        .bind(since).bind(since).bind(until).bind(until).bind(limit+1)
        .fetch_all(tx).await?;
    let more = rows.len() > limit as usize;
    let mut items = vec![];
    for row in rows.into_iter().take(limit as usize) {
        let r: i64 = row.try_get("revision")?;
        let s = |k: &str| row.get::<String, _>(k);
        items.push(json!({"revision":r,"archived":row.get::<bool,_>("archived"),"previous_revision":row.try_get::<Option<i64>,_>("previous_revision")?,"saved_at":s("saved_at"),"source":s("origin"),"actor":s("actor"),"message":s("message"),"name":query::safe_label(&s("name"),id),"current":current==r}));
    }
    Ok(
        json!({"items":items,"current_revision":current,"next_cursor":more.then(||items.last().unwrap()["revision"].to_string())}),
    )
}
fn redact(v: &mut Value) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                let key = k.to_lowercase();
                if [
                    "secret",
                    "token",
                    "url",
                    "password",
                    "uuid",
                    "key",
                    "auth",
                    "credential",
                    "proxies",
                    "headers",
                    "certificate",
                    "server",
                ]
                .iter()
                .any(|w| key.contains(w))
                {
                    *x = json!("***")
                } else {
                    redact(x)
                }
            }
        }
        Value::Array(a) => {
            for x in a {
                redact(x)
            }
        }
        Value::String(s) if s.contains("://") || s.contains("cs_mcp_") => *s = "***".into(),
        _ => {}
    }
}
async fn view(tx: &mut Conn, g: Option<&Grant>, id: &str, r: i64) -> Result<Value> {
    let (p, mut generated, report) = load(tx, id, r).await?;
    authorize(g, &p)?;
    let mut template = json!({"mode":p.template_mode,"local":p.yaml_config,"shared":p.pinned.as_ref().map(|d|&d["template"])});
    if matches!(p.template_mode, crate::models::TemplateMode::Independent) {
        template["shared"] = Value::Null;
    }
    let mut overrides = json!(p.overrides);
    if generated.is_object()
        && let Some(groups) = generated["groups"].as_array_mut()
    {
        for group in groups {
            redact(&mut group["proxies"]);
            redact(&mut group["name"]);
        }
    }
    if generated.is_object() {
        redact(&mut generated["rules"])
    }
    redact(&mut template);
    redact(&mut overrides);
    Ok(
        json!({"summary":{"revision":r,"name":query::safe_label(&p.name,id),"validation":report,"dependencies_captured":p.pinned.is_some(),"generated_available":!generated.is_null()},
 "groups":generated["groups"],"rules":generated["rules"],"sources":p.subscription_ids,"script":diagnostics::inspect_script(&p.script,true).script,"filters":p.filters(),"template":template,"overrides":overrides}),
    )
}
fn diff(a: &Value, b: &Value, detail: bool) -> Value {
    let mut d = json!({});
    if detail && a["script"] != b["script"] {
        let lines = |v: &Value| {
            v["script"]
                .as_str()
                .unwrap_or("")
                .lines()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        let (old, new) = (lines(a), lines(b));
        let start = old.iter().zip(&new).take_while(|(l, r)| l == r).count();
        let end = old[start..]
            .iter()
            .rev()
            .zip(new[start..].iter().rev())
            .take_while(|(l, r)| l == r)
            .count();
        d["script"] = json!({"line":start+1,"removed":old[start..old.len()-end],"added":new[start..new.len()-end]});
    }
    if a["summary"]["name"] != b["summary"]["name"] {
        d["name"] = json!([a["summary"]["name"], b["summary"]["name"]])
    }
    if a["summary"]["validation"]["dependency_version"]
        != b["summary"]["validation"]["dependency_version"]
    {
        d["dependencies"] = json!(true)
    }
    for k in [
        "script",
        "sources",
        "template",
        "filters",
        "overrides",
        "groups",
        "rules",
    ] {
        if a[k] == b[k] || (detail && k == "script") {
            continue;
        }
        d[k] = if detail {
            json!({"before":a[k],"after":b[k]})
        } else {
            json!(true)
        };
        if matches!(k, "groups" | "rules") && !a[k].is_null() && !b[k].is_null() {
            // Match a rule by predicate, not by its destination. Number
            // repeated predicates so duplicate entries do not disappear.
            let index = |v: &Value| {
                let mut map = std::collections::BTreeMap::new();
                let mut counts = std::collections::HashMap::new();
                for (i, x) in v[k].as_array().into_iter().flatten().enumerate() {
                    let label = if k == "groups" {
                        x["name"].as_str().unwrap_or("")
                    } else {
                        overlay::predicate(x.as_str().unwrap_or(""))
                    };
                    let n = counts.entry(label.to_owned()).or_insert(0usize);
                    map.insert((label.to_owned(), *n), (i, x.clone()));
                    *n += 1;
                }
                map
            };
            let (l, r) = (index(a), index(b));
            let mut added = vec![];
            let mut removed = vec![];
            let mut modified = vec![];
            let mut moved = vec![];
            for (key, (i, x)) in &l {
                if let Some((j, y)) = r.get(key) {
                    if x != y {
                        modified.push(if detail {
                            {
                              let mut change=json!({"name":key.0,"before":x,"after":y});
                              if k=="groups"{
                                let members=|g:&Value|g["proxies"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect::<std::collections::BTreeSet<_>>();
                                let(old,new)=(members(x),members(y));
                                change["members"]=json!({"added":new.difference(&old).collect::<Vec<_>>(),"removed":old.difference(&new).collect::<Vec<_>>()});
                              }
                              change
                            }
                        } else {
                            json!(key.0)
                        })
                    }
                    if i != j {
                        moved.push(json!({"name":key.0,"from":i,"to":j}))
                    }
                } else {
                    removed.push(if k == "groups" {
                        json!(key.0)
                    } else {
                        x.clone()
                    })
                }
            }
            for (key, (_, value)) in &r {
                if !l.contains_key(key) {
                    added.push(if k == "groups" {
                        json!(key.0)
                    } else {
                        value.clone()
                    })
                }
            }
            d[k] = json!({"added":added,"removed":removed,"modified":modified,"moved":if detail{json!(moved)}else{json!(moved.len())}});
        }
    }
    json!({"changes":d,"generated_comparable":a["summary"]["generated_available"]==true&&b["summary"]["generated_available"]==true})
}
pub async fn inspect(tx: &mut Conn, g: Option<&Grant>, id: &str, a: &Value) -> Result<Value> {
    if a.get("from_revision").is_some() {
        let x = view(tx, g, id, number(a, "from_revision")?).await?;
        let y = view(tx, g, id, number(a, "to_revision")?).await?;
        let mut result = diff(&x, &y, a["mode"] == "detailed");
        result["from_revision"] = a["from_revision"].clone();
        result["to_revision"] = a["to_revision"].clone();
        return Ok(result);
    }
    let r = number(a, "revision")?;
    let mut v = view(tx, g, id, r).await?;
    // A previous revision can reference a source outside today's grant.
    // Never disclose its group names through a precomputed delta.
    let previous: Option<i64> =
        sqlx::query_scalar("SELECT previous_revision FROM version_info WHERE revision=?")
            .bind(r)
            .fetch_one(&mut *tx)
            .await?;
    v["summary"]["previous_revision"] = json!(previous);
    let visible = if let (Some(g), Some(prev)) = (g, previous) {
        let ids:Vec<String>=sqlx::query_scalar("SELECT value FROM profile_history,json_each(data,'$.subscription_ids') WHERE revision=?").bind(prev).fetch_all(&mut *tx).await?;
        ids.iter().all(|id| g.source(id).is_ok())
    } else {
        true
    };
    if visible
        && let Some(delta) =
            sqlx::query_scalar::<_, String>("SELECT delta FROM version_artifacts WHERE revision=?")
                .bind(r)
                .fetch_optional(tx)
                .await?
    {
        v["summary"]["diff"] = serde_json::from_str(&delta)?;
    }
    let k = a["section"].as_str().unwrap_or("summary");
    if k == "full" {
        return Ok(v);
    }
    Ok(json!({"revision":a["revision"],"section":k,"data":v.get(k).ok_or_else(invalid)?}))
}
pub async fn web(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(a): Json<Value>,
) -> Result<Json<Value>> {
    let mut tx = app.db.begin().await?;
    Ok(Json(
        if a.get("revision").is_some() || a.get("from_revision").is_some() {
            inspect(&mut tx, None, &id, &a).await?
        } else {
            history(&mut tx, &id, &a).await?
        },
    ))
}

async fn generate(tx: &mut Conn, p: &Profile) -> Result<(Value, Value)> {
    let raw: String =
        sqlx::query_scalar("SELECT data FROM records WHERE kind='settings' AND id='global'")
            .fetch_one(&mut *tx)
            .await?;
    let settings: Settings = serde_json::from_str(&raw)?;
    let mut sources = vec![];
    let mut versions = json!({});
    let mut total = 0;
    for id in &p.subscription_ids {
        let row=sqlx::query("SELECT c.data,coalesce(json_extract(r.data,'$.keep_proxy_groups'),0) AS keep FROM records r JOIN source_cache c ON c.url=json_extract(r.data,'$.url') WHERE r.kind='subscription' AND r.id=? AND c.generation=(SELECT generation FROM source_cache_state WHERE id=1) AND c.network_key=?")
 .bind(id).bind(fetcher::network_key(&settings)?).fetch_optional(&mut *tx).await?.ok_or_else(||Error::bad("CACHE_MISSING","请刷新来源缓存"))?;
        let data: &str = row.try_get("data")?;
        total += data.len();
        if total > 64 * 1024 * 1024 {
            return Err(Error::bad("PREVIEW_LIMIT", "缓存过大"));
        }
        let mut s: fetcher::Source = serde_json::from_str(data)?;
        s.keep_proxy_groups = row.try_get("keep")?;
        versions[id] = json!(hash(data));
        sources.push(s)
    }
    let out = service::render(
        p.clone(),
        settings,
        "default".into(),
        sources,
        &service::LegacyLibrary::capture(&raw)?,
    )
    .await?
    .output;
    let warnings = overlay::validate(&out)?;
    Ok((
        out,
        json!({"method":"static+JS","passed":true,"warnings":warnings,"source_versions":versions}),
    ))
}
// Cache updates are not configuration edits. Validate overlay consumers
// against the candidate cache before replacing the last successful snapshot.
// A cold cache can only be checked once its final missing source arrives.
pub(crate) async fn check_refresh(tx: &mut Conn, url: &str) -> Result<()> {
    let affected: Vec<String> = sqlx::query_scalar(
        "SELECT p.data FROM records p WHERE p.kind='profile'
  AND json_array_length(p.data,'$.overrides')>0 AND EXISTS(
   SELECT 1 FROM json_each(p.data,'$.subscription_ids') j
   JOIN records s ON s.kind='subscription' AND s.id=j.value
   WHERE json_extract(s.data,'$.url')=?)",
    )
    .bind(url)
    .fetch_all(&mut *tx)
    .await?;
    for raw in affected {
        let p: Profile = serde_json::from_str(&raw)?;
        match generate(tx, &p).await {
            Ok((out, _)) => {
                crate::vpn::check_publication(&out).await?;
            }
            Err(e) if e.1 == "CACHE_MISSING" => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
pub async fn save(
    tx: &mut Conn,
    p: &Profile,
    create: bool,
    g: Option<&Grant>,
    msg: &str,
) -> Result<Value> {
    db::put_in(tx, "profile", &p.id, p, create).await?;
    capture(tx, p, g, msg).await
}
pub async fn marker(tx: &mut Conn) -> Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT coalesce(max(revision),0) FROM profile_history")
            .fetch_one(tx)
            .await?,
    )
}
pub async fn shared(tx: &mut Conn, after: i64, g: Option<&Grant>, msg: &str) -> Result<()> {
    let rows: Vec<String> = sqlx::query_scalar("SELECT data FROM profile_history WHERE revision>?")
        .bind(after)
        .fetch_all(&mut *tx)
        .await?;
    for row in rows {
        let p: Profile = serde_json::from_str(&row)?;
        authorize(g, &p)?;
        capture(tx, &p, g, msg).await?;
    }
    Ok(())
}
async fn capture(tx: &mut Conn, p: &Profile, g: Option<&Grant>, msg: &str) -> Result<Value> {
    // Every writer, including the editor and recovery endpoints, shares the
    // same publication barrier. Errors abort the caller's SQLite transaction.
    let (out, mut report) = generate(tx, p).await?;
    report["mihomo_checked"] = json!(crate::vpn::check_publication(&out).await?);
    let rev = head(tx, &p.id).await?;
    let deps: String = sqlx::query_scalar("SELECT dependencies FROM version_info WHERE revision=?")
        .bind(rev)
        .fetch_one(&mut *tx)
        .await?;
    let mut deps: Value = serde_json::from_str(&deps)?;
    if deps["script_tools"].is_null() {
        deps["script_tools"] = json!(crate::script_compat::defaults())
    }
    report["dependency_version"] = json!(hash(deps.to_string()));
    let sealed = artifact::seal(&p.id, rev, &out)?;
    let mut groups = out["proxy-groups"].as_array().cloned().unwrap_or_default();
    for group in &mut groups {
        if let Some(fields) = group.as_object_mut() {
            fields.retain(|key, _| {
                matches!(
                    key.as_str(),
                    "name"
                        | "type"
                        | "proxies"
                        | "use"
                        | "interval"
                        | "tolerance"
                        | "hidden"
                        | "lazy"
                        | "strategy"
                        | "disable-udp"
                        | "include-all"
                        | "filter"
                        | "exclude-filter"
                        | "dialer-proxy"
                )
            });
        }
    }
    let generated = json!({"groups":groups,"rules":out["rules"],"digest":hash(out.to_string())});
    sqlx::query("UPDATE version_info SET origin=?,actor=?,message=?,generated=?,validation=?,dependencies=? WHERE revision=?")
 .bind(if g.is_some(){"MCP"}else{"Web"}).bind(g.map(|g|g.name.clone()).unwrap_or_else(||std::env::var("ADMIN_USERNAME").ok().filter(|s|!s.is_empty()).unwrap_or("Web".into()))).bind(msg).bind(generated.to_string()).bind(report.to_string()).bind(deps.to_string()).bind(rev).execute(&mut *tx).await?;
    let prev: Option<i64> =
        sqlx::query_scalar("SELECT previous_revision FROM version_info WHERE revision=?")
            .bind(rev)
            .fetch_one(&mut *tx)
            .await?;
    let delta = if let Some(old) = prev {
        let a = view(tx, None, &p.id, old).await?;
        let b = view(tx, None, &p.id, rev).await?;
        diff(&a, &b, false)
    } else {
        json!({"created":true})
    };
    sqlx::query("INSERT INTO version_artifacts VALUES(?,?,?)")
        .bind(rev)
        .bind(delta.to_string())
        .bind(sealed)
        .execute(tx)
        .await?;
    Ok(report)
}
fn edit(p: &mut Profile, v: Value) -> Result<()> {
    let e: plan::Edit = serde_json::from_value(v).map_err(|_| invalid())?;
    match plan::edit_profile(p, &e) {
        Ok(_) => Ok(()),
        Err(e) if e.1 == "NO_CHANGE" => Ok(()),
        Err(e) => Err(e),
    }
}
fn patch(p: &mut Profile, a: &Value) -> Result<()> {
    let ops = a["operations"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= 100)
        .ok_or_else(invalid)?;
    let aliases = aliases();
    for mut o in ops.clone() {
        let k = field(&o, "op")?.to_owned();
        match k.as_str() {
            "source_add" | "source_remove" => {
                let id = field(&o, "source_id")?.to_string();
                if k == "source_remove" {
                    p.subscription_ids.retain(|x| x != &id)
                } else if !p.subscription_ids.contains(&id) {
                    p.subscription_ids.push(id)
                }
            }
            "filter_update" => {
                if !o["filters"].is_array() {
                    return Err(invalid());
                }
                edit(p, json!({"publication_id":p.id,"filters":o["filters"]}))?
            }
            "script_patch" => {
                let from = field(&o, "find")?;
                let to = o["replace"].as_str().ok_or_else(invalid)?;
                if p.script.matches(from).count() != 1 || to.len() > 131072 {
                    return Err(invalid());
                }
                p.script = p.script.replacen(from, to, 1);
                if p.script.len() > 131072 {
                    return Err(invalid());
                }
            }
            _ => {
                for key in ["group", "member", "after", "before"] {
                    if let Some(alias) = o[key].as_str().and_then(|s| aliases.get(s)) {
                        o[key] = alias.clone()
                    }
                }
                p.overrides.push(o)
            }
        }
    }
    if !(1..=32).contains(&p.subscription_ids.len()) || p.overrides.len() > 2048 {
        return Err(invalid());
    }
    Ok(())
}

// Follow only forced choices. Without a running client's selection or
// latency data it would be misleading to select one of several candidates.
fn route(out: &Value, target: &str) -> (Vec<String>, bool) {
    let mut path = vec![target.to_owned()];
    let groups = out["proxy-groups"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    for _ in 0..groups.len() {
        let Some(group) = groups.iter().find(|g| g["name"] == *path.last().unwrap()) else {
            return (path, false);
        };
        if group["use"].as_array().is_some_and(|v| !v.is_empty())
            || [
                "include-all",
                "include-all-proxies",
                "include-all-providers",
            ]
            .iter()
            .any(|k| group[*k] == true)
        {
            return (path, true);
        }
        let Some(next) = group["proxies"]
            .as_array()
            .filter(|m| m.len() == 1)
            .and_then(|m| m[0].as_str())
        else {
            return (path, true);
        };
        path.push(next.to_owned())
    }
    (path, false)
}
fn simulate(out: &Value, a: &Value) -> Result<Value> {
    let mut results = vec![];
    for t in a["tests"]
        .as_array()
        .filter(|v| v.len() <= 100)
        .ok_or_else(invalid)?
    {
        if !t["domain"].is_string() && !t["ip"].is_string() {
            return Err(invalid());
        }
        if t.get("network").is_some()
            && !matches!(field(t, "network")?.to_lowercase().as_str(), "tcp" | "udp")
        {
            return Err(invalid());
        }
        if t.get("ip").is_some() && field(t, "ip")?.parse::<std::net::IpAddr>().is_err() {
            return Err(invalid());
        }
        let mut hits = vec![];
        let mut uncertain = false;
        for (i, r) in out["rules"].as_array().into_iter().flatten().enumerate() {
            let parts = r
                .as_str()
                .ok_or_else(invalid)?
                .split(',')
                .map(str::trim)
                .collect::<Vec<_>>();
            let s = parts[1];
            if hits.is_empty()
                && ((parts[0] == "NETWORK" && t["network"].is_null())
                    || (parts[0].starts_with("IP-") && t["ip"].is_null()))
            {
                uncertain = true
            }
            let domain = t["domain"].as_str().unwrap_or("");
            let hit = match parts[0] {
                "DOMAIN" => s.eq_ignore_ascii_case(domain),
                "DOMAIN-SUFFIX" => {
                    domain.eq_ignore_ascii_case(s)
                        || domain
                            .to_ascii_lowercase()
                            .ends_with(&format!(".{}", s.to_ascii_lowercase()))
                }
                "DOMAIN-KEYWORD" => domain
                    .to_ascii_lowercase()
                    .contains(&s.to_ascii_lowercase()),
                "NETWORK" => t["network"]
                    .as_str()
                    .is_some_and(|n| s.eq_ignore_ascii_case(n)),
                "IP-CIDR" | "IP-CIDR6" => s.split_once('/').is_some_and(|(addr, n)| {
                    use std::net::IpAddr;
                    match (
                        addr.parse::<IpAddr>(),
                        t["ip"].as_str().unwrap_or("").parse::<IpAddr>(),
                        n.parse::<u32>(),
                    ) {
                        (Ok(IpAddr::V4(x)), Ok(IpAddr::V4(y)), Ok(n)) => {
                            (u32::from(x) ^ u32::from(y)).leading_zeros() >= n
                        }
                        (Ok(IpAddr::V6(x)), Ok(IpAddr::V6(y)), Ok(n)) => {
                            (u128::from(x) ^ u128::from(y)).leading_zeros() >= n
                        }
                        _ => false,
                    }
                }),
                "MATCH" => true,
                _ => {
                    if hits.is_empty() {
                        uncertain = true
                    }
                    false
                }
            };
            if hit {
                let target = if parts[0] == "MATCH" { s } else { parts[2] };
                let (path, dynamic) = route(out, target);
                hits.push(json!({"position":i+1,"rule":r,"group":target,"path":path,"dynamic_selection":dynamic}));
                if parts[0] == "MATCH" || hits.len() == 2 {
                    break;
                }
            }
        }
        results.push(json!({"hit":hits.first(),"uncertain":uncertain,"conflict":hits.get(1).is_some_and(|v|!v["rule"].as_str().unwrap_or("").starts_with("MATCH,")&&v["group"]!=hits[0]["group"])}));
    }
    Ok(
        json!({"method":"static","limitations":"仅域名、CIDR、NETWORK 和 MATCH，未解析 DNS、动态规则集或实际选点，未运行内核或联网","results":results}),
    )
}

pub async fn tool(app: &App, g: &Grant, name: &str, a: Value) -> Result<Value> {
    // Catalog, template, batch and VPN operations retain the existing
    // fingerprinted executor, request replay and atomic receipt handling.
    if name == "change_apply" && a["action"]["kind"] != "publication_update" {
        if a.get("expected_revision").is_some() || a.get("preview_token").is_some() {
            return Err(invalid());
        }
        let mut request = json!({"action":a["action"]});
        if let Some(key) = a.get("request_id") {
            request["request_id"] = key.clone()
        }
        let v = changes::tool(app, g, "change_request", request).await?;
        let ok = v["status"] == "succeeded";
        return Ok(
            json!({"success":ok,"status":if ok{json!("applied")}else{v["status"].clone()},"change_id":v["change_id"],"message":v["receipt"],"warnings":v["warnings"],"client_updated":false}),
        );
    }
    let read = matches!(
        name,
        "publication_version" | "publication_diff" | "publication_history" | "publication_simulate"
    );
    let restore = matches!(name, "publication_restore" | "publication_undo");
    if !(if read {
        g.allow_read
    } else if restore {
        g.allow_restore
    } else {
        g.allow_changes
    }) {
        return Err(denied());
    }
    let default = default_publication(g);
    let id = if name == "change_apply" {
        if a["action"]["kind"] != "publication_update" {
            return Err(invalid());
        }
        field(&a["action"]["edit"], "publication_id")?
    } else if a.get("publication_id").is_some() {
        field(&a, "publication_id")?
    } else {
        default.as_deref().ok_or_else(invalid)?
    };
    g.publication(id)?;
    let _guard = if read {
        None
    } else {
        Some(app.mutations.lock().await)
    };
    let mut tx = app.db.begin().await?;
    g.check(&mut tx).await?;
    let raw: String = sqlx::query_scalar("SELECT data FROM records WHERE kind='profile' AND id=?")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(denied)?;
    let mut p: Profile = serde_json::from_str(&raw)?;
    if p.id != id {
        return Err(denied());
    }
    authorize(Some(g), &p)?;
    let prev = head(&mut tx, id).await?;
    match name {
        "publication_history" => return history(&mut tx, id, &a).await,
        "publication_version" | "publication_diff" => {
            return inspect(&mut tx, Some(g), id, &a).await;
        }
        _ => {}
    }
    let _renderer = renderer()?;
    let _permit = app.jobs.try_acquire().map_err(|_| busy())?;
    if read {
        return simulate(&generate(&mut tx, &p).await?.0, &a);
    }
    let digest = hash(json!([name, id, a]).to_string());
    let request = if a.get("request_id").is_some() {
        Some(field(&a, "request_id")?)
    } else {
        None
    };
    if let Some(key) = request {
        if key.len() > 128 {
            return Err(invalid());
        }
        if let Some((d,response))=sqlx::query_as::<_,(String,String)>("SELECT digest,response FROM apply_receipts WHERE connection_id=? AND epoch=? AND request_id=?").bind(&g.id).bind(g.epoch).bind(key).fetch_optional(&mut *tx).await?{
 if d!=digest{return Err(Error::bad("IDEMPOTENCY_CONFLICT","请求标识冲突"))}
 return Ok(serde_json::from_str(&response)?)
 }
    }
    if a.get("expected_revision").is_some() && number(&a, "expected_revision")? != prev {
        return Err(conflict());
    }
    let before = p.clone();
    let mut message = if name == "publication_patch" {
        a["operations"]
            .as_array()
            .into_iter()
            .flatten()
            .take(5)
            .filter_map(|v| v["op"].as_str())
            .collect::<Vec<_>>()
            .join("、")
    } else {
        "更新订阅".to_owned()
    };
    if restore {
        let rev = if name == "publication_undo" {
            let n = if a.get("steps").is_some() {
                number(&a, "steps")?
            } else {
                1
            };
            sqlx::query_scalar("SELECT revision FROM profile_history WHERE profile_id=? ORDER BY revision DESC LIMIT 1 OFFSET ?").bind(id).bind(n).fetch_optional(&mut *tx).await?.ok_or_else(invalid)?
        } else {
            number(&a, "revision")?
        };
        if a["dry_run"] == true {
            if !g.allow_read {
                return Err(denied());
            }
            return inspect(
                &mut tx,
                Some(g),
                id,
                &json!({"from_revision":prev,"to_revision":rev,"mode":"detailed"}),
            )
            .await;
        }
        p = restore_profile(&mut tx, id, rev).await?;

        p.subscription_token = before.subscription_token.clone();
        p.created_at = before.created_at.clone();
        p.updated_at = before.updated_at.clone();
        message = format!("恢复版本 #{rev}");
    } else if name == "publication_patch" {
        patch(&mut p, &a)?
    } else {
        edit(&mut p, a["action"]["edit"].clone())?
    }
    authorize(Some(g), &p)?;
    let msg = a["message"].as_str().unwrap_or(&message);
    if msg.len() > 512 || msg.contains("://") || msg.contains("cs_mcp_") {
        return Err(invalid());
    }
    if p.overrides != before.overrides {
        let mut base = p.clone();
        base.overrides = before.overrides.clone();
        if !restore && let Ok((mut out, _)) = generate(&mut tx, &base).await {
            let original = out.clone();
            overlay::apply(&mut out, &p.overrides[before.overrides.len()..])?;
            if original == out {
                p.overrides = base.overrides
            }
        }
    }
    let changed = json!(before) != json!(p);
    let report = if changed {
        p.updated_at=sqlx::query_scalar("SELECT strftime('%Y-%m-%dT%H:%M:%fZ',max(julianday('now'),coalesce(julianday(?),0)+0.001/86400))").bind(&before.updated_at).fetch_one(&mut *tx).await?;
        save(&mut tx, &p, false, Some(g), msg).await?
    } else {
        generate(&mut tx, &p).await?.1
    };
    let rev = head(&mut tx, id).await?;
    let response = json!({"success":true,"status":if changed{"applied"}else{"unchanged"},"publication_id":id,"previous_revision":prev,"revision":rev,"message":msg,"validation_passed":true,"mihomo_checked":report["mihomo_checked"]==true,"warnings":report["warnings"],"rollback_available":changed,"client_updated":false});
    if let Some(key) = request {
        sqlx::query("INSERT INTO apply_receipts VALUES(?,?,?,?,?)")
            .bind(&g.id)
            .bind(g.epoch)
            .bind(key)
            .bind(digest)
            .bind(response.to_string())
            .execute(&mut *tx)
            .await?;
    }
    g.check(&mut tx).await?;
    tx.commit().await?;
    Ok(response)
}
