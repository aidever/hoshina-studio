//! A repeatable-read capture. The SQLite reader is released before calling Boa.
//! Re-read the same dependencies in the final write transaction; compare both
//! the saved revision and the actual content (timestamps alone can collide).
use super::{access::Grant, diagnostics, plan::Action, *};
use crate::{
    fetcher::{self, Source},
    models::{Profile, Settings, Subscription, TemplateMode},
    service,
};
use serde_json::{Value, json};
use sqlx::SqliteConnection;
use std::collections::{BTreeMap, BTreeSet};

pub struct Snapshot {
    pub settings: Settings,
    pub profiles: BTreeMap<String, (i64, Profile)>,
    pub history: Option<Profile>,
    pub refresh: Option<Subscription>,
    pub fingerprint: String,
    sources: BTreeMap<String, Source>,
    library: service::LegacyLibrary,
    pub cache_times: BTreeMap<String, String>,
}
pub struct Evidence {
    pub counts: Value,
    pub digest: String,
    pub analysis: diagnostics::OutputAnalysis,
}
impl Snapshot {
    pub async fn capture(tx: &mut SqliteConnection, g: &Grant, action: &Action) -> Result<Self> {
        let mut ids = BTreeSet::new();
        let mut history = None;
        let mut refresh = None;
        let mut history_revision = None;
        let mut proof = Vec::new();
        // Inputs must be complete and authorized, including transitive template
        // consumers and every alias sharing the same raw source-cache key.
        match action {
            Action::PublicationBatch { edits } => {
                if edits.is_empty() || edits.len() > 12 {
                    return Err(invalid());
                }
                for edit in edits {
                    if !ids.insert(edit.publication_id.clone()) {
                        return Err(invalid());
                    }
                }
            }
            Action::PublicationUpdate { edit } => {
                ids.insert(edit.publication_id.clone());
            }
            Action::PublicationClone {
                from_publication_id,
                id,
                name,
                source_ids: override_sources,
            } => {
                if !g.publication_scope.is_all() {
                    return Err(denied());
                }
                super::catalog::validate_name(name)?;
                super::catalog::vacant(tx, "profile", id).await?;
                if let Some(sids) = override_sources
                    && (sids.is_empty()
                        || sids.len() > 32
                        || sids.iter().collect::<std::collections::HashSet<_>>().len()
                            != sids.len())
                {
                    return Err(invalid());
                }
                g.publication(from_publication_id)?;
                ids.insert(from_publication_id.clone());
                proof.push(json!(["clone", id, name, override_sources]));
            }
            Action::PublicationRestore {
                publication_id,
                revision,
            } => {
                g.publication(publication_id)?;
                ids.insert(publication_id.clone());
                let raw: String = sqlx::query_scalar(
                    "SELECT data FROM profile_history WHERE revision=? AND profile_id=?",
                )
                .bind(revision)
                .bind(publication_id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(denied)?;
                let prior = super::versions::restore_profile(tx, publication_id, *revision).await?;
                if prior.pinned.is_none() {
                    return Err(invalid());
                }
                if prior.id != *publication_id {
                    return Err(denied());
                }
                for s in &prior.subscription_ids {
                    g.source(s)?
                }
                history_revision = Some(hash(raw));
                history = Some(prior);
            }
            Action::TemplateUpdate { .. } => {
                ids=sqlx::query_scalar("SELECT id FROM records WHERE kind='profile' AND json_extract(data,'$.pinned') IS NULL AND json_extract(data,'$.template_mode') IN ('merge','reuse')")
                    .fetch_all(&mut *tx).await?.into_iter().collect();
                // Shared defaults cannot be delegated by an empty grant.
                if ids.is_empty() || ids.len() > 32 {
                    return Err(denied());
                }
            }
            Action::SourceRefresh { source_id } => {
                g.source(source_id)?;
                let raw: String = sqlx::query_scalar(
                    "SELECT data FROM records WHERE kind='subscription' AND id=?",
                )
                .bind(source_id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(denied)?;
                let sub: Subscription = serde_json::from_str(&raw)?;
                let aliases:Vec<String>=sqlx::query_scalar("SELECT id FROM records WHERE kind='subscription' AND json_extract(data,'$.url')=? ORDER BY id").bind(&sub.url).fetch_all(&mut *tx).await?;
                // A single-source approval cannot stand in for several sources.
                if aliases.len() != 1 {
                    return Err(Error::bad(
                        "SHARED_CACHE",
                        "共享缓存的来源需在管理端手动更新",
                    ));
                }
                ids=sqlx::query_scalar("SELECT id FROM records WHERE kind='profile' AND ? IN (SELECT value FROM json_each(data,'$.subscription_ids'))").bind(source_id).fetch_all(&mut *tx).await?.into_iter().collect();
                if ids.len() > 64 {
                    return Err(invalid());
                }
                refresh = Some(sub);
                proof.push(json!(hash(raw)));
            }
            _ => return Err(invalid()),
        }
        let raw: String =
            sqlx::query_scalar("SELECT data FROM records WHERE kind='settings' AND id='global'")
                .fetch_one(&mut *tx)
                .await?;
        let settings: Settings = serde_json::from_str(&raw)?;
        let mut profiles = BTreeMap::new();
        let mut source_ids = BTreeSet::new();
        let mut uses_template = false;
        for id in ids {
            g.publication(&id)?;
            let (data,revision):(String,i64)=sqlx::query_as("SELECT data,COALESCE((SELECT max(revision) FROM profile_history WHERE profile_id=records.id),0) FROM records WHERE kind='profile' AND id=?")
                .bind(&id).fetch_optional(&mut *tx).await?.ok_or_else(denied)?;
            let p: Profile = serde_json::from_str(&data)?;
            if p.id != id {
                return Err(denied());
            }
            if refresh.is_none() {
                if !matches!(
                    action,
                    Action::PublicationClone {
                        source_ids: Some(_),
                        ..
                    }
                ) {
                    source_ids.extend(p.subscription_ids.clone());
                }
                uses_template |= !matches!(p.template_mode, TemplateMode::Independent);
            }
            proof.push(json!([id, revision, hash(data)]));
            profiles.insert(id, (revision, p));
        }
        if let Some(old) = &history {
            source_ids.extend(old.subscription_ids.clone());
            uses_template |= !matches!(old.template_mode, TemplateMode::Independent);
        }
        if let Some(sub) = &refresh {
            source_ids.insert(sub.id.clone());
        }
        let library = if refresh.is_none() {
            let library = service::LegacyLibrary::capture(&raw)?;
            proof.push(json!(hash(serde_json::to_vec(&library)?)));
            library
        } else {
            service::LegacyLibrary::default()
        };
        for e in action.edits() {
            if let Some(ids) = &e.source_ids {
                source_ids.extend(ids.clone());
            }
        }
        if let Action::PublicationClone {
            source_ids: Some(override_ids),
            ..
        } = action
        {
            source_ids.extend(override_ids.clone());
        }
        if source_ids.len() > 64 {
            return Err(invalid());
        }
        let generation: i64 =
            sqlx::query_scalar("SELECT generation FROM source_cache_state WHERE id=1")
                .fetch_one(&mut *tx)
                .await?;
        let network = fetcher::network_key(&settings)?;
        proof.push(json!([history_revision, generation, hash(&network)]));
        if uses_template {
            proof.push(json!(hash(serde_json::to_vec(&settings.template)?)))
        }
        let mut sources = BTreeMap::new();
        let mut cache_times = BTreeMap::new();
        let mut total_bytes = 0;
        for id in source_ids {
            g.source(&id)?;
            let (url, keep): (String, bool) = sqlx::query_as(
                "SELECT json_extract(data,'$.url'),COALESCE(json_extract(data,'$.keep_proxy_groups'),0) FROM records WHERE kind='subscription' AND id=?",
            )
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(denied)?;
            let row: Option<(String, i64, String, f64)> = sqlx::query_as(
                "SELECT data,generation,network_key,fetched_at FROM source_cache WHERE url=?",
            )
            .bind(&url)
            .fetch_optional(&mut *tx)
            .await?;
            proof.push(json!([id, hash(&url)]));
            if let Some((data, version, key, at)) = row {
                cache_times.insert(id.clone(), iso(((at - 2440587.5) * 86400.0) as i64));
                total_bytes += data.len();
                if total_bytes > 64 * 1024 * 1024 {
                    return Err(Error::bad("PREVIEW_LIMIT", "缓存过大，请减少试算对象"));
                }
                if refresh.is_some() {
                    proof.push(json!([hash(&data), version, hash(&key), at]));
                }
                if refresh.is_none() && version == generation && key == network {
                    // The group import policy belongs to the subscription,
                    // not its URL. Bind the raw snapshot only when consumed.
                    let mut source: Source = serde_json::from_str(&data)?;
                    source.keep_proxy_groups = keep;
                    if keep {
                        proof.push(json!([
                            "proxy-groups",
                            hash(serde_json::to_vec(&source.raw_config)?)
                        ]));
                    }
                    proof.push(json!(hash(serde_json::to_vec(&(
                        &source.nodes,
                        &source.traffic
                    ))?)));
                    sources.insert(id, source);
                    continue;
                }
            }
            if refresh.is_none() {
                let mut e = Error::bad("CACHE_MISSING", "缺少有效缓存，请先在管理端刷新来源");
                e.3 = json!({"source_id":id});
                return Err(e);
            }
        }
        Ok(Self {
            settings,
            profiles,
            history,
            refresh,
            sources,
            library,
            cache_times,
            fingerprint: hash(serde_json::to_vec(&proof)?),
        })
    }

    pub async fn render(
        &self,
        p: &Profile,
        settings: &Settings,
        scenario: &str,
    ) -> Result<Evidence> {
        let data = p
            .subscription_ids
            .iter()
            .map(|id| self.sources.get(id).cloned().ok_or_else(denied))
            .collect::<Result<Vec<_>>>()?;
        let traffic_known = data.iter().all(|s| s.traffic.is_some());
        let raw: usize = data.iter().map(|s| s.nodes.len()).sum();
        let execution = service::render(
            p.clone(),
            settings.clone(),
            scenario.to_owned(),
            data,
            &self.library,
        )
        .await?;
        let output = &execution.output;
        let counts = json!({"raw":raw,"filtered":execution.nodes_count,"final":output["proxies"].as_array().map(Vec::len),
            "groups":output["proxy-groups"].as_array().map(Vec::len),"rules":output["rules"].as_array().map(Vec::len),
            "traffic_known":traffic_known});
        let analysis = diagnostics::analyze_output(output, &p.subscription_ids);
        Ok(Evidence {
            counts,
            digest: hash(serde_json::to_vec(output)?),
            analysis,
        })
    }
}
