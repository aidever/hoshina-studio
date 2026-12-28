use crate::{
    App, db,
    error::{Error, Result},
    fetcher,
    models::*,
    service,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::Engine;
use serde::{Deserialize, Serialize};
fn id_valid(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 32
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(Error::bad(
            "INVALID_ID",
            "ID must be 1–32 ASCII letters, numbers, underscores or hyphens",
        ));
    }
    Ok(())
}
pub async fn settings(State(a): State<App>) -> Result<Json<Settings>> {
    Ok(Json(db::get(&a.db, "settings", "global").await?))
}
pub async fn save_settings(
    State(a): State<App>,
    Json(mut s): Json<Settings>,
) -> Result<Json<Settings>> {
    s.base_url = s.base_url.trim().trim_end_matches('/').to_string();
    if !s.base_url.is_empty() {
        let url = url::Url::parse(&s.base_url)
            .map_err(|_| Error::bad("INVALID_BASE_URL", "Base URL 必须是完整的 HTTP(S) 地址"))?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(Error::bad(
                "INVALID_BASE_URL",
                "Base URL 不能包含用户名、密码、查询参数或片段",
            ));
        }
    }
    if !s.template.is_object() {
        return Err(Error::bad("INVALID_SETTINGS", "Template must be an object"));
    }
    if let Some(url) = s
        .subscription_http_proxy
        .as_deref()
        .filter(|s| !s.is_empty())
    {
        fetcher::validate_url(url, true)?;
    }
    if s.subscription_proxy_enabled
        && s.subscription_http_proxy
            .as_deref()
            .is_none_or(|s| s.is_empty())
    {
        return Err(Error::bad(
            "INVALID_PROXY",
            "Enabled proxy requires an HTTP URL",
        ));
    }
    let _guard = a.mutations.lock().await;
    clean_template(&mut s.template);
    db::save_settings(&a.db, &s).await?;
    Ok(Json(s))
}
#[derive(serde::Serialize, Deserialize)]
pub struct ScriptToolsDocument {
    revision: String,
    script_tools: Vec<ScriptTool>,
    rule_lists: Vec<RuleList>,
    #[serde(default, skip_deserializing)]
    method_names: Vec<String>,
}
fn script_tools_revision(tools: &ScriptTools) -> Result<String> {
    let digest = ring::digest::digest(&ring::digest::SHA256, &serde_json::to_vec(tools)?);
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest.as_ref()))
}
fn script_tools_response(tools: ScriptTools) -> Result<Response> {
    let revision = script_tools_revision(&tools)?;
    let method_names = tools
        .script_tools
        .iter()
        .filter(|tool| crate::script_compat::method_code(&tool.code))
        .map(|tool| tool.name.clone())
        .collect();
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(ScriptToolsDocument {
            revision,
            script_tools: tools.script_tools,
            rule_lists: tools.rule_lists,
            method_names,
        }),
    )
        .into_response())
}
pub async fn script_tools(State(a): State<App>) -> Result<Response> {
    let raw = db::get(&a.db, "settings", "global").await?;
    script_tools_response(crate::script_compat::decode_settings(raw)?)
}
fn valid_library_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 100
}

fn valid_rule_line(rule: &str) -> bool {
    !rule.trim().is_empty() && !rule.contains(['\0', '\r', '\n'])
}

pub async fn save_script_tools(
    State(a): State<App>,
    Json(document): Json<ScriptToolsDocument>,
) -> Result<Response> {
    let _guard = a.mutations.lock().await;
    let mut tx = a.db.begin().await?;
    let raw: String =
        sqlx::query_scalar("SELECT data FROM records WHERE kind='settings' AND id='global'")
            .fetch_one(&mut *tx)
            .await?;
    let stored: serde_json::Value = serde_json::from_str(&raw)?;
    for (array, keys) in [
        ("script_tools", &["name", "description", "code"][..]),
        ("rule_lists", &["name", "rules"][..]),
    ] {
        if stored[array].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item.as_object()
                    .is_some_and(|fields| fields.keys().any(|name| !keys.contains(&name.as_str())))
            })
        }) {
            return Err(Error::new(
                StatusCode::CONFLICT,
                "SETTINGS_UNSUPPORTED_METADATA",
                "脚本工具含当前编辑器不支持的字段；未保存，原内容保持不变".into(),
            ));
        }
    }
    let current = crate::script_compat::decode_settings(stored)?;
    if document.revision != script_tools_revision(&current)? {
        return Err(Error::new(
            StatusCode::CONFLICT,
            "SETTINGS_STALE",
            "快捷代码或规则列表已被修改，请重新加载后再保存".into(),
        ));
    }
    let mut method_names = std::collections::HashSet::new();
    let original_functions: std::collections::HashSet<_> = current
        .script_tools
        .iter()
        .map(|tool| (tool.name.as_str(), tool.code.as_str()))
        .collect();
    for tool in &document.script_tools {
        if !valid_library_name(&tool.name) || !method_names.insert(tool.name.as_str()) {
            return Err(Error::bad(
                "INVALID_SCRIPT_TOOLS",
                "公共代码名称不得为空、重复或超过 100 字节",
            ));
        }
        if !original_functions.contains(&(tool.name.as_str(), tool.code.as_str()))
            && !crate::script_compat::method_code(&tool.code)
        {
            return Err(Error::bad(
                "SCRIPT_LIBRARY_ERROR",
                "新增或修改的公共代码必须是一个函数",
            ));
        }
    }
    let mut list_names = std::collections::HashSet::new();
    let old_lists: std::collections::HashSet<_> = current
        .rule_lists
        .iter()
        .map(|list| (list.name.as_str(), list.rules.as_slice()))
        .collect();
    for list in &document.rule_lists {
        let unchanged = old_lists.contains(&(list.name.as_str(), list.rules.as_slice()));
        if !valid_library_name(&list.name)
            || !list_names.insert(list.name.as_str())
            || (!unchanged && !list.rules.iter().all(|rule| valid_rule_line(rule)))
        {
            return Err(Error::bad(
                "INVALID_RULE_LIST",
                "规则列表名称必须唯一；每条规则须为非空单行文本",
            ));
        }
    }
    let marker = crate::operations::versions::marker(&mut tx).await?;
    sqlx::query(
        "UPDATE records SET data=json_set(data,'$.script_tools',json(?),'$.rule_lists',json(?))
         WHERE kind='settings' AND id='global'",
    )
    .bind(serde_json::to_string(&document.script_tools)?)
    .bind(serde_json::to_string(&document.rule_lists)?)
    .execute(&mut *tx)
    .await?;
    crate::operations::versions::shared(&mut tx, marker, None, "更新共享脚本或规则库").await?;
    tx.commit().await?;
    script_tools_response(ScriptTools {
        script_tools: document.script_tools,
        rule_lists: document.rule_lists,
    })
}

pub async fn subscriptions(State(a): State<App>) -> Result<Json<Vec<Subscription>>> {
    Ok(Json(db::list(&a.db, "subscription").await?))
}
pub async fn subscription_nodes(State(a): State<App>, Path(id): Path<String>) -> Result<Response> {
    let sub: Subscription = db::get(&a.db, "subscription", &id).await?;
    let source = fetcher::cached_source(&a.db, &sub.url).await?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "cached": source.is_some(),
            "nodes": source.map(|s| s.nodes).unwrap_or_default()
        })),
    )
        .into_response())
}
/// Original cached upstream document. Same optional Basic protection as the
/// existing web administration routes; nothing exposes this to MCP clients.
pub async fn subscription_raw(State(a): State<App>, Path(id): Path<String>) -> Result<Response> {
    let sub: Subscription = db::get(&a.db, "subscription", &id).await?;
    let raw = fetcher::cached_config(&a.db, &sub.url).await?;
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(serde_json::json!({"raw_config":raw})),
    )
        .into_response())
}

#[derive(Deserialize)]
pub struct SubscriptionBody {
    #[serde(default)]
    id: String,
    url: String,
    #[serde(default)]
    auto_update_hours: Option<u32>,
    #[serde(default)]
    keep_proxy_groups: Option<bool>,
}
async fn write_subscription(
    a: &App,
    b: SubscriptionBody,
    create: bool,
) -> Result<Json<Subscription>> {
    let _guard = a.mutations.lock().await;
    id_valid(&b.id)?;
    if create {
        crate::operations::trash::precheck(&a.db, "subscription", &b.id).await?;
    }
    if b.auto_update_hours.is_some_and(|hours| hours > 8760) {
        return Err(Error::bad(
            "INVALID_INTERVAL",
            "自动更新间隔须为 0–8760 小时",
        ));
    }
    let old: Option<Subscription> = if create {
        None
    } else {
        Some(db::get(&a.db, "subscription", &b.id).await?)
    };
    let auto_update_hours = b
        .auto_update_hours
        .or_else(|| old.as_ref().map(|sub| sub.auto_update_hours))
        .unwrap_or_default();
    // A metadata-only group toggle must not require the provider to be online.
    // Preserve older clients' behavior when the optional switch is omitted.
    if let (Some(sub), Some(keep)) = (&old, b.keep_proxy_groups)
        && sub.url == b.url
        && sub.auto_update_hours == auto_update_hours
        && sub.keep_proxy_groups != keep
    {
        let mut tx = a.db.begin().await?;
        let marker = crate::operations::versions::marker(&mut tx).await?;
        sqlx::query("UPDATE records SET data=json_set(data,'$.keep_proxy_groups',json(?)) WHERE kind='subscription' AND id=?")
            .bind(if keep { "true" } else { "false" })
            .bind(&b.id).execute(&mut *tx).await?;
        crate::operations::versions::shared(&mut tx, marker, None, "修改来源代理组导入").await?;
        tx.commit().await?;
        return Ok(Json(db::get(&a.db, "subscription", &b.id).await?));
    }
    let fence = crate::source_write::Fence::read(a, &b.url).await?;
    drop(_guard);
    let source = fetcher::fetch(&b.url, &fence.settings).await?;
    let _write = a.mutations.lock().await;
    let mut tx = a.db.begin().await?;
    fence.check(&mut tx, old.as_ref()).await?;
    let now: String = sqlx::query_scalar("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')")
        .fetch_one(&mut *tx)
        .await?;
    let display_name_override = old
        .as_ref()
        .and_then(|sub| sub.display_name_override.clone());
    let sub = Subscription {
        keep_proxy_groups: b
            .keep_proxy_groups
            .unwrap_or_else(|| old.as_ref().is_some_and(|s| s.keep_proxy_groups)),
        auto_update_hours,
        last_update_attempt: Some(now.clone()),
        last_error: None,
        id: b.id,
        url: b.url,
        name: display_name_override
            .clone()
            .unwrap_or_else(|| source.name.clone()),
        display_name_override,
        created_at: old.map(|s| s.created_at).unwrap_or(now.clone()),
        updated_at: now,
        status: "healthy".into(),
        traffic: source.traffic.clone(),
        nodes_count: source.nodes.len(),
    };
    let marker = crate::operations::versions::marker(&mut tx).await?;
    db::put_in(&mut tx, "subscription", &sub.id, &sub, create).await?;
    fetcher::store_current(&mut tx, &sub.url, &fence.settings, &source).await?;
    crate::operations::versions::shared(&mut tx, marker, None, "更新订阅来源").await?;
    tx.commit().await?;
    Ok(Json(sub))
}
pub const DEFAULT_PROFILE_ID: &str = "default";
const RULE_PRESETS_KIND: &str = "rule_presets";
const RULE_PRESETS_ID: &str = "default";
const INFO_NODE_FILTER_PATTERN: &str =
    "剩余流量|套餐到期|过期时间|官网|重置|到期|Traffic|Expire|Reset|距离下次";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct RulePresets {
    pub auto_speedtest: bool,
    pub filter_info_nodes: bool,
    pub region_groups: bool,
    pub ai_media_groups: bool,
    pub china_direct: bool,
    pub lan_direct: bool,
    pub ad_block: bool,
}

impl Default for RulePresets {
    fn default() -> Self {
        Self {
            auto_speedtest: true,
            filter_info_nodes: true,
            region_groups: true,
            ai_media_groups: true,
            china_direct: true,
            lan_direct: true,
            ad_block: false,
        }
    }
}

pub fn compose_rule_script(p: &RulePresets) -> String {
    let mut out = String::from(
        r#"function main(config) {
  var proxies = Array.isArray(config.proxies) ? config.proxies : [];
  var names = [];
  for (var i = 0; i < proxies.length; i++) {
    if (proxies[i] && proxies[i].name) names.push(proxies[i].name);
  }
  if (names.length === 0) return config;
  var groups = [];
  var mainChoices = [];
"#,
    );

    if p.auto_speedtest {
        out.push_str(
            r#"  mainChoices.push("⚡ 自动选择");
  var autoGroup = {
    name: "⚡ 自动选择",
    type: "url-test",
    url: "http://www.gstatic.com/generate_204",
    interval: 300,
    tolerance: 50,
    proxies: names
  };
"#,
        );
    }

    if p.region_groups {
        out.push_str(
            r#"  var regionSpecs = [
    { name: "🇭🇰 香港节点", re: /香港|HK|Hong\s*Kong/i },
    { name: "🇯🇵 日本节点", re: /日本|JP|Japan|Tokyo|Osaka/i },
    { name: "🇸🇬 新加坡节点", re: /新加坡|狮城|SG|Singapore/i },
    { name: "🇹🇼 台湾节点", re: /台湾|台灣|TW|Taiwan/i },
    { name: "🇺🇸 美国节点", re: /美国|美國|US|United\s*States|America/i }
  ];
  var regionGroups = [];
  for (var ri = 0; ri < regionSpecs.length; ri++) {
    var spec = regionSpecs[ri];
    var matched = names.filter(function (n) { return spec.re.test(n); });
    if (matched.length > 0) {
      mainChoices.push(spec.name);
      regionGroups.push({
        name: spec.name,
        type: "url-test",
        url: "http://www.gstatic.com/generate_204",
        interval: 300,
        tolerance: 50,
        proxies: matched
      });
    }
  }
"#,
        );
    }

    out.push_str(
        r#"  var mainGroup = {
    name: "🚀 节点选择",
    type: "select",
    proxies: mainChoices.concat(["DIRECT"]).concat(names)
  };
  groups.push(mainGroup);
"#,
    );

    if p.auto_speedtest {
        out.push_str("  groups.push(autoGroup);\n");
    }

    if p.ai_media_groups {
        out.push_str(
            r#"  var aiChoices = ["🚀 节点选择"].concat(mainChoices).concat(names);
  groups.push({
    name: "🤖 AI 服务",
    type: "select",
    proxies: aiChoices
  });
  groups.push({
    name: "🎬 流媒体",
    type: "select",
    proxies: aiChoices
  });
"#,
        );
    }

    if p.region_groups {
        out.push_str("  groups = groups.concat(regionGroups);\n");
    }

    out.push_str(
        r#"  groups.push({
    name: "🎯 全球直连",
    type: "select",
    proxies: ["DIRECT", "🚀 节点选择"]
  });
  config["proxy-groups"] = groups;
  var rules = [];
"#,
    );

    if p.ad_block {
        out.push_str(
            r#"  rules.push(
    "DOMAIN-SUFFIX,doubleclick.net,REJECT",
    "DOMAIN-SUFFIX,googlesyndication.com,REJECT",
    "DOMAIN-SUFFIX,googleadservices.com,REJECT",
    "DOMAIN-SUFFIX,adservice.google.com,REJECT",
    "DOMAIN-SUFFIX,umeng.com,REJECT"
  );
"#,
        );
    }

    if p.lan_direct {
        out.push_str(
            r#"  rules.push(
    "DOMAIN-SUFFIX,local,🎯 全球直连",
    "DOMAIN-SUFFIX,lan,🎯 全球直连",
    "IP-CIDR,127.0.0.0/8,🎯 全球直连,no-resolve",
    "IP-CIDR,10.0.0.0/8,🎯 全球直连,no-resolve",
    "IP-CIDR,172.16.0.0/12,🎯 全球直连,no-resolve",
    "IP-CIDR,192.168.0.0/16,🎯 全球直连,no-resolve",
    "IP-CIDR,100.64.0.0/10,🎯 全球直连,no-resolve"
  );
"#,
        );
    }

    if p.ai_media_groups {
        out.push_str(
            r#"  rules.push(
    "DOMAIN-SUFFIX,openai.com,🤖 AI 服务",
    "DOMAIN-SUFFIX,chatgpt.com,🤖 AI 服务",
    "DOMAIN-SUFFIX,anthropic.com,🤖 AI 服务",
    "DOMAIN-SUFFIX,claude.ai,🤖 AI 服务",
    "DOMAIN-SUFFIX,gemini.google.com,🤖 AI 服务",
    "DOMAIN-SUFFIX,youtube.com,🎬 流媒体",
    "DOMAIN-SUFFIX,googlevideo.com,🎬 流媒体",
    "DOMAIN-SUFFIX,netflix.com,🎬 流媒体",
    "DOMAIN-SUFFIX,disneyplus.com,🎬 流媒体"
  );
"#,
        );
    }

    if p.china_direct {
        out.push_str(
            r#"  rules.push(
    "DOMAIN-SUFFIX,cn,🎯 全球直连",
    "DOMAIN-SUFFIX,qq.com,🎯 全球直连",
    "DOMAIN-SUFFIX,weixin.qq.com,🎯 全球直连",
    "DOMAIN-SUFFIX,wechat.com,🎯 全球直连",
    "DOMAIN-SUFFIX,alipay.com,🎯 全球直连",
    "DOMAIN-SUFFIX,taobao.com,🎯 全球直连",
    "DOMAIN-SUFFIX,tmall.com,🎯 全球直连",
    "DOMAIN-SUFFIX,jd.com,🎯 全球直连",
    "DOMAIN-SUFFIX,baidu.com,🎯 全球直连",
    "DOMAIN-SUFFIX,bilibili.com,🎯 全球直连",
    "DOMAIN-SUFFIX,zhihu.com,🎯 全球直连",
    "DOMAIN-SUFFIX,douyin.com,🎯 全球直连"
  );
"#,
        );
    }

    out.push_str(
        r#"  rules.push("MATCH,🚀 节点选择");
  config.rules = rules;
  return config;
}
"#,
    );
    out
}

fn default_node_filters_for(p: &RulePresets) -> Option<Vec<NodeFilter>> {
    if p.filter_info_nodes {
        Some(vec![NodeFilter {
            enabled: true,
            mode: "exclude".into(),
            pattern: INFO_NODE_FILTER_PATTERN.into(),
            ignore_case: true,
        }])
    } else {
        Some(Vec::new())
    }
}

async fn load_rule_presets(pool: &sqlx::SqlitePool) -> RulePresets {
    db::get::<RulePresets>(pool, RULE_PRESETS_KIND, RULE_PRESETS_ID)
        .await
        .unwrap_or_default()
}

pub async fn get_rule_presets(State(a): State<App>) -> Json<RulePresets> {
    Json(load_rule_presets(&a.db).await)
}

pub async fn save_rule_presets(
    State(a): State<App>,
    Json(presets): Json<RulePresets>,
) -> Result<Json<RulePresets>> {
    db::put(&a.db, RULE_PRESETS_KIND, RULE_PRESETS_ID, &presets, false).await?;
    if let Ok(mut prof) = db::get::<Profile>(&a.db, "profile", DEFAULT_PROFILE_ID).await {
        let now: String = sqlx::query_scalar("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')")
            .fetch_one(&a.db)
            .await?;
        prof.script = compose_rule_script(&presets);
        prof.node_filters = default_node_filters_for(&presets);
        prof.node_filter = None;
        prof.updated_at = now;
        let _guard = a.mutations.lock().await;
        db::put(&a.db, "profile", DEFAULT_PROFILE_ID, &prof, false).await?;
        drop(_guard);

        let snap = a.vpn.snapshot().await;
        if snap.state == "running"
            && snap
                .selection
                .as_ref()
                .is_some_and(|s| s.kind == "profile" && s.id == DEFAULT_PROFILE_ID)
        {
            let sel = crate::vpn::Selection {
                kind: "profile".into(),
                id: DEFAULT_PROFILE_ID.into(),
                profile: None,
                tun: false,
            };
            let _ = crate::vpn::start(State(a.clone()), Json(sel)).await;
        }
    }
    Ok(Json(presets))
}

#[derive(Serialize)]
pub struct DaemonConnectInfo {
    pub lan_ip: String,
    pub base_url: String,
    pub connect_uri: String,
    pub default_sub_url: String,
}

fn detect_lan_ipv4() -> String {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|sock| {
            sock.connect("8.8.8.8:80")?;
            sock.local_addr()
        })
        .map(|addr| addr.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".into())
}

pub async fn daemon_connect_uri(
    State(a): State<App>,
    headers: axum::http::HeaderMap,
) -> Result<Json<DaemonConnectInfo>> {
    let settings = db::get::<Settings>(&a.db, "settings", "global")
        .await
        .unwrap_or_default();
    let lan_ip = detect_lan_ipv4();
    let host_port = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .and_then(|h| h.rsplit_once(':').map(|(_, p)| p.to_owned()))
        .unwrap_or_else(|| "3001".into());
    let base_url = if !settings.base_url.trim().is_empty() {
        settings.base_url.trim().trim_end_matches('/').to_owned()
    } else {
        format!("http://{lan_ip}:{host_port}")
    };
    let connect_uri = format!("hoshina-daemon://{base_url}");
    let default_sub_url = format!("{base_url}/sub/{DEFAULT_PROFILE_ID}");
    Ok(Json(DaemonConnectInfo {
        lan_ip,
        base_url,
        connect_uri,
        default_sub_url,
    }))
}

fn build_default_profile(subscription_ids: Vec<String>, presets: &RulePresets, now: &str) -> Profile {
    Profile {
        overrides: Vec::new(),
        pinned: None,
        subscription_token: None,
        id: DEFAULT_PROFILE_ID.into(),
        name: "默认聚合订阅".into(),
        subscription_ids,
        yaml_config: serde_json::json!({
            "mode": "rule",
            "mixed-port": 7890,
            "allow-lan": true
        }),
        template_mode: TemplateMode::Reuse,
        script: compose_rule_script(presets),
        node_filter: None,
        node_filters: default_node_filters_for(presets),
        created_at: now.to_owned(),
        updated_at: now.to_owned(),
    }
}

/// Keeps the built-in `"default"` outbound subscription in sync with imported sources
/// so normal users immediately have a ready-to-use local & shareable `/sub/default`.
async fn sync_default_profile(a: &App, added_ids: &[String]) -> Result<Option<Profile>> {
    let subs: Vec<Subscription> = db::list(&a.db, "subscription").await?;
    if subs.is_empty() {
        return Ok(None);
    }
    let valid_ids: std::collections::HashSet<String> = subs.iter().map(|s| s.id.clone()).collect();
    let now: String = sqlx::query_scalar("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')")
        .fetch_one(&a.db)
        .await?;

    let mut profile = match db::get::<Profile>(&a.db, "profile", DEFAULT_PROFILE_ID).await {
        Ok(mut existing) => {
            existing.subscription_ids.retain(|id| valid_ids.contains(id));
            for id in added_ids {
                if valid_ids.contains(id)
                    && !existing.subscription_ids.contains(id)
                    && existing.subscription_ids.len() < 32
                {
                    existing.subscription_ids.push(id.clone());
                }
            }
            if existing.subscription_ids.is_empty() {
                existing.subscription_ids = subs.iter().take(32).map(|s| s.id.clone()).collect();
            }
            existing.updated_at = now;
            existing
        }
        Err(e) if e.0 == StatusCode::NOT_FOUND => {
            let ids: Vec<String> = subs.iter().take(32).map(|s| s.id.clone()).collect();
            let presets = load_rule_presets(&a.db).await;
            build_default_profile(ids, &presets, &now)
        }
        Err(e) => return Err(e),
    };

    if profile.subscription_ids.is_empty() {
        return Ok(None);
    }
    profile.node_filter = None;
    let _guard = a.mutations.lock().await;
    db::put(&a.db, "profile", DEFAULT_PROFILE_ID, &profile, false).await?;
    Ok(Some(profile))
}

fn slug_id_from_url(raw_url: &str, used: &std::collections::HashSet<String>) -> String {
    let base = url::Url::parse(raw_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| "sub".into());
    let mut cleaned: String = base
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    while cleaned.contains("--") {
        cleaned = cleaned.replace("--", "-");
    }
    let cleaned = cleaned.trim_matches('-');
    let prefix = if cleaned.is_empty() {
        "sub".to_owned()
    } else {
        cleaned.chars().take(24).collect::<String>()
    };
    if !used.contains(&prefix) && id_valid(&prefix).is_ok() {
        return prefix;
    }
    for n in 2..=999 {
        let suffix = format!("-{n}");
        let max_head = 32 - suffix.len();
        let candidate = format!("{}{}", prefix.chars().take(max_head).collect::<String>(), suffix);
        if !used.contains(&candidate) && id_valid(&candidate).is_ok() {
            return candidate;
        }
    }
    format!("sub-{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
pub struct QuickImportRequest {
    #[serde(default)]
    pub urls: Vec<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default = "default_true")]
    pub auto_start: bool,
}

#[derive(Serialize)]
pub struct QuickImportFailed {
    pub url: String,
    pub error: String,
}

#[derive(Serialize)]
pub struct QuickImportResponse {
    pub imported: Vec<Subscription>,
    pub refreshed: Vec<Subscription>,
    pub failed: Vec<QuickImportFailed>,
    pub default_profile: Option<Profile>,
    pub vpn: crate::vpn::Snapshot,
}

pub async fn quick_import_subscriptions(
    State(a): State<App>,
    Json(req): Json<QuickImportRequest>,
) -> Result<Json<QuickImportResponse>> {
    let mut raw_urls: Vec<String> = Vec::new();
    for u in req.urls {
        let trimmed = u.trim();
        if !trimmed.is_empty() {
            raw_urls.push(trimmed.to_owned());
        }
    }
    if let Some(text) = req.text {
        for token in text.split(|c: char| c.is_whitespace() || c == ',' || c == ';') {
            let trimmed = token.trim();
            if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                raw_urls.push(trimmed.to_owned());
            }
        }
    }
    let mut seen_urls = std::collections::HashSet::new();
    raw_urls.retain(|u| seen_urls.insert(u.clone()));
    if raw_urls.is_empty() {
        return Err(Error::bad(
            "NO_URLS",
            "请粘贴至少一条以 http:// 或 https:// 开头的订阅链接",
        ));
    }

    let existing: Vec<Subscription> = db::list(&a.db, "subscription").await?;
    let mut used_ids: std::collections::HashSet<String> =
        existing.iter().map(|s| s.id.clone()).collect();
    if let Ok(trash_rows) = sqlx::query_scalar::<_, String>(
        "SELECT id FROM record_trash WHERE kind='subscription'",
    )
    .fetch_all(&a.db)
    .await
    {
        used_ids.extend(trash_rows);
    }

    let mut imported = Vec::new();
    let mut refreshed = Vec::new();
    let mut failed = Vec::new();
    let mut added_ids = Vec::new();

    for url in raw_urls {
        if let Some(found) = existing.iter().find(|s| s.url == url) {
            match write_subscription(
                &a,
                SubscriptionBody {
                    id: found.id.clone(),
                    url: url.clone(),
                    auto_update_hours: Some(if found.auto_update_hours == 0 {
                        6
                    } else {
                        found.auto_update_hours
                    }),
                    keep_proxy_groups: Some(found.keep_proxy_groups),
                },
                false,
            )
            .await
            {
                Ok(Json(sub)) => {
                    added_ids.push(sub.id.clone());
                    refreshed.push(sub);
                }
                Err(e) => failed.push(QuickImportFailed { url, error: e.2 }),
            }
        } else {
            let id = slug_id_from_url(&url, &used_ids);
            used_ids.insert(id.clone());
            match write_subscription(
                &a,
                SubscriptionBody {
                    id,
                    url: url.clone(),
                    auto_update_hours: Some(6),
                    keep_proxy_groups: Some(false),
                },
                true,
            )
            .await
            {
                Ok(Json(sub)) => {
                    added_ids.push(sub.id.clone());
                    imported.push(sub);
                }
                Err(e) => failed.push(QuickImportFailed { url, error: e.2 }),
            }
        }
    }

    let default_profile = sync_default_profile(&a, &added_ids).await?;

    if req.auto_start && default_profile.is_some() {
        let sel = crate::vpn::Selection {
            kind: "profile".into(),
            id: DEFAULT_PROFILE_ID.into(),
            profile: None,
            tun: false,
        };
        let _ = crate::vpn::start(State(a.clone()), Json(sel)).await;
    }

    let vpn = a.vpn.snapshot().await;
    Ok(Json(QuickImportResponse {
        imported,
        refreshed,
        failed,
        default_profile,
        vpn,
    }))
}

pub async fn create_subscription(
    State(a): State<App>,
    Json(b): Json<SubscriptionBody>,
) -> Result<(StatusCode, Json<Subscription>)> {
    let created = write_subscription(&a, b, true).await?;
    let _ = sync_default_profile(&a, &[created.0.id.clone()]).await;
    Ok((StatusCode::CREATED, created))
}
pub async fn update_subscription(
    State(a): State<App>,
    Path(id): Path<String>,
    Json(mut b): Json<SubscriptionBody>,
) -> Result<Json<Subscription>> {
    b.id = id;
    write_subscription(&a, b, false).await
}
pub async fn delete_subscription(
    State(a): State<App>,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    let _guard = a.mutations.lock().await;
    let mut tx = a.db.begin().await?;
    // Auto-unlink from the built-in `"default"` aggregation profile so users can
    // freely remove subscriptions without hitting a confusing dependency error.
    if let Ok(row) = sqlx::query_scalar::<_, String>(
        "SELECT data FROM records WHERE kind='profile' AND id=?",
    )
    .bind(DEFAULT_PROFILE_ID)
    .fetch_one(&mut *tx)
    .await
        && let Ok(mut def) = serde_json::from_str::<Profile>(&row)
        && def.subscription_ids.contains(&id)
    {
        def.subscription_ids.retain(|s| s != &id);
        if def.subscription_ids.is_empty() {
            sqlx::query("DELETE FROM records WHERE kind='profile' AND id=?")
                .bind(DEFAULT_PROFILE_ID)
                .execute(&mut *tx)
                .await?;
        } else {
            db::put_in(&mut tx, "profile", DEFAULT_PROFILE_ID, &def, false).await?;
        }
    }
    crate::operations::trash::soft_delete(&mut tx, "source", &id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
pub async fn profiles(State(a): State<App>) -> Result<Json<Vec<Profile>>> {
    Ok(Json(db::list(&a.db, "profile").await?))
}
async fn write_profile_locked(
    a: &App,
    mut p: Profile,
    create: bool,
    msg: &str,
) -> Result<Json<Profile>> {
    id_valid(&p.id)?;
    let filters = p.filters();
    crate::filter::apply(&filters, serde_json::json!([])).await?;
    p.node_filters = Some(filters);
    p.node_filter = None;
    if p.name.trim().is_empty() || p.name.chars().count() > 100 {
        return Err(Error::bad(
            "INVALID_NAME",
            "Config name is required (maximum 100 characters)",
        ));
    }
    if !p.yaml_config.is_object() {
        return Err(Error::bad(
            "INVALID_CONFIG",
            "yaml_config must be an object",
        ));
    }
    if p.script.trim().is_empty() || p.script.len() > 128 * 1024 {
        return Err(Error::bad(
            "INVALID_SCRIPT",
            "Script must contain 1–131072 bytes",
        ));
    }
    if p.subscription_ids.is_empty() || p.subscription_ids.len() > 32 {
        return Err(Error::bad(
            "INVALID_SOURCES",
            "Select between 1 and 32 subscriptions",
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for id in &p.subscription_ids {
        if !seen.insert(id) {
            return Err(Error::bad("INVALID_SOURCES", "Duplicate subscription ID"));
        }
        let _: Subscription = db::get(&a.db, "subscription", id).await?;
    }
    let now = db::now(&a.db).await?;
    p.created_at = if create {
        now.clone()
    } else {
        db::get::<Profile>(&a.db, "profile", &p.id)
            .await?
            .created_at
    };
    p.updated_at = now;
    if !create {
        let current: Profile = db::get(&a.db, "profile", &p.id).await?;
        p.updated_at = current.updated_at.clone();
        if serde_json::json!(p) == serde_json::json!(current) {
            return Ok(Json(current));
        }
        p.updated_at=sqlx::query_scalar("SELECT strftime('%Y-%m-%dT%H:%M:%fZ',max(julianday('now'),coalesce(julianday(?),0)+0.001/86400))").bind(&current.updated_at).fetch_one(&a.db).await?;
    }
    let _permit = a
        .jobs
        .try_acquire()
        .map_err(|_| Error::bad("BUSY", "请稍后再试"))?;
    let mut tx = a.db.begin().await?;
    crate::operations::versions::save(&mut tx, &p, create, None, msg).await?;
    tx.commit().await?;
    Ok(Json(p))
}
pub async fn create_profile(
    State(a): State<App>,
    Json(p): Json<Profile>,
) -> Result<(StatusCode, Json<Profile>)> {
    let _guard = a.mutations.lock().await;
    Ok((
        StatusCode::CREATED,
        write_profile_locked(&a, p, true, "创建订阅").await?,
    ))
}
pub async fn update_profile(
    State(a): State<App>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    Json(mut p): Json<Profile>,
) -> Result<Json<Profile>> {
    p.id = id;
    let _guard = a.mutations.lock().await;
    // Older clients legitimately replay the previous response body. Only
    // explicit optimistic updates opt in to version checking.
    if let Some(expected) = headers.get("x-studio-if-unmodified-since") {
        let current: Profile = db::get(&a.db, "profile", &p.id).await?;
        if current.updated_at.as_bytes() != expected.as_bytes() {
            return Err(Error::new(
                StatusCode::CONFLICT,
                "PROFILE_CHANGED",
                "配置已有新版本，请保留草稿，刷新后核对变化".into(),
            ));
        }
    }
    write_profile_locked(&a, p, false, "保存订阅").await
}
pub async fn delete_profile(State(a): State<App>, Path(id): Path<String>) -> Result<StatusCode> {
    let _guard = a.mutations.lock().await;
    let mut tx = a.db.begin().await?;
    crate::operations::trash::soft_delete(&mut tx, "publication", &id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
#[derive(Deserialize)]
pub struct ProfileQuery {
    #[serde(default = "default_profile")]
    profile: String,
}
fn default_profile() -> String {
    "default".into()
}
pub async fn test_profile(
    State(a): State<App>,
    Path(id): Path<String>,
    Query(q): Query<ProfileQuery>,
) -> Result<Json<Execution>> {
    Ok(Json(service::execute_profile(&a, &id, q.profile).await?))
}
pub async fn subscription_output(
    State(a): State<App>,
    Path(id): Path<String>,
    Query(q): Query<ProfileQuery>,
) -> Result<Response> {
    let result = service::execute_profile(&a, &id, q.profile)
        .await
        .map_err(|mut e| {
            if e.1.starts_with("SCRIPT_") {
                e.2 = "生成订阅失败，请在管理端检查配置脚本".into();
            }
            e.3 = serde_json::json!([]);
            e
        })?;
    let yaml = serde_yaml::to_string(&result.output).map_err(|e| Error::bad("YAML_ERROR", e))?;
    let mut response = (
        [
            (header::CONTENT_TYPE, "text/yaml; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        yaml,
    )
        .into_response();
    let encoded_name = percent_encoding::utf8_percent_encode(
        &result.profile_name,
        percent_encoding::NON_ALPHANUMERIC,
    );
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        format!("attachment; filename=\"{encoded_name}\"; filename*=UTF-8''{encoded_name}")
            .parse()
            .unwrap(),
    );
    response.headers_mut().insert(
        "profile-title",
        format!(
            "base64:{}",
            base64::engine::general_purpose::STANDARD.encode(&result.profile_name)
        )
        .parse()
        .unwrap(),
    );
    // Omit the entire header if any source is unknown; never advertise a partial quota as complete.
    if result.warnings.is_empty() {
        let t = result.traffic;
        response.headers_mut().insert(
            "subscription-userinfo",
            format!(
                "upload={}; download={}; total={}",
                t.upload, t.download, t.total
            )
            .parse()
            .unwrap(),
        );
    }
    Ok(response)
}

pub async fn clear_cache(State(a): State<App>) -> Result<StatusCode> {
    fetcher::clear_cache(&a.db).await?;
    Ok(StatusCode::NO_CONTENT)
}
pub async fn auth_info() -> Json<serde_json::Value> {
    Json(serde_json::json!({"subscription_token":std::env::var("SUBSCRIPTION_TOKEN").ok()}))
}

#[derive(Deserialize)]
pub struct HistoryQuery {
    before: Option<i64>,
}
pub async fn profile_history(
    State(a): State<App>,
    Path(id): Path<String>,
    Query(q): Query<HistoryQuery>,
) -> Result<Json<Vec<db::HistoryEntry>>> {
    Ok(Json(
        db::history(&a.db, &id, q.before.unwrap_or(i64::MAX)).await?,
    ))
}
pub async fn restore_profile(
    State(a): State<App>,
    Path((id, revision)): Path<(String, i64)>,
    headers: axum::http::HeaderMap,
) -> Result<Json<Profile>> {
    let _guard = a.mutations.lock().await;
    let current: Profile = db::get(&a.db, "profile", &id).await?;
    let mut tx = a.db.begin().await?;
    if let Some(rev) = headers.get("x-studio-revision") {
        let actual: i64 =
            sqlx::query_scalar("SELECT max(revision) FROM profile_history WHERE profile_id=?")
                .bind(&id)
                .fetch_one(&mut *tx)
                .await?;
        if actual.to_string().as_bytes() != rev.as_bytes() {
            return Err(Error::new(
                StatusCode::CONFLICT,
                "REVISION_CONFLICT",
                "历史已更新，请刷新后重试".into(),
            ));
        }
    }
    let mut p = crate::operations::versions::restore_profile(&mut tx, &id, revision).await?;
    tx.commit().await?;
    if p.pinned.is_none() {
        return Err(Error::bad("DEPENDENCIES_MISSING", "升级前的共享依赖缺失"));
    }
    p.subscription_token = current.subscription_token;
    write_profile_locked(&a, p, false, &format!("恢复版本 #{revision}")).await
}

fn clean_template(template: &mut serde_json::Value) {
    if let Some(object) = template.as_object_mut() {
        for key in ["proxies", "proxy-groups", "proxy-providers"] {
            object.remove(key);
        }
    }
}

pub async fn refresh_source(a: &App, id: &str, scheduled: bool) -> Result<Subscription> {
    let _guard = a.mutations.lock().await;
    let mut sub: Subscription = db::get(&a.db, "subscription", id).await?;
    if scheduled {
        let (due,): (bool,) =
            sqlx::query_as("SELECT ? > 0 AND (julianday('now') - julianday(?))*24 >= ?")
                .bind(sub.auto_update_hours)
                .bind(sub.last_update_attempt.as_ref().unwrap_or(&sub.updated_at))
                .bind(sub.auto_update_hours)
                .fetch_one(&a.db)
                .await?;
        if !due {
            return Ok(sub);
        }
    }
    let fence = crate::source_write::Fence::read(a, &sub.url).await?;
    let attempt = db::now(&a.db).await?;
    drop(_guard);
    let outcome = fetcher::fetch(&sub.url, &fence.settings).await;
    let _write = a.mutations.lock().await;
    let mut tx = a.db.begin().await?;
    fence.check(&mut tx, Some(&sub)).await?;
    crate::source_write::finish(&mut tx, &mut sub, &fence.settings, attempt, &outcome).await?;
    tx.commit().await?;
    outcome.map(|_| sub)
}
pub async fn refresh_subscription(
    State(a): State<App>,
    Path(id): Path<String>,
) -> Result<Json<Subscription>> {
    Ok(Json(refresh_source(&a, &id, false).await?))
}
pub async fn refresh_all(State(a): State<App>) -> Result<Json<serde_json::Value>> {
    let subs: Vec<Subscription> = db::list(&a.db, "subscription").await?;
    let mut results = Vec::new();
    for sub in subs {
        let result = refresh_source(&a, &sub.id, false).await;
        results.push(serde_json::json!({"id": sub.id, "ok": result.is_ok(), "error": result.err().map(|e| e.2)}));
    }
    Ok(Json(serde_json::json!({"results": results})))
}
pub async fn auto_update(a: App) {
    let mut timer = tokio::time::interval(std::time::Duration::from_secs(60));
    loop {
        timer.tick().await;
        match db::list::<Subscription>(&a.db, "subscription").await {
            Ok(subs) => {
                for sub in subs {
                    if sub.auto_update_hours > 0 {
                        if let Err(e) = refresh_source(&a, &sub.id, true).await {
                            eprintln!("Subscription {} update failed: {}", sub.id, e.1);
                        }
                    }
                }
            }
            Err(e) => eprintln!("Subscription scheduler: {}", e.1),
        }
    }
}
#[cfg(test)]
mod template_tests {
    #[test]
    fn strips_imported_nodes_and_groups_preserves_other_settings() {
        let mut value = serde_json::json!({"proxies":[{"name":"a"}],"proxy-groups":[{"name":"g"}],"proxy-providers":{},"rules":["MATCH,Proxy"],"dns":{"enable":true}});
        super::clean_template(&mut value);
        assert_eq!(
            value,
            serde_json::json!({"rules":["MATCH,Proxy"],"dns":{"enable":true}})
        );
    }
}

#[cfg(test)]
mod settings_tests {
    use super::*;
    use axum::{Router, routing::get};
    use serde_json::{Value, json};
    use std::sync::Arc;

    #[tokio::test]
    async fn settings_http_save_preserves_private_unknown_values() {
        let db = db::init("sqlite::memory:").await.unwrap();
        let seeded = r#"{"future":{"secret":"fixture-only","big":123456789012345678901234567890},"future-null":null,"template":{"stale":1},"subscription_http_proxy":"https://proxy.example"}"#;
        sqlx::query("INSERT INTO records(kind,id,data) VALUES('settings','global',?)")
            .bind(seeded)
            .execute(&db)
            .await
            .unwrap();

        let router = Router::new()
            .route("/api/settings", get(settings).put(save_settings))
            .with_state(App {
                db: db.clone(),
                jobs: Arc::new(tokio::sync::Semaphore::new(1)),
                mutations: Arc::new(tokio::sync::Mutex::new(())),
                vpn: Arc::new(crate::vpn::Manager::new()),
                platform: Arc::new(crate::platform::PlatformManager::new()),
            });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/settings", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let expected = json!({
            "base_url":"https://studio.example",
            "template":{"rules":["MATCH,DIRECT"]},
            "subscription_proxy_enabled":false,
            "subscription_http_proxy":null,
        });
        let mut input = expected.clone();
        input["future"] = json!({"injected":true});
        input["new_unknown"] = json!("injected");
        let put_body = client
            .put(&url)
            .header("content-type", "application/json")
            .body(input.to_string())
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .text()
            .await
            .unwrap();
        assert_eq!(serde_json::from_str::<Value>(&put_body).unwrap(), expected);
        let get_body = client
            .get(&url)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .text()
            .await
            .unwrap();
        assert_eq!(serde_json::from_str::<Value>(&get_body).unwrap(), expected);
        let (stored,): (String,) =
            sqlx::query_as("SELECT data FROM records WHERE kind='settings' AND id='global'")
                .fetch_one(&db)
                .await
                .unwrap();
        assert!(stored.contains(
            r#""future":{"secret":"fixture-only","big":123456789012345678901234567890}"#
        ));
        assert!(stored.contains(r#""future-null":null"#));
        assert!(!stored.contains("injected"));
        server.abort();
    }
}
