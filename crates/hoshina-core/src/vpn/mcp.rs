//! MCP query, scope check, preview, and execution handlers for the embedded pure-Rust VPN engine.

use crate::{
    App,
    error::{Error, Result},
};
use axum::http::StatusCode;
use serde_json::{Value, json};

pub async fn query(app: &App, name: &str, args: Value) -> Result<Value> {
    match name {
        "vpn_status" => {
            let snap = app.vpn.snapshot().await;
            let p2p_cfg = super::p2p::P2pManager::load_config(&app.db)
                .await
                .unwrap_or_default();
            let p2p = app.vpn.p2p.status(&p2p_cfg).await;
            let nfrp_cfg = super::nfrp::NfrpManager::load_config(&app.db)
                .await
                .unwrap_or_default();
            let nfrp = app.vpn.nfrp.status(&nfrp_cfg).await;
            let failover_cfg = super::failover::FailoverManager::load_config(&app.db)
                .await
                .unwrap_or_default();
            let failover = app.vpn.failover.status(&failover_cfg).await;
            Ok(json!({
                "core": "meow-rs",
                "vpn": snap,
                "p2p": p2p,
                "nfrp": nfrp,
                "failover": failover,
            }))
        }
        "vpn_groups" => {
            let group_filter = args.get("group").and_then(Value::as_str);
            let data = app.vpn.nodes_payload().await?;
            let mut groups = data["groups"].as_array().cloned().unwrap_or_default();
            if let Some(target) = group_filter {
                groups.retain(|g| g.get("name").and_then(Value::as_str) == Some(target));
            }
            Ok(json!({
                "groups": groups,
                "total": groups.len(),
            }))
        }
        "vpn_diagnostics" => {
            let snap = app.vpn.snapshot().await;
            let conns = app
                .vpn
                .connections_payload()
                .await
                .unwrap_or_else(|_| json!({"connections": []}));
            let logs = app.vpn.recent_logs(40);
            Ok(json!({
                "status": snap,
                "active_connections": conns["connections"].as_array().map_or(0, Vec::len),
                "recent_logs": logs,
            }))
        }
        _ => Err(Error::new(
            StatusCode::BAD_REQUEST,
            "UNKNOWN_TOOL",
            format!("Unsupported VPN MCP tool: {name}"),
        )),
    }
}

pub async fn required(_app: &App, action: &Value) -> Result<(Vec<String>, Vec<String>)> {
    let mut sources = Vec::new();
    let mut publications = Vec::new();
    if let Some(kind) = action.get("source_kind").and_then(Value::as_str)
        && let Some(id) = action.get("source_id").and_then(Value::as_str)
    {
        if kind == "external" || kind == "subscription" {
            sources.push(id.to_owned());
        } else if kind == "internal" || kind == "profile" {
            publications.push(id.to_owned());
        }
    }
    Ok((sources, publications))
}

pub async fn preview(app: &App, action: Value) -> Result<Value> {
    let (sources, publications) = required(app, &action).await?;
    let kind = action
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("vpn_action");
    let snap = app.vpn.snapshot().await;
    Ok(json!({
        "action_label": kind,
        "summary": format!("将对内嵌 meow-rs 内核执行 {kind}（当前状态：{}）", snap.state),
        "warnings": [],
        "required_source_ids": sources,
        "required_publication_ids": publications,
        "expect": snap.state,
    }))
}

pub async fn execute(app: &App, action: Value, _expect: &str) -> Result<Value> {
    let kind = action
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match kind {
        "vpn_stop" => {
            app.vpn.stop_meow().await;
            Ok(json!({
                "status": "succeeded",
                "receipt": "已停止内嵌 meow-rs 内核",
            }))
        }
        "vpn_select" => {
            let group = action
                .get("group")
                .and_then(Value::as_str)
                .ok_or_else(|| Error::bad("INVALID_ARGS", "缺少 group"))?;
            let node = action
                .get("node")
                .and_then(Value::as_str)
                .ok_or_else(|| Error::bad("INVALID_ARGS", "缺少 node"))?;
            super::choose_node(
                axum::extract::State(app.clone()),
                axum::Json(super::NodeChoice {
                    group: group.to_owned(),
                    node: node.to_owned(),
                }),
            )
            .await?;
            Ok(json!({
                "status": "succeeded",
                "receipt": format!("已将策略组 {group} 切换为 {node}"),
            }))
        }
        "vpn_start" | "vpn_restart" => {
            let sel = if let Some(id) = action.get("source_id").and_then(Value::as_str) {
                let raw_kind = action
                    .get("source_kind")
                    .and_then(Value::as_str)
                    .unwrap_or("profile");
                let kind = if raw_kind == "external" || raw_kind == "subscription" {
                    "subscription"
                } else {
                    "profile"
                };
                super::Selection {
                    kind: kind.to_owned(),
                    id: id.to_owned(),
                    profile: action
                        .get("profile")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    tun: false,
                }
            } else {
                super::Selection {
                    kind: "direct".into(),
                    id: "direct".into(),
                    profile: None,
                    tun: false,
                }
            };
            let _ = super::start(axum::extract::State(app.clone()), axum::Json(sel)).await?;
            Ok(json!({
                "status": "succeeded",
                "receipt": "已启动内嵌 meow-rs 内核",
            }))
        }
        other => Ok(json!({
            "status": "failed",
            "receipt": format!("不支持的 VPN 操作：{other}"),
        })),
    }
}
