use super::{access::Grant, diagnostics, snapshot::Snapshot, *};
use crate::{
    App,
    models::{NodeFilter, Profile, Settings, TemplateMode},
    vpn,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::SqliteConnection;
use std::collections::HashSet;

const MAX_SCRIPT_BYTES: usize = 128 * 1024;

fn default_true() -> bool {
    true
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilterInput {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub mode: String,
    pub pattern: String,
    #[serde(default = "default_true")]
    pub ignore_case: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    pub publication_id: String,
    pub source_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filters: Option<Vec<FilterInput>>,
    #[serde(default)]
    include: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplatePatch {
    ipv6: Option<bool>,
    mode: Option<String>,
    log_level: Option<String>,
}
impl TemplatePatch {
    pub fn apply(&self, template: &mut Value) -> Result<()> {
        if !template.is_object()
            || self
                .mode
                .as_deref()
                .is_some_and(|s| !matches!(s, "rule" | "global" | "direct"))
            || self
                .log_level
                .as_deref()
                .is_some_and(|s| !matches!(s, "info" | "warning" | "debug" | "error" | "silent"))
            || self.mode.is_none() && self.ipv6.is_none() && self.log_level.is_none()
        {
            return Err(invalid());
        }
        if let Some(v) = self.ipv6 {
            template["ipv6"] = json!(v)
        }
        if let Some(v) = &self.mode {
            template["mode"] = json!(v)
        }
        if let Some(v) = &self.log_level {
            template["log-level"] = json!(v)
        }
        Ok(())
    }
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    PublicationBatch {
        edits: Vec<Edit>,
    },
    PublicationUpdate {
        edit: Edit,
    },
    PublicationRestore {
        publication_id: String,
        revision: i64,
    },
    TemplateUpdate {
        patch: TemplatePatch,
    },
    SourceCreate {
        id: String,
        name: String,
        #[serde(default, skip_serializing)]
        url: Option<String>,
        auto_update_hours: Option<u32>,
    },
    SourceUpdate {
        source_id: String,
        name: Option<String>,
        #[serde(default, skip_serializing)]
        url: Option<String>,
        auto_update_hours: Option<u32>,
        #[serde(default)]
        replace_url: bool,
    },
    SourceDelete {
        source_id: String,
    },
    PublicationCreate {
        id: String,
        name: String,
        source_ids: Vec<String>,
    },
    PublicationClone {
        from_publication_id: String,
        id: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_ids: Option<Vec<String>>,
    },
    PublicationDelete {
        publication_id: String,
    },
    SourceRefresh {
        source_id: String,
    },
    VpnStart {},
    VpnRestart {},
    VpnStop {},
    VpnSelect {
        group_ref: String,
        node_ref: String,
    },
    VpnProbe {
        probe_id: String,
    },
}
impl Action {
    pub fn catalog(&self) -> bool {
        matches!(
            self,
            Self::SourceCreate { .. }
                | Self::SourceUpdate { .. }
                | Self::SourceDelete { .. }
                | Self::PublicationCreate { .. }
                | Self::PublicationDelete { .. }
        )
    }
    pub fn requires_source_url(&self) -> bool {
        matches!(
            self,
            Self::SourceCreate { .. }
                | Self::SourceUpdate {
                    replace_url: true,
                    ..
                }
                | Self::SourceUpdate { url: Some(_), .. }
        )
    }
    pub fn source_url(&self) -> Option<&str> {
        match self {
            Self::SourceCreate { url, .. } | Self::SourceUpdate { url, .. } => url.as_deref(),
            _ => None,
        }
    }
    pub fn edits(&self) -> &[Edit] {
        match self {
            Self::PublicationBatch { edits } => edits,
            Self::PublicationUpdate { edit } => std::slice::from_ref(edit),
            _ => &[],
        }
    }
    pub fn vpn(&self) -> bool {
        matches!(
            self,
            Self::VpnStart {}
                | Self::VpnRestart {}
                | Self::VpnStop {}
                | Self::VpnSelect { .. }
                | Self::VpnProbe { .. }
        )
    }
    pub async fn vpn_scope(&self, app: &App, g: &Grant) -> Result<()> {
        if !g.vpn || matches!(self, Self::VpnProbe { .. }) && !g.allow_probes {
            return Err(denied());
        }
        let (sources, publications) = vpn::mcp::required(app, &json!(self)).await?;
        for s in sources {
            g.source(&s)?
        }
        for p in publications {
            g.publication(&p)?
        }
        Ok(())
    }
}
pub enum Effect {
    Catalog,
    Create(Profile),
    Save(Vec<Profile>),
    Template(Settings),
    Refresh(String),
    Vpn(String),
}
pub struct Plan {
    pub view: Value,
    pub fingerprint: String,
    pub effect: Effect,
    pub input_version: Option<String>,
}
impl Plan {
    // This is an optimistic assertion, not an advisory timestamp check.
    pub async fn verify(
        &self,
        tx: &mut SqliteConnection,
        g: &Grant,
        action: &Action,
    ) -> Result<()> {
        g.check(tx).await?;
        if let Some(expected) = &self.input_version {
            let fingerprint = if action.catalog() {
                super::catalog::prepare(tx, g, action).await?.fingerprint
            } else {
                Snapshot::capture(tx, g, action).await?.fingerprint
            };
            if &fingerprint != expected {
                return Err(stale());
            }
        }
        Ok(())
    }
}
pub(super) fn edit_profile(p: &mut Profile, edit: &Edit) -> Result<Vec<String>> {
    let mut details = Vec::new();
    if let Some(name) = &edit.name {
        super::catalog::validate_name(name)?;
        if &p.name != name {
            p.name = name.clone();
            details.push(format!("名称改为：{name}"));
        }
    }
    if let Some(ids) = &edit.source_ids {
        if ids.is_empty() || ids.len() > 32 || ids.iter().collect::<HashSet<_>>().len() != ids.len()
        {
            return Err(invalid());
        }
        if &p.subscription_ids != ids {
            details.push(format!(
                "来源顺序：{} → {}",
                p.subscription_ids.join("、"),
                ids.join("、")
            ));
            p.subscription_ids = ids.clone();
        }
    }
    if let Some(script) = &edit.script {
        if script.trim().is_empty() || script.len() > MAX_SCRIPT_BYTES {
            return Err(invalid());
        }
        if &p.script != script {
            let before_lines = p.script.lines().count();
            let after_lines = script.lines().count();
            p.script = script.clone();
            details.push(format!(
                "更新 JS 生成脚本（{before_lines} 行 → {after_lines} 行）"
            ));
        }
    }
    if edit.filters.is_some() && (!edit.include.is_empty() || !edit.exclude.is_empty()) {
        return Err(invalid());
    }
    if let Some(replacement) = &edit.filters {
        if replacement.len() > 64 {
            return Err(invalid());
        }
        let mut next_filters = Vec::with_capacity(replacement.len());
        for f in replacement {
            if !matches!(f.mode.as_str(), "include" | "exclude")
                || f.pattern.trim().is_empty()
                || f.pattern.chars().count() > 256
                || f.pattern.chars().any(char::is_control)
            {
                return Err(invalid());
            }
            next_filters.push(NodeFilter {
                enabled: f.enabled,
                mode: f.mode.clone(),
                pattern: f.pattern.clone(),
                ignore_case: f.ignore_case,
            });
        }
        let prev = p.filters();
        if prev != next_filters {
            details.push(format!(
                "替换过滤规则（{} 条 → {} 条）",
                prev.len(),
                next_filters.len()
            ));
            p.node_filters = Some(next_filters);
            p.node_filter = None;
        }
    } else {
        if edit.include.len() + edit.exclude.len() > 32 {
            return Err(invalid());
        }
        let mut filters = p.filters();
        let mut filter_changed = false;
        for (mode, patterns, label) in [
            ("include", &edit.include, "保留"),
            ("exclude", &edit.exclude, "排除"),
        ] {
            for pattern in patterns {
                if pattern.trim().is_empty()
                    || pattern.chars().count() > 256
                    || pattern.chars().any(char::is_control)
                {
                    return Err(invalid());
                }
                if filters
                    .iter()
                    .any(|f| f.enabled && f.mode == mode && f.pattern == *pattern && f.ignore_case)
                {
                    continue;
                }
                filters.push(NodeFilter {
                    enabled: true,
                    mode: mode.into(),
                    pattern: pattern.clone(),
                    ignore_case: true,
                });
                details.push(format!("新增{label}正则（不区分大小写）：{pattern}"));
                filter_changed = true;
            }
        }
        if filter_changed {
            p.node_filters = Some(filters);
            p.node_filter = None;
        }
    }
    if details.is_empty() {
        return Err(Error::bad("NO_CHANGE", "没有需要保存的变化"));
    }
    Ok(details)
}
pub async fn build(app: &App, g: &Grant, action: &Action) -> Result<Plan> {
    let _renderer = renderer()?;
    prepare(app, g, action).await
}
pub(super) async fn prepare(app: &App, g: &Grant, action: &Action) -> Result<Plan> {
    if !match action {
        Action::PublicationRestore { .. } => g.allow_restore,
        Action::PublicationDelete { .. } | Action::SourceDelete { .. } => g.allow_delete,
        _ => g.allow_changes,
    } {
        return Err(denied());
    }
    if action.catalog() {
        let mut tx = app.db.begin().await?;
        g.check(&mut tx).await?;
        return super::catalog::prepare(&mut tx, g, action).await;
    }
    let kind = json!(action)["kind"].clone();
    if action.vpn() {
        action.vpn_scope(app, g).await?;
        let p = vpn::mcp::preview(app, json!(action)).await?;
        for (key, source) in [
            ("required_source_ids", true),
            ("required_publication_ids", false),
        ] {
            for item in p[key].as_array().ok_or_else(denied)? {
                let id = item.as_str().ok_or_else(denied)?;
                if source {
                    g.source(id)?
                } else {
                    g.publication(id)?
                }
            }
        }
        let expect = p["expect"].as_str().ok_or_else(denied)?.to_owned();
        let view = json!({"kind":kind,"title":p["action_label"],"action_label":p["action_label"],"summary":p["summary"],"warnings":p["warnings"],
            "targets":[{"type":"vpn","id":"server","name":p["target_name"],"details":p["details"]}]});
        return Ok(Plan {
            view,
            fingerprint: hash(&expect),
            input_version: None,
            effect: Effect::Vpn(expect),
        });
    }
    let _permit = app.jobs.clone().try_acquire_owned().map_err(|_| busy())?;
    let mut tx = app.db.begin().await?;
    g.check(&mut tx).await?;
    let snap = Snapshot::capture(&mut tx, g, action).await?;
    tx.commit().await?;
    let mut targets = Vec::new();
    let mut warnings = Vec::new();
    if let Some(sub) = &snap.refresh {
        let ids = snap.profiles.keys().cloned().collect::<Vec<_>>();
        let cache = snap
            .cache_times
            .get(&sub.id)
            .map(|at| format!("最近成功缓存：{at}"))
            .unwrap_or_else(|| "目前没有可用缓存。".into());
        let view = json!({"kind":kind,"title":"刷新一个来源","action_label":"刷新来源","summary":"向已登记的来源请求一次。失败保留最近成功缓存，不重启 VPN。",
            "warnings":["新节点和流量仅在刷新完成后可知。"],"targets":[{"type":"source","id":sub.id,"name":sub.id,"details":[cache,format!("使用此来源的订阅：{}",if ids.is_empty(){"无".to_string()}else{ids.join("、")})]}]});
        return Ok(Plan {
            view,
            fingerprint: snap.fingerprint.clone(),
            input_version: Some(snap.fingerprint),
            effect: Effect::Refresh(sub.id.clone()),
        });
    }
    let mut next_settings = snap.settings.clone();
    let mut updates = Vec::new();
    let mut proofs = vec![snap.fingerprint.clone()];
    if let Action::PublicationClone {
        from_publication_id,
        id,
        name,
        source_ids: override_sources,
    } = action
    {
        let (_, source_profile) = snap.profiles.get(from_publication_id).ok_or_else(denied)?;
        let mut cloned = source_profile.clone();
        cloned.id = id.clone();
        cloned.name = name.clone();
        if let Some(sids) = override_sources {
            cloned.subscription_ids = sids.clone();
        }
        cloned.node_filters = Some(source_profile.filters());
        cloned.node_filter = None;
        cloned.subscription_token = None;
        let caches = cloned
            .subscription_ids
            .iter()
            .filter_map(|sid| snap.cache_times.get(sid).map(|at| format!("{sid} {at}")))
            .collect::<Vec<_>>();
        let mut details = vec![
            format!("复制自订阅：{from_publication_id}"),
            format!("来源顺序：{}", cloned.subscription_ids.join("、")),
            format!("复制过滤规则：{} 条", cloned.filters().len()),
            format!("使用缓存：{}", caches.join("、")),
        ];
        let rendered = snap.render(&cloned, &next_settings, "default").await?;
        details.push(format!(
            "试跑节点数（原始 / 过滤后 / 最终）：{} / {} / {}",
            rendered.counts["raw"], rendered.counts["filtered"], rendered.counts["final"]
        ));
        details.push(format!(
            "试跑策略组 / 规则数：{} / {}",
            rendered.counts["groups"], rendered.counts["rules"]
        ));
        if rendered.counts["final"].as_u64() == Some(0) {
            warnings.push(format!("{id}：最终节点为 0，请确认仍需创建。"));
        }
        if rendered.counts["traffic_known"] != true {
            details.push("存在未知流量，不显示总额度。".into());
        }
        for w in &rendered.analysis.warnings {
            warnings.push(format!("{id}：{w}"));
        }
        let script_check = diagnostics::inspect_script(&cloned.script, false);
        for w in script_check.credential_warnings {
            warnings.push(format!("{id}：{w}"));
        }
        warnings.push(
            "已验证默认场景下的生成结构。不改动原订阅和正在运行的 VPN；其他场景由脚本决定。".into(),
        );
        targets.push(json!({
            "type": "publication",
            "id": id,
            "name": name,
            "cloned_from": from_publication_id,
            "details": details,
            "after": rendered.counts,
            "diagnostics": rendered.analysis.diagnostics_json(),
        }));
        proofs.push(rendered.digest);
        let view = json!({
            "kind": kind,
            "title": "克隆星笺订阅",
            "action_label": "克隆星笺订阅",
            "summary": "复制源订阅的过滤规则、模板模式与 JS 脚本生成新订阅，不改动原订阅与运行中的 VPN。",
            "warnings": warnings,
            "targets": targets,
        });
        return Ok(Plan {
            view,
            fingerprint: hash(serde_json::to_vec(&proofs)?),
            input_version: Some(snap.fingerprint),
            effect: Effect::Create(cloned),
        });
    }
    let template = if let Action::TemplateUpdate { patch } = action {
        patch.apply(&mut next_settings.template)?;
        if next_settings.template == snap.settings.template {
            return Err(Error::bad("NO_CHANGE", "共享底稿未改变"));
        }
        let mut details = Vec::new();
        for key in ["mode", "ipv6", "log-level"] {
            if next_settings.template[key] != snap.settings.template[key] {
                details.push(format!("{key} 改为 {}", next_settings.template[key]))
            }
        }
        targets.push(json!({"type":"template","id":"global","name":"共享底稿","details":details}));
        true
    } else {
        false
    };
    for (id, (revision, before)) in &snap.profiles {
        let mut after = before.clone();
        let mut details = if let Some(old) = &snap.history {
            after = old.clone();
            after.created_at = before.created_at.clone();
            after.updated_at = before.updated_at.clone();
            after.subscription_token = before.subscription_token.clone();
            vec![format!(
                "按当前凭据与缓存恢复至配置版本 {}",
                json!(action)["revision"]
            )]
        } else if template {
            match before.template_mode {
                TemplateMode::Merge => vec!["合并模式：局部同名字段优先，数组整段替换。".into()],
                _ => vec!["复用共享底稿。".into()],
            }
        } else {
            edit_profile(
                &mut after,
                action
                    .edits()
                    .iter()
                    .find(|e| e.publication_id == *id)
                    .ok_or_else(invalid)?,
            )?
        };
        let caches = after
            .subscription_ids
            .iter()
            .filter_map(|sid| snap.cache_times.get(sid).map(|at| format!("{sid} {at}")))
            .collect::<Vec<_>>();
        details.push(format!("使用缓存：{}", caches.join("、")));
        let a = snap.render(before, &snap.settings, "default").await?;
        let b = snap.render(&after, &next_settings, "default").await?;
        details.push(format!(
            "原始 / 过滤后 / 最终节点：{} / {} / {} → {} / {} / {}",
            a.counts["raw"],
            a.counts["filtered"],
            a.counts["final"],
            b.counts["raw"],
            b.counts["filtered"],
            b.counts["final"]
        ));
        if a.digest == b.digest {
            details.push("默认场景生成结果不变，可能被局部配置或脚本覆盖。".into())
        }
        let group_diff = diagnostics::diff_analyses(&a.analysis, &b.analysis);
        let added_groups = group_diff["groups_added"]
            .as_array()
            .map(Vec::len)
            .unwrap_or(0);
        let removed_groups = group_diff["groups_removed"]
            .as_array()
            .map(Vec::len)
            .unwrap_or(0);
        let changed_groups = group_diff["groups_changed"]
            .as_array()
            .map(Vec::len)
            .unwrap_or(0);
        if added_groups > 0 || removed_groups > 0 || changed_groups > 0 {
            details.push(format!(
                "策略组变化：新增 {added_groups} 个、删除 {removed_groups} 个、成员数变更 {changed_groups} 个"
            ));
        }
        if b.counts["final"].as_u64() == Some(0) {
            warnings.push(format!("{id}：最终节点为 0，请确认仍需保存。"))
        }
        if b.counts["traffic_known"] != true {
            details.push("存在未知流量，不显示总额度。".into())
        }
        for w in &b.analysis.warnings {
            warnings.push(format!("{id}：{w}"));
        }
        if before.script != after.script {
            let script_check = diagnostics::inspect_script(&after.script, false);
            for w in script_check.credential_warnings {
                warnings.push(format!("{id}：{w}"));
            }
        }
        let mut target = json!({
            "type": "publication",
            "id": id,
            "name": query::safe_label(&before.name, id),
            "details": details,
            "revision_before": revision,
            "before": a.counts,
            "after": b.counts,
            "group_diff": group_diff,
            "diagnostics": b.analysis.diagnostics_json(),
            "output_changed": a.digest != b.digest,
        });
        if before.script != after.script {
            target["script_changed"] = json!(true);
            target["script_fingerprint_before"] = json!(sign(&before.script));
            target["script_fingerprint_after"] = json!(sign(&after.script));
        }
        targets.push(target);
        proofs.extend([a.digest, b.digest]);
        updates.push(after);
    }
    warnings
        .push("已验证默认场景下的生成结构。其他场景由脚本决定；未进行联网或内核运行验证。".into());
    let n = updates.len();
    let (title, effect) = if template {
        ("保存共享底稿".into(), Effect::Template(next_settings))
    } else if snap.history.is_some() {
        ("恢复这份星笺订阅".into(), Effect::Save(updates))
    } else {
        (format!("保存 {n} 份星笺订阅"), Effect::Save(updates))
    };
    let view = json!({"kind":kind,"title":title,"action_label":title,"summary":"客户端下次拉取时读取新配置。未列出的订阅、订阅地址、口令和运行中的 VPN 均不改变。","warnings":warnings,"targets":targets});
    Ok(Plan {
        view,
        fingerprint: hash(serde_json::to_vec(&proofs)?),
        input_version: Some(snap.fingerprint),
        effect,
    })
}
