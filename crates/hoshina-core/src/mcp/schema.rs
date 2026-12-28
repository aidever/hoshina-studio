//! Deliberately narrow machine interfaces. No raw profile/YAML, command,
//! arbitrary URL, secret, administrator or approval fields.
use crate::operations::access::Grant;
use rmcp::model::{Tool, ToolAnnotations};
use serde_json::{Value, json};
use std::sync::Arc;
fn object(fields: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":fields,"required":required,"additionalProperties":false})
}
fn string() -> Value {
    json!({"type":"string","minLength":1})
}
fn choices(values: &[&str]) -> Value {
    json!({"type":"string","enum":values})
}
fn page(mut fields: Value) -> Value {
    fields["cursor"] = string();
    fields["limit"] = json!({"type":"integer","minimum":1,"maximum":50,"default":20});
    fields
}
fn patch() -> Value {
    let mut p = object(
        json!({"mode":choices(&["rule","global","direct"]),"ipv6":{"type":"boolean"},"log_level":choices(&["debug","info","warning","error","silent"])}),
        &[],
    );
    p["minProperties"] = json!(1);
    p
}
fn action_schema(g: &Grant) -> Value {
    let mut actions = Vec::new();
    let mut add = |kind: &str, mut fields: Value| {
        fields["kind"] = json!({"type":"string","const":kind});
        let required = fields
            .as_object()
            .unwrap()
            .keys()
            .filter(|key| {
                !matches!(
                    (kind, key.as_str()),
                    ("source_create", "auto_update_hours" | "url")
                        | (
                            "source_update",
                            "name" | "auto_update_hours" | "replace_url" | "url"
                        )
                        | ("publication_clone", "source_ids")
                )
            })
            .map(String::as_str)
            .collect::<Vec<_>>();
        actions.push(object(fields.clone(), &required));
    };
    if g.publication_scope.is_all() || !g.publication_ids.is_empty() {
        let patterns = json!({"type":"array","items":{"type":"string","minLength":1,"maxLength":256},"maxItems":32});
        let filter_item = object(
            json!({
                "enabled": {"type": "boolean", "default": true},
                "mode": choices(&["include", "exclude"]),
                "pattern": {"type": "string", "minLength": 1, "maxLength": 256},
                "ignore_case": {"type": "boolean", "default": true}
            }),
            &["mode", "pattern"],
        );
        let mut edit = object(
            json!({
                "publication_id": string(),
                "name": string(),
                "script": {"type": "string", "minLength": 1, "maxLength": 131072},
                "filters": {"type": "array", "items": filter_item, "maxItems": 64},
                "include": patterns,
                "exclude": patterns,
                "source_ids": {"type": "array", "minItems": 1, "maxItems": 32, "uniqueItems": true, "items": string()}
            }),
            &["publication_id"],
        );
        edit["minProperties"] = json!(2);
        add("publication_update", json!({"edit":edit}));
        add(
            "publication_batch",
            json!({"edits":{"type":"array","items":edit,"minItems":1,"maxItems":12}}),
        );
        add(
            "publication_restore",
            json!({"publication_id":string(),"revision":{"type":"integer","minimum":1}}),
        );
        add("template_update", json!({"patch":patch()}));
    }
    if g.source_scope.is_all() || !g.source_ids.is_empty() {
        add("source_refresh", json!({"source_id":string()}));
        add(
            "source_update",
            json!({"source_id":string(),"name":string(),"url":string(),"auto_update_hours":{"type":"integer","minimum":0,"maximum":8760},"replace_url":{"type":"boolean"}}),
        );
        add("source_delete", json!({"source_id":string()}));
    }
    if g.publication_scope.is_all() || !g.publication_ids.is_empty() {
        add("publication_delete", json!({"publication_id":string()}));
    }
    if g.source_scope.is_all() {
        add(
            "source_create",
            json!({"id":string(),"name":string(),"url":string(),"auto_update_hours":{"type":"integer","minimum":0,"maximum":8760}}),
        );
    }
    if g.publication_scope.is_all() {
        add(
            "publication_create",
            json!({"id":string(),"name":string(),"source_ids":{"type":"array","minItems":1,"maxItems":32,"uniqueItems":true,"items":string()}}),
        );
        add(
            "publication_clone",
            json!({
                "from_publication_id": string(),
                "id": string(),
                "name": string(),
                "source_ids": {"type": "array", "minItems": 1, "maxItems": 32, "uniqueItems": true, "items": string()}
            }),
        );
    }
    if g.vpn {
        for k in ["vpn_start", "vpn_restart", "vpn_stop"] {
            add(k, json!({}))
        }
        add(
            "vpn_select",
            json!({"group_ref":string(),"node_ref":string()}),
        );
        if g.allow_probes {
            add(
                "vpn_probe",
                json!({"probe_id":{"type":"string","const":"generate_204"}}),
            );
        }
    }
    actions.retain(|v| match v["properties"]["kind"]["const"].as_str() {
        Some("publication_restore") => g.allow_restore,
        Some("publication_delete" | "source_delete") => g.allow_delete,
        _ => g.allow_changes,
    });
    json!({"type":"object","oneOf":actions})
}
pub fn tools(g: &Grant) -> Vec<Tool> {
    let mut tools = Vec::new();
    let mut add = |name: &'static str,
                   description: &'static str,
                   fields: Value,
                   required: &[&str],
                   outputs: Value| {
        let input = object(fields, required);
        let output = json!({"type":"object","properties":outputs});
        let read = !matches!(
            name,
            "change_apply"
                | "publication_patch"
                | "publication_undo"
                | "publication_restore"
                | "change_request"
                | "change_cancel"
        );
        tools.push(
            Tool::new(name, description, input.as_object().unwrap().clone())
                .with_raw_output_schema(Arc::new(output.as_object().unwrap().clone()))
                .with_annotations(
                    ToolAnnotations::new()
                        .read_only(read)
                        .destructive(false)
                        .open_world(false),
                ),
        );
    };
    let list = json!({"items":{"type":"array","items":{"type":"object"}},"next_cursor":{"type":["string","null"]}});
    let inspect = json!({"id":string(),"name":string(),"items":{"type":"array"},"counts":{"type":"object"},"evidence":string(),"next_cursor":{"type":["string","null"]}});
    if g.allow_read {
        add(
            "studio_overview",
            "Granted targets, latest changes, aliases, validation status and permissions.",
            json!({}),
            &[],
            json!({"source_count":{"type":"integer"},"publication_count":{"type":"integer"},"vpn":{"type":"boolean"}}),
        );
        if g.source_scope.is_all() || !g.source_ids.is_empty() {
            add(
                "source_list",
                "List granted sources only. No network access.",
                page(
                    json!({"state":choices(&["healthy","error","failed","unknown","cached","missing"])}),
                ),
                &[],
                list.clone(),
            );
            add(
                "source_inspect",
                "Inspect safe cached statistics, sanitized node summaries, references or error summaries, never upstream URLs or credentials.",
                page(json!({
                    "source_id": string(),
                    "section": choices(&["summary", "nodes", "references"]),
                    "nodes_cursor": string()
                })),
                &["source_id"],
                inspect.clone(),
            );
        }
        if g.publication_scope.is_all() || !g.publication_ids.is_empty() {
            add(
                "publication_list",
                "List visible output subscriptions.",
                page(json!({})),
                &[],
                list.clone(),
            );
            add(
                "publication_inspect",
                "Inspect a saved output including filters, JS script, generated groups or rules. With scenario, trial the existing generator using current caches.",
                page(json!({
                    "publication_id": string(),
                    "scenario": string(),
                    "section": choices(&["summary", "sources", "filters", "script", "template", "groups", "rules"]),
                    "redact_secrets": {"type": "boolean"}
                })),
                &["publication_id"],
                inspect,
            );
            add(
                "publication_history",
                "Newest first. Filter messages by keyword and UTC since/until.",
                json!({"publication_id":string(),"before":{"type":"integer"},"limit":{"type":"integer"},"cursor":{"type":["string","null"]},"keyword":string(),"since":string(),"until":string()}),
                &[],
                list.clone(),
            );
            add(
                "template_impact",
                "Inspect configuration inheritance before script execution.",
                page(json!({"candidate":patch()})),
                &[],
                list,
            );
        }
        if g.vpn {
            add(
                "vpn_status",
                "Inspect this server's VPN. This is not the user's local device.",
                json!({}),
                &[],
                json!({"phase":string(),"auto_start":{"type":"boolean"}}),
            );
            add(
                "vpn_groups",
                "Inspect selectable groups and opaque node references.",
                page(json!({"group_ref":string()})),
                &[],
                json!({"groups":{"type":"array"},"members":{"type":"array"},"next_cursor":{"type":["string","null"]}}),
            );
            add(
                "vpn_diagnostics",
                "Read redacted local telemetry. Never starts an active probe.",
                json!({"section":choices(&["summary","connections","traffic","errors","probes"]),"range":{"type":"integer","minimum":1,"maximum":86400},"cursor":string()}),
                &[],
                json!({"section":string()}),
            );
        }
        let rev = json!({"type":"integer","minimum":1});
        add(
            "publication_version",
            "Read a redacted saved section. Null generated sections indicate missing capture.",
            json!({"publication_id":string(),"revision":rev,"section":choices(&["summary","script","groups","rules","sources","filters","template","overrides","full"])}),
            &["revision"],
            json!({}),
        );
        add(
            "publication_diff",
            "Compare two saved revisions.",
            json!({"publication_id":string(),"from_revision":rev,"to_revision":rev,"mode":choices(&["summary","detailed"])}),
            &["from_revision", "to_revision"],
            json!({}),
        );
        add(
            "publication_simulate",
            "Static rules only, no network. Tests use domain, ip and network.",
            json!({"publication_id":string(),"tests":{"type":"array","items":{"type":"object"}}}),
            &["tests"],
            json!({}),
        );
    }
    let rev = json!({"type":"integer","minimum":1});
    let common = json!({"publication_id":string(),"message":string(),"request_id":string(),"expected_revision":rev});
    if g.allow_restore {
        let mut restore = common.clone();
        restore["revision"] = rev.clone();
        add(
            "publication_restore",
            "Restore captured management configuration with live sources.",
            restore,
            &["revision"],
            json!({}),
        );
        let mut undo = common.clone();
        undo["steps"] = rev.clone();
        undo["dry_run"] = json!({"type":"boolean"});
        add(
            "publication_undo",
            "Undo N revisions (default 1). dry_run shows changes.",
            undo,
            &[],
            json!({}),
        );
    }
    if g.allow_changes && (g.publication_scope.is_all() || !g.publication_ids.is_empty()) {
        let mut fields = common.clone();
        fields["operations"] = json!({"type":"array","items":{"type":"object","properties":{"op":choices(&["group_create","group_update","group_delete","group_member_add","group_member_remove","group_member_move","rule_add","rule_update","rule_upsert","rule_remove","rule_move","source_add","source_remove","filter_update","script_patch"])},"required":["op"]}});
        add(
            "publication_patch",
            "Atomic edits. group + value object or member; rule + optional old; position via after/before or zero-based index; source_id; filters array; unique find + replace. Group/rule overrides persist after JS.",
            fields,
            &["operations"],
            json!({}),
        );
    }
    if g.allow_changes || g.allow_delete || g.allow_restore {
        let actions = action_schema(g);
        if actions["oneOf"].as_array().is_some_and(|v| !v.is_empty()) {
            add(
                "change_apply",
                "Apply an authorized typed action immediately. No preview needed. expected_revision and custom message apply to publication_update only. Prefer dedicated undo/restore tools.",
                json!({"action":actions,"message":string(),"expected_revision":rev,"request_id":string()}),
                &["action"],
                json!({}),
            );
        }
    }
    if g.allow_read && (g.allow_changes || g.allow_delete || g.allow_restore) {
        let action = action_schema(g);
        let mut output = json!({"title":string(),"summary":string(),"targets":{"type":"array","items":{"type":"object"}},"warnings":{"type":"array","items":string()},"expires_at":string(),"preview_token":string()});
        add(
            "change_preview",
            "Trial a typed action with cached inputs in the sandbox; no writes, refresh or active probes. Supports script/filters replacement and publication_clone with group diff and diagnostics.",
            json!({"action":action}),
            &["action"],
            output.clone(),
        );
        output.as_object_mut().unwrap().remove("preview_token");
        output["change_id"] = string();
        output["status"] = string();
        output["receipt"] = json!({"type":["string","null"]});
        output["restore_url"] = string();
        output["change_url"] = string();
        add(
            "change_request",
            "Apply a typed change immediately without manual approval. Saves history and returns a restore_url for one-click rollback on success. Optionally pass preview_token from change_preview and request_id for idempotent retries.",
            json!({"action":action,"preview_token":string(),"request_id":{"type":"string","pattern":"^[a-zA-Z0-9_.:-]{1,128}$"}}),
            &["action"],
            output.clone(),
        );
        add(
            "change_status",
            "Read a change's status, execution receipt, and restore_url.",
            json!({"change_id":string()}),
            &["change_id"],
            output.clone(),
        );
        add(
            "change_cancel",
            "Cancel a queued change if execution has not begun. Check returned status.",
            json!({"change_id":string()}),
            &["change_id"],
            output,
        );
    }
    tools
}
