mod upstream_groups;

use crate::{
    App, db,
    error::{Error, Result},
    fetcher,
    models::*,
    runtime,
};
use serde_json::{Value, json};
pub async fn execute_profile(app: &App, id: &str, profile: String) -> Result<Execution> {
    execute_profile_with_sources(app, id, profile, false).await
}
pub async fn execute_cached_profile(app: &App, id: &str, profile: String) -> Result<Execution> {
    execute_profile_with_sources(app, id, profile, true).await
}
async fn execute_profile_with_sources(
    app: &App,
    id: &str,
    profile: String,
    cache_only: bool,
) -> Result<Execution> {
    // Bound upstream work and JS workers; return a useful overload error instead of queuing forever.
    let permit = app.jobs.clone().try_acquire_owned().map_err(|_| {
        Error::new(
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            "BUSY",
            "Four executions are already running; retry shortly".into(),
        )
    })?;
    let config: Profile = db::get(&app.db, "profile", id).await?;
    let raw: String =
        sqlx::query_scalar("SELECT data FROM records WHERE kind='settings' AND id='global'")
            .fetch_one(&app.db)
            .await?;
    let settings: Settings = serde_json::from_str(&raw)?;
    let library = LegacyLibrary::capture(&raw)?;
    let mut sources = Vec::with_capacity(config.subscription_ids.len());
    // Sequential fetch is intentional for MVP: bounded load and deterministic source order.
    for id in &config.subscription_ids {
        let mut sub: Subscription = db::get(&app.db, "subscription", id).await?;
        let source = if cache_only {
            fetcher::require_cached_source(&app.db, &sub.url).await
        } else {
            fetcher::cached_fetch(&app.db, &sub.url, &settings).await
        };
        match source {
            Ok(mut source) => {
                source.keep_proxy_groups = sub.keep_proxy_groups;
                sub.status = "healthy".into();
                sub.last_error = None;
                sub.traffic = source.traffic.clone();
                sub.nodes_count = source.nodes.len();
                db::update_snapshot(&app.db, &sub).await?;
                sources.push(source);
            }
            Err(e) => {
                sub.status = "error".into();
                sub.last_error = Some(SourceError::from_error(&e));
                db::update_snapshot(&app.db, &sub).await?;
                return Err(Error::new(e.0, e.1, format!("{id}: {}", e.2)));
            }
        }
    }
    let _permit = permit;
    render(config, settings, profile, sources, &library).await
}

// Owned render dependencies; read with the same settings snapshot as ordinary
// generation, and never send this private library to the MCP client.
#[derive(Default, serde::Serialize)]
pub(crate) struct LegacyLibrary {
    tools: Vec<ScriptTool>,
    rules: Option<Value>,
}

impl LegacyLibrary {
    pub(crate) fn capture(raw: &str) -> Result<Self> {
        let workbench: Value = serde_json::from_str(raw)?;
        let mut tools = match workbench.get("script_tools") {
            None | Some(Value::Null) => crate::script_compat::defaults(),
            entries => entries
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|entry| {
                    Some(ScriptTool {
                        name: entry["name"].as_str()?.to_owned(),
                        code: entry["code"].as_str()?.to_owned(),
                        description: String::new(),
                    })
                })
                .collect(),
        };
        for tool in &mut tools {
            tool.description.clear(); // edit metadata does not affect runtime receipts
        }
        let rules = workbench
            .get("rule_lists")
            .filter(|v| !v.is_null())
            .cloned()
            .unwrap_or_else(|| json!([]));
        Ok(Self {
            tools,
            rules: Some(rules),
        })
    }
}

// Subscription, VPN, explicit tests and MCP previews run the same filter,
// template, JS worker and validation. Callers own I/O and job permits.
pub(crate) async fn render(
    config: Profile,
    settings: Settings,
    profile: String,
    sources: Vec<fetcher::Source>,
    library: &LegacyLibrary,
) -> Result<Execution> {
    if config.subscription_ids.len() != sources.len() {
        return Err(Error::bad("INVALID_SOURCES", "Incomplete source snapshot"));
    }
    let mut settings = settings;
    let frozen;
    let library = if let Some(deps) = &config.pinned {
        settings.template = deps["template"].clone();
        frozen = LegacyLibrary::capture(&deps.to_string())?;
        &frozen
    } else {
        library
    };
    let mut nodes = Vec::new();
    let mut groups = upstream_groups::Groups::default();
    let mut traffic = Vec::new();
    let mut warnings = Vec::new();
    for (id, source) in config.subscription_ids.iter().zip(sources) {
        groups.collect(id, &source, &mut warnings)?;
        if let Some(t) = source.traffic {
            traffic.push(t);
        } else {
            warnings.push(format!("{id}: traffic unknown; excluded from aggregate"));
        }
        for mut node in source.nodes {
            node.name = format!("{id}___{}", node.name);
            nodes.push(node);
        }
    }
    let traffic = Traffic::merge(traffic.into_iter());
    let nodes = crate::filter::apply(&config.filters(), json!(nodes)).await?;
    let nodes_count = nodes.as_array().map_or(0, Vec::len);
    let mut template = match config.template_mode {
        TemplateMode::Independent => config.yaml_config.clone(),
        TemplateMode::Reuse => settings.template.clone(),
        TemplateMode::Merge => {
            let mut base = settings.template.clone();
            merge_template(&mut base, &config.yaml_config);
            base
        }
    };
    groups.merge(&mut template, &nodes, &mut warnings)?;
    // yaml_config is already preprocessed by the frontend. Never clean it here.
    let input = json!({"profile":profile,"nodes":nodes,"config":template,"traffic":traffic});
    let mut output = runtime::execute_with_tools(
        &config.script,
        input,
        &library.tools,
        library.rules.as_ref(),
    )
    .await?;
    crate::operations::overlay::apply(&mut output["output"], &config.overrides)?;
    crate::validation::validate(&output["output"]).map_err(|mut e| {
        e.3 = output["logs"].clone();
        e
    })?;
    Ok(Execution {
        profile_name: config.name,
        nodes_count,
        traffic,
        warnings,
        logs: output["logs"].clone(),
        output: output["output"].clone(),
    })
}
