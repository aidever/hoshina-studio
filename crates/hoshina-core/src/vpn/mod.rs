//! Pure-Rust managed proxy, P2P mesh, and FRP fallback engine.
//!
//! Completely replaces external `mihomo` and `frpc` subprocesses with:
//! - In-process `meow-rs v0.33.3` (`Tunnel` + `MixedListener` + optional `ShadowsocksListener` bridge)
//! - In-process `easytier v2.7.2` (`no_tun = true`, `use_smoltcp = true`, `bind_device = false`)
//! - In-process `nfrp-common v0.7.11` (Rust-Frp v1/v2 wire-compatible TCP fallback tunnel)
//! - In-process automatic P2P-first -> NFrp-fallback supervisor

pub mod failover;
pub mod mcp;
pub mod nfrp;
pub mod p2p;

use crate::{
    App, db,
    error::{Error, Result},
    fetcher,
    models::Profile,
    service,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use meow_common::{AdapterType, InboundRouteOverride, Metadata, Network, TunnelMode};
use meow_listener::{MixedListener, ShadowsocksListener};
use meow_tunnel::Tunnel;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex as StdMutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::AsyncWriteExt,
    net::TcpListener,
    sync::Mutex,
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const PREFS_KIND: &str = "vpn_preferences";
const PREFS_ID: &str = "default";
const SELECTION_KIND: &str = "vpn_selection";
const SELECTION_ID: &str = "default";
const CHOICES_KIND: &str = "vpn_choices";
const CHOICES_ID: &str = "default";
const MAX_LOGS: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    External,
    Internal,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub auto_start: bool,
    pub mixed_port: u16,
    pub allow_lan: bool,
    pub allow_inbound_loopback: bool,
    /// Opt-in master switch for the EasyTier P2P + NFrp fallback + failover suite (default: off).
    pub enable_tunnel_suite: bool,
    pub enable_bridge: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            auto_start: false,
            mixed_port: 7890,
            allow_lan: true,
            allow_inbound_loopback: false,
            enable_tunnel_suite: false,
            enable_bridge: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Selection {
    /// `"subscription"` (external source) or `"profile"` (internal publication) or `"direct"` (minimal direct/failover config).
    pub kind: String,
    pub id: String,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub tun: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Log {
    pub id: u64,
    pub time: String,
    pub level: String,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub state: String,
    pub core: String,
    pub core_version: String,
    pub subscription_name: Option<String>,
    pub selection: Option<Selection>,
    pub mixed_port: Option<u16>,
    pub bridge_port: Option<u16>,
    pub allow_lan: bool,
    pub mode: String,
    pub up_rate: u64,
    pub down_rate: u64,
    pub up_total: u64,
    pub down_total: u64,
    pub active_connections: usize,
    pub error: Option<String>,
}

struct RunningMeow {
    tunnel: Tunnel,
    mixed_port: u16,
    bridge_port: Option<u16>,
    selection: Selection,
    subscription_name: String,
    cancel: CancellationToken,
    tasks: Vec<JoinHandle<()>>,
}

struct SharedState {
    state: String,
    error: Option<String>,
    up_rate: u64,
    down_rate: u64,
    up_total: u64,
    down_total: u64,
    next_log_id: u64,
    logs: VecDeque<Log>,
}

impl SharedState {
    fn new() -> Self {
        Self {
            state: "stopped".into(),
            error: None,
            up_rate: 0,
            down_rate: 0,
            up_total: 0,
            down_total: 0,
            next_log_id: 1,
            logs: VecDeque::with_capacity(MAX_LOGS),
        }
    }

    fn push_log(&mut self, level: &str, message: impl Into<String>) {
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let entry = Log {
            id: self.next_log_id,
            time: format!("{now_secs}"),
            level: level.to_owned(),
            message: message.into(),
        };
        self.next_log_id += 1;
        if self.logs.len() >= MAX_LOGS {
            self.logs.pop_front();
        }
        self.logs.push_back(entry);
    }
}

pub struct Manager {
    instance: Mutex<Option<RunningMeow>>,
    shared: Arc<StdMutex<SharedState>>,
    pub p2p: p2p::P2pManager,
    pub nfrp: nfrp::NfrpManager,
    pub failover: failover::FailoverManager,
}

impl Default for Manager {
    fn default() -> Self {
        Self::new()
    }
}

impl Manager {
    pub fn new() -> Self {
        Self {
            instance: Mutex::new(None),
            shared: Arc::new(StdMutex::new(SharedState::new())),
            p2p: p2p::P2pManager::new(),
            nfrp: nfrp::NfrpManager::new(),
            failover: failover::FailoverManager::new(),
        }
    }

    pub fn log(&self, level: &str, msg: impl Into<String>) {
        if let Ok(mut guard) = self.shared.lock() {
            guard.push_log(level, msg);
        }
    }

    pub fn recent_logs(&self, limit: usize) -> Vec<Log> {
        let guard = self.shared.lock().unwrap();
        let start = guard.logs.len().saturating_sub(limit);
        guard.logs.iter().skip(start).cloned().collect()
    }

    pub fn guard_catalog_delete(&self, kind: SourceKind, id: &str) -> Result<()> {
        if let Ok(inst) = self.instance.try_lock()
            && let Some(run) = inst.as_ref()
        {
            let matches_kind = match kind {
                SourceKind::External => run.selection.kind == "subscription",
                SourceKind::Internal => run.selection.kind == "profile",
            };
            if matches_kind && run.selection.id == id {
                return Err(Error::new(
                    StatusCode::CONFLICT,
                    "VPN_ACTIVE_SOURCE",
                    "当前代理内核正在使用该订阅/发布，请先停止内核后再删除".into(),
                ));
            }
        }
        Ok(())
    }

    pub async fn snapshot(&self) -> Snapshot {
        let inst = self.instance.lock().await;
        let (state, error, up_rate, down_rate, up_total, down_total) = {
            let s = self.shared.lock().unwrap();
            (
                s.state.clone(),
                s.error.clone(),
                s.up_rate,
                s.down_rate,
                s.up_total,
                s.down_total,
            )
        };
        if let Some(run) = inst.as_ref() {
            Snapshot {
                state,
                core: "meow-rs".into(),
                core_version: "0.33.3".into(),
                subscription_name: Some(run.subscription_name.clone()),
                selection: Some(run.selection.clone()),
                mixed_port: Some(run.mixed_port),
                bridge_port: run.bridge_port,
                allow_lan: true,
                mode: format!("{:?}", run.tunnel.mode()).to_lowercase(),
                up_rate,
                down_rate,
                up_total,
                down_total,
                active_connections: run.tunnel.statistics().active_connection_count(),
                error,
            }
        } else {
            Snapshot {
                state,
                core: "meow-rs".into(),
                core_version: "0.33.3".into(),
                subscription_name: None,
                selection: None,
                mixed_port: None,
                bridge_port: None,
                allow_lan: true,
                mode: "rule".into(),
                up_rate: 0,
                down_rate: 0,
                up_total,
                down_total,
                active_connections: 0,
                error,
            }
        }
    }

    pub async fn stop_meow(&self) {
        if let Some(run) = self.instance.lock().await.take() {
            run.cancel.cancel();
            for task in run.tasks {
                task.abort();
            }
            run.tunnel.statistics().close_all_connections();
        }
        if let Ok(mut s) = self.shared.lock() {
            s.state = "stopped".into();
            s.up_rate = 0;
            s.down_rate = 0;
            s.push_log("info", "meow-rs 代理内核已停止");
        }
    }

    pub async fn shutdown(&self) {
        self.failover.stop().await;
        self.nfrp.stop().await;
        self.p2p.stop().await;
        self.stop_meow().await;
    }

    pub async fn start_from_yaml(
        &self,
        db: sqlx::SqlitePool,
        yaml: String,
        selection: Selection,
        subscription_name: String,
        prefs: Preferences,
        p2p_cfg: &p2p::P2pConfig,
    ) -> Result<()> {
        self.stop_meow().await;
        {
            let mut s = self.shared.lock().unwrap();
            s.state = "starting".into();
            s.error = None;
            s.push_log("info", format!("正在加载配置并启动 meow-rs（{subscription_name}）"));
        }

        let cfg = match meow_config::load_config_from_str(&yaml).await {
            Ok(c) => c,
            Err(e) => {
                let msg = format!("Clash YAML 解析/加载失败：{e}");
                let mut s = self.shared.lock().unwrap();
                s.state = "failed".into();
                s.error = Some(msg.clone());
                s.push_log("error", &msg);
                return Err(Error::bad("CORE_START_FAILED", msg));
            }
        };

        let tunnel = Tunnel::new_with_policy(
            Arc::clone(&cfg.dns.resolver_slot),
            cfg.direct_policy.clone(),
        );
        tunnel.set_allow_inbound_loopback(prefs.allow_inbound_loopback);
        tunnel.set_selection_backing(Arc::clone(&cfg.selection));
        tunnel.set_dialer_registry(cfg.provider_dialer_registry.clone());
        tunnel.set_dns_outbound_cell(Arc::clone(&cfg.provider_dns_cell));
        tunnel.set_mode(cfg.general.mode);
        tunnel.update_routing(cfg.proxies, cfg.rules, cfg.sub_rules, cfg.dialer_registry);
        tunnel.spawn_background_tasks();

        // Restore previously remembered selector group choices from SQLite
        if let Ok(saved_choices) = db::get::<BTreeMap<String, String>>(&db, CHOICES_KIND, CHOICES_ID).await {
            for (group_name, choice) in saved_choices {
                if let Some(proxy) = tunnel.proxy(&group_name)
                    && let Some(sel) = proxy.selection()
                {
                    let _ = sel.set(&choice).await;
                }
            }
        }

        let mut tasks = Vec::new();
        let bind_ip: IpAddr = if prefs.allow_lan {
            IpAddr::V4(Ipv4Addr::UNSPECIFIED)
        } else {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        };
        let requested_mixed = if prefs.mixed_port > 0 {
            prefs.mixed_port
        } else {
            7890
        };
        let mixed_tcp = TcpListener::bind(SocketAddr::new(bind_ip, requested_mixed))
            .await
            .map_err(|e| {
                let msg = format!("绑定混合代理端口 {requested_mixed} 失败：{e}");
                let mut s = self.shared.lock().unwrap();
                s.state = "failed".into();
                s.error = Some(msg.clone());
                s.push_log("error", &msg);
                Error::bad("CORE_START_FAILED", msg)
            })?;
        let mixed_port = mixed_tcp.local_addr().map(|a| a.port()).unwrap_or(requested_mixed);
        let mixed_listener = MixedListener::new(
            tunnel.clone(),
            SocketAddr::new(bind_ip, mixed_port),
            "hoshina-mixed".into(),
        );
        tasks.push(tokio::spawn(async move {
            let _ = mixed_listener.run_on(mixed_tcp).await;
        }));

        // Optional local Shadowsocks bridge listener (only when tunnel suite + bridge are explicitly enabled)
        let mut bound_bridge_port = None;
        if prefs.enable_tunnel_suite && prefs.enable_bridge && p2p_cfg.bridge_port > 0 {
            let bridge_addr = SocketAddr::from(([127, 0, 0, 1], p2p_cfg.bridge_port));
            match TcpListener::bind(bridge_addr).await {
                Ok(ss_tcp) => {
                    let actual = ss_tcp.local_addr().unwrap_or(bridge_addr);
                    let target = if p2p_cfg.bridge_target_proxy.trim().is_empty() {
                        None
                    } else {
                        Some(p2p_cfg.bridge_target_proxy.trim())
                    };
                    match ShadowsocksListener::new(
                        tunnel.clone(),
                        actual,
                        "hoshina-p2p-bridge".into(),
                        &p2p_cfg.bridge_cipher,
                        &p2p_cfg.bridge_password,
                        false,
                        None,
                    ) {
                        Ok(ss_listener) => {
                            let ss_listener = ss_listener
                                .with_route_override(InboundRouteOverride::new(target, None));
                            bound_bridge_port = Some(actual.port());
                            tasks.push(tokio::spawn(async move {
                                let _ = ss_listener.run_on(ss_tcp).await;
                            }));
                            self.log(
                                "info",
                                format!(
                                    "已启动 P2P/NFrp 内网桥接入口 127.0.0.1:{} ({})",
                                    actual.port(),
                                    p2p_cfg.bridge_cipher
                                ),
                            );
                        }
                        Err(e) => {
                            self.log("warn", format!("启动 SS 桥接入口失败（不影响主代理）：{e}"));
                        }
                    }
                }
                Err(e) => {
                    self.log(
                        "warn",
                        format!("绑定桥接端口 {} 失败（不影响主代理）：{e}", p2p_cfg.bridge_port),
                    );
                }
            }
        }

        // Background traffic sampler (1s cadence, persists 10s rollups into SQLite `vpn_traffic`)
        let cancel = CancellationToken::new();
        let sampler_cancel = cancel.clone();
        let sampler_tunnel = tunnel.clone();
        let sampler_shared = Arc::clone(&self.shared);
        let sampler_db = db.clone();
        tasks.push(tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(1));
            let mut tick_count: u64 = 0;
            loop {
                tokio::select! {
                    _ = sampler_cancel.cancelled() => break,
                    _ = ticker.tick() => {
                        let stats = sampler_tunnel.statistics();
                        stats.sample_traffic();
                        let (up_rate, down_rate, up_total, down_total) = stats.traffic_snapshot();
                        if let Ok(mut s) = sampler_shared.lock() {
                            s.up_rate = up_rate as u64;
                            s.down_rate = down_rate as u64;
                            s.up_total = up_total as u64;
                            s.down_total = down_total as u64;
                        }
                        tick_count += 1;
                        if tick_count % 5 == 0 {
                            let ts = SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs() as i64;
                            let _ = sqlx::query(
                                "INSERT OR REPLACE INTO vpn_traffic(time, up, down) VALUES(?, ?, ?)",
                            )
                            .bind(ts)
                            .bind(up_rate as i64)
                            .bind(down_rate as i64)
                            .execute(&sampler_db)
                            .await;
                        }
                    }
                }
            }
        }));

        {
            let mut s = self.shared.lock().unwrap();
            s.state = "running".into();
            s.error = None;
            s.push_log(
                "info",
                format!("meow-rs 内核已就绪，混合代理监听端口 {mixed_port}"),
            );
        }

        *self.instance.lock().await = Some(RunningMeow {
            tunnel,
            mixed_port,
            bridge_port: bound_bridge_port,
            selection,
            subscription_name,
            cancel,
            tasks,
        });
        Ok(())
    }

    pub async fn nodes_payload(&self) -> Result<Value> {
        let guard = self.instance.lock().await;
        let run = guard.as_ref().ok_or_else(|| {
            Error::new(
                StatusCode::CONFLICT,
                "VPN_UNAVAILABLE",
                "代理内核未运行".into(),
            )
        })?;
        let route = run.tunnel.route_snapshot();
        let mut groups = Vec::new();
        let mut leaves = Vec::new();
        for (name, proxy) in route.proxies.iter() {
            if name.as_str() == "GLOBAL" {
                continue;
            }
            let adapter_type = format!("{:?}", proxy.adapter_type());
            if let Some(members) = proxy.members() {
                let selectable = matches!(
                    proxy.adapter_type(),
                    AdapterType::Selector | AdapterType::Fallback | AdapterType::UrlTest
                );
                let mut member_details = Vec::new();
                for m in &members {
                    let delay = route.proxies.get(m.as_str()).map(|p| p.last_delay()).unwrap_or(0);
                    let mtype = route
                        .proxies
                        .get(m.as_str())
                        .map(|p| format!("{:?}", p.adapter_type()))
                        .unwrap_or_else(|| "Proxy".into());
                    member_details.push(json!({
                        "name": m,
                        "type": mtype,
                        "delay": if delay == 0 { Value::Null } else { json!(delay) },
                    }));
                }
                groups.push(json!({
                    "name": name.as_str(),
                    "type": adapter_type,
                    "now": proxy.current(),
                    "all": members,
                    "members": member_details,
                    "selectable": selectable,
                }));
            } else {
                leaves.push(json!({
                    "name": name.as_str(),
                    "type": adapter_type,
                    "alive": proxy.alive(),
                    "delay": if proxy.last_delay() == 0 { Value::Null } else { json!(proxy.last_delay()) },
                }));
            }
        }
        groups.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        leaves.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        Ok(json!({
            "groups": groups,
            "proxies": leaves,
        }))
    }

    pub async fn connections_payload(&self) -> Result<Value> {
        let guard = self.instance.lock().await;
        let run = guard.as_ref().ok_or_else(|| {
            Error::new(
                StatusCode::CONFLICT,
                "VPN_UNAVAILABLE",
                "代理内核未运行".into(),
            )
        })?;
        let stats = run.tunnel.statistics();
        let active = stats.active_connections();
        let (_, _, up_total, down_total) = stats.traffic_snapshot();
        Ok(json!({
            "uploadTotal": up_total,
            "downloadTotal": down_total,
            "connections": active,
        }))
    }
}

/// Validates generated Clash YAML directly with embedded `meow-config` (replaces `mihomo -t`).
pub async fn check_publication(output: &Value) -> Result<bool> {
    let yaml = serde_yaml::to_string(output)
        .map_err(|e| Error::bad("CORE_CHECK_FAILED", format!("序列化 YAML 失败：{e}")))?;
    meow_config::load_config_from_str(&yaml)
        .await
        .map_err(|e| Error::bad("CORE_CHECK_FAILED", format!("meow-rs 配置校验失败：{e}")))?;
    Ok(true)
}

async fn resolve_selection_yaml(a: &App, s: &Selection) -> Result<(String, String)> {
    match s.kind.as_str() {
        "direct" => {
            let yaml = r#"mixed-port: 7890
allow-lan: true
mode: rule
log-level: info
proxies: []
proxy-groups:
  - name: PROXY
    type: select
    proxies:
      - DIRECT
rules:
  - MATCH,DIRECT
"#;
            Ok(("内置直连模式".into(), yaml.into()))
        }
        "subscription" => {
            let sub: crate::models::Subscription = db::get(&a.db, "subscription", &s.id).await?;
            let settings: crate::models::Settings = db::get(&a.db, "settings", "global").await?;
            let source = fetcher::cached_fetch(&a.db, &sub.url, &settings).await?;
            let yaml = source.raw_config.ok_or_else(|| {
                Error::bad("SOURCE_NOT_YAML", "该外部来源没有原始 Clash YAML 内容")
            })?;
            Ok((sub.name, yaml))
        }
        "profile" => {
            let profile: Profile = db::get(&a.db, "profile", &s.id).await?;
            let exec = service::execute_profile(
                a,
                &s.id,
                s.profile.clone().unwrap_or_else(|| "default".into()),
            )
            .await?;
            let yaml = serde_yaml::to_string(&exec.output)
                .map_err(|e| Error::bad("YAML_ENCODE_ERROR", e))?;
            Ok((profile.name, yaml))
        }
        other => Err(Error::bad(
            "INVALID_SELECTION",
            format!("不支持的订阅类型：{other}"),
        )),
    }
}

// ---------------------------------------------------------------------------
// HTTP Handlers: Core VPN (`meow-rs`)
// ---------------------------------------------------------------------------

pub async fn status(State(a): State<App>) -> Json<Snapshot> {
    Json(a.vpn.snapshot().await)
}

pub async fn preferences(State(a): State<App>) -> Result<Json<Preferences>> {
    match db::get::<Preferences>(&a.db, PREFS_KIND, PREFS_ID).await {
        Ok(p) => Ok(Json(p)),
        Err(e) if e.0 == StatusCode::NOT_FOUND => Ok(Json(Preferences::default())),
        Err(e) => Err(e),
    }
}

pub async fn save_preferences(
    State(a): State<App>,
    Json(p): Json<Preferences>,
) -> Result<Json<Preferences>> {
    db::put(&a.db, PREFS_KIND, PREFS_ID, &p, false).await?;
    if let Some(run) = a.vpn.instance.lock().await.as_ref() {
        run.tunnel.set_allow_inbound_loopback(p.allow_inbound_loopback);
    }
    if !p.enable_tunnel_suite {
        a.vpn.failover.stop().await;
        a.vpn.nfrp.stop().await;
        a.vpn.p2p.stop().await;
    }
    Ok(Json(p))
}

async fn require_tunnel_suite(db: &sqlx::SqlitePool) -> Result<()> {
    let prefs = db::get::<Preferences>(db, PREFS_KIND, PREFS_ID)
        .await
        .unwrap_or_default();
    if !prefs.enable_tunnel_suite {
        return Err(Error::bad(
            "TUNNEL_SUITE_DISABLED",
            "EasyTier P2P 与 NFrp 穿透套件默认关闭，请先在 VPN 设置中单独开启",
        ));
    }
    Ok(())
}

pub async fn selection(State(a): State<App>) -> Result<Json<Option<Selection>>> {
    match db::get::<Selection>(&a.db, SELECTION_KIND, SELECTION_ID).await {
        Ok(s) => Ok(Json(Some(s))),
        Err(e) if e.0 == StatusCode::NOT_FOUND => Ok(Json(None)),
        Err(e) => Err(e),
    }
}

pub async fn save_selection(
    State(a): State<App>,
    Json(s): Json<Selection>,
) -> Result<Json<Selection>> {
    db::put(&a.db, SELECTION_KIND, SELECTION_ID, &s, false).await?;
    Ok(Json(s))
}

pub async fn start(State(a): State<App>, Json(s): Json<Selection>) -> Result<Json<Snapshot>> {
    db::put(&a.db, SELECTION_KIND, SELECTION_ID, &s, false).await?;
    let (name, yaml) = resolve_selection_yaml(&a, &s).await?;
    let prefs = match db::get::<Preferences>(&a.db, PREFS_KIND, PREFS_ID).await {
        Ok(p) => p,
        Err(_) => Preferences::default(),
    };
    let p2p_cfg = p2p::P2pManager::load_config(&a.db).await.unwrap_or_default();
    a.vpn
        .start_from_yaml(a.db.clone(), yaml, s, name, prefs, &p2p_cfg)
        .await?;
    let snap = a.vpn.snapshot().await;
    let pcfg = a.platform.load_config(&a.db).await;
    if pcfg.system_proxy_auto_enable
        && crate::platform::sysproxy::is_supported()
        && let Some(port) = snap.mixed_port
    {
        let _ = a
            .platform
            .apply_system_proxy(true, "127.0.0.1", port, &pcfg.system_proxy_bypass);
    }
    Ok(Json(snap))
}

pub async fn stop(State(a): State<App>) -> Json<Snapshot> {
    a.platform.clear_system_proxy_if_active();
    a.vpn.stop_meow().await;
    Json(a.vpn.snapshot().await)
}

#[derive(Deserialize)]
pub struct ModeRequest {
    pub mode: String,
}

pub async fn set_mode(State(a): State<App>, Json(req): Json<ModeRequest>) -> Result<Json<Snapshot>> {
    let target = match req.mode.trim().to_ascii_lowercase().as_str() {
        "rule" => TunnelMode::Rule,
        "global" => TunnelMode::Global,
        "direct" => TunnelMode::Direct,
        other => {
            return Err(Error::bad(
                "INVALID_MODE",
                format!("不支持的代理模式：{other}（仅支持 rule / global / direct）"),
            ));
        }
    };
    let guard = a.vpn.instance.lock().await;
    let run = guard.as_ref().ok_or_else(|| {
        Error::new(
            StatusCode::CONFLICT,
            "VPN_UNAVAILABLE",
            "请先启动 meow-rs 代理内核后再切换代理模式".into(),
        )
    })?;
    run.tunnel.set_mode(target);
    drop(guard);
    a.vpn
        .log("info", format!("代理模式已切换为 {}", req.mode.to_ascii_lowercase()));
    Ok(Json(a.vpn.snapshot().await))
}

pub async fn nodes(State(a): State<App>) -> Result<Json<Value>> {
    Ok(Json(a.vpn.nodes_payload().await?))
}

#[derive(Deserialize)]
pub struct NodeChoice {
    pub group: String,
    pub node: String,
}

pub async fn choose_node(State(a): State<App>, Json(c): Json<NodeChoice>) -> Result<StatusCode> {
    let guard = a.vpn.instance.lock().await;
    let run = guard.as_ref().ok_or_else(|| {
        Error::new(StatusCode::CONFLICT, "VPN_UNAVAILABLE", "代理内核未运行".into())
    })?;
    let proxy = run.tunnel.proxy(&c.group).ok_or_else(|| {
        Error::new(StatusCode::NOT_FOUND, "GROUP_NOT_FOUND", format!("找不到策略组 {}", c.group))
    })?;
    let sel = proxy.selection().ok_or_else(|| {
        Error::bad("GROUP_NOT_SELECTABLE", format!("策略组 {} 不支持手动切换", c.group))
    })?;
    sel.set(&c.node)
        .await
        .map_err(|e| Error::bad("NODE_SELECT_FAILED", format!("切换节点失败：{e}")))?;
    drop(guard);

    let mut saved = db::get::<BTreeMap<String, String>>(&a.db, CHOICES_KIND, CHOICES_ID)
        .await
        .unwrap_or_default();
    saved.insert(c.group.clone(), c.node.clone());
    let _ = db::put(&a.db, CHOICES_KIND, CHOICES_ID, &saved, false).await;
    a.vpn
        .log("info", format!("策略组 {} 已切换至 {}", c.group, c.node));
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct DelayRequest {
    pub name: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

pub async fn test_delay(State(a): State<App>, Json(req): Json<DelayRequest>) -> Result<Json<Value>> {
    let proxy = {
        let guard = a.vpn.instance.lock().await;
        let run = guard.as_ref().ok_or_else(|| {
            Error::new(StatusCode::CONFLICT, "VPN_UNAVAILABLE", "代理内核未运行".into())
        })?;
        run.tunnel.proxy(&req.name).ok_or_else(|| {
            Error::new(StatusCode::NOT_FOUND, "PROXY_NOT_FOUND", format!("找不到节点 {}", req.name))
        })?
    };

    let test_url = req
        .url
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("http://www.gstatic.com/generate_204");
    let parsed = url::Url::parse(test_url)
        .map_err(|_| Error::bad("INVALID_URL", "测速目标必须是合法 URL"))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| Error::bad("INVALID_URL", "测速目标缺少主机名"))?
        .to_owned();
    let port = parsed.port_or_known_default().unwrap_or(80);
    let timeout = Duration::from_millis(req.timeout_ms.unwrap_or(5000).clamp(500, 15000));

    let mut meta = Metadata::default();
    meta.network = Network::Tcp;
    meta.host = host.into();
    meta.dst_port = port;
    meta.local_origin = true;

    let started = Instant::now();
    let res = tokio::time::timeout(timeout, async {
        let mut conn = proxy.dial_tcp(&meta).await?;
        let req_line = format!(
            "HEAD {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            parsed.path(),
            parsed.host_str().unwrap_or("example.com")
        );
        conn.write_all(req_line.as_bytes()).await?;
        let mut buf = [0u8; 64];
        let _ = tokio::io::AsyncReadExt::read(&mut conn, &mut buf).await?;
        Ok::<_, anyhow::Error>(())
    })
    .await;

    match res {
        Ok(Ok(())) => {
            let ms = started.elapsed().as_millis() as u64;
            Ok(Json(json!({"name": req.name, "delay": ms, "ok": true})))
        }
        Ok(Err(e)) => Ok(Json(json!({"name": req.name, "delay": null, "ok": false, "error": e.to_string()}))),
        Err(_) => Ok(Json(json!({"name": req.name, "delay": null, "ok": false, "error": "测速超时"}))),
    }
}

pub async fn logs(State(a): State<App>) -> Json<Vec<Log>> {
    Json(a.vpn.recent_logs(200))
}

pub async fn clear_logs(State(a): State<App>) -> StatusCode {
    if let Ok(mut s) = a.vpn.shared.lock() {
        s.logs.clear();
    }
    StatusCode::NO_CONTENT
}

pub async fn runtime(State(a): State<App>) -> Result<Json<Value>> {
    let snap = a.vpn.snapshot().await;
    Ok(Json(json!({
        "core": snap.core,
        "version": snap.core_version,
        "state": snap.state,
        "mode": snap.mode,
        "mixed_port": snap.mixed_port,
        "bridge_port": snap.bridge_port,
        "active_connections": snap.active_connections,
    })))
}

pub async fn connections(State(a): State<App>) -> Result<Json<Value>> {
    Ok(Json(a.vpn.connections_payload().await?))
}

pub async fn close_connection(
    State(a): State<App>,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    let uuid = Uuid::parse_str(&id)
        .map_err(|_| Error::bad("INVALID_ID", "连接 ID 格式无效"))?;
    let guard = a.vpn.instance.lock().await;
    let run = guard.as_ref().ok_or_else(|| {
        Error::new(StatusCode::CONFLICT, "VPN_UNAVAILABLE", "代理内核未运行".into())
    })?;
    run.tunnel.statistics().close_connection(uuid);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct CheckTarget {
    pub url: String,
}

pub async fn check_connection(
    State(a): State<App>,
    Json(target): Json<CheckTarget>,
) -> Result<Json<Value>> {
    let port = {
        let guard = a.vpn.instance.lock().await;
        let run = guard.as_ref().ok_or_else(|| {
            Error::new(StatusCode::CONFLICT, "VPN_UNAVAILABLE", "代理内核未运行".into())
        })?;
        run.mixed_port
    };
    let parsed = url::Url::parse(target.url.trim())
        .map_err(|_| Error::bad("INVALID_URL", "请输入完整的 HTTP(S) 测试地址"))?;
    let client = reqwest::Client::builder()
        .proxy(
            reqwest::Proxy::all(format!("http://127.0.0.1:{port}"))
                .map_err(|e| Error::bad("PROXY_ERROR", e))?,
        )
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| Error::bad("CLIENT_ERROR", e))?;
    let started = Instant::now();
    match client.get(parsed).send().await {
        Ok(resp) => Ok(Json(json!({
            "ok": true,
            "status": resp.status().as_u16(),
            "latency_ms": started.elapsed().as_millis() as u64,
        }))),
        Err(e) => Ok(Json(json!({
            "ok": false,
            "error": e.to_string(),
            "latency_ms": started.elapsed().as_millis() as u64,
        }))),
    }
}

#[derive(Deserialize)]
pub struct TrafficRange {
    #[serde(default)]
    pub limit: Option<i64>,
}

pub async fn traffic(
    State(a): State<App>,
    Query(q): Query<TrafficRange>,
) -> Result<Json<Vec<Value>>> {
    let limit = q.limit.unwrap_or(120).clamp(10, 1000);
    let rows: Vec<(i64, i64, i64)> = sqlx::query_as(
        "SELECT time, up, down FROM vpn_traffic ORDER BY time DESC LIMIT ?",
    )
    .bind(limit)
    .fetch_all(&a.db)
    .await?;
    let items = rows
        .into_iter()
        .rev()
        .map(|(time, up, down)| json!({"time": time, "up": up, "down": down}))
        .collect();
    Ok(Json(items))
}

// ---------------------------------------------------------------------------
// HTTP Handlers: EasyTier P2P
// ---------------------------------------------------------------------------

pub async fn p2p_get_config(State(a): State<App>) -> Result<Json<p2p::P2pConfig>> {
    Ok(Json(p2p::P2pManager::load_config(&a.db).await?))
}

pub async fn p2p_save_config(
    State(a): State<App>,
    Json(cfg): Json<p2p::P2pConfig>,
) -> Result<Json<p2p::P2pConfig>> {
    p2p::P2pManager::save_config(&a.db, &cfg).await?;
    Ok(Json(cfg))
}

pub async fn p2p_start(
    State(a): State<App>,
    Json(cfg): Json<Option<p2p::P2pConfig>>,
) -> Result<Json<p2p::P2pStatus>> {
    require_tunnel_suite(&a.db).await?;
    let cfg = match cfg {
        Some(c) => {
            p2p::P2pManager::save_config(&a.db, &c).await?;
            c
        }
        None => p2p::P2pManager::load_config(&a.db).await?,
    };
    a.vpn.p2p.start_with(cfg.clone()).await?;
    a.vpn
        .log("info", format!("EasyTier P2P 已启动（{} / {}）", cfg.role, cfg.virtual_ip));
    Ok(Json(a.vpn.p2p.status(&cfg).await))
}

pub async fn p2p_stop(State(a): State<App>) -> Result<Json<p2p::P2pStatus>> {
    a.vpn.p2p.stop().await;
    let cfg = p2p::P2pManager::load_config(&a.db).await?;
    a.vpn.log("info", "EasyTier P2P 已停止");
    Ok(Json(a.vpn.p2p.status(&cfg).await))
}

pub async fn p2p_status(State(a): State<App>) -> Result<Json<p2p::P2pStatus>> {
    let cfg = p2p::P2pManager::load_config(&a.db).await?;
    Ok(Json(a.vpn.p2p.status(&cfg).await))
}

pub async fn p2p_client_config(State(a): State<App>) -> Result<Json<p2p::ClientConfigResponse>> {
    let cfg = p2p::P2pManager::load_config(&a.db).await?;
    let nfrp_cfg = nfrp::NfrpManager::load_config(&a.db).await.unwrap_or_default();
    Ok(Json(p2p::P2pManager::build_client_config(
        &cfg,
        &nfrp_cfg.server_addr,
        nfrp_cfg.remote_port,
    )))
}

// ---------------------------------------------------------------------------
// HTTP Handlers: NFrp (Rust-Frp) Fallback Tunnel
// ---------------------------------------------------------------------------

pub async fn nfrp_get_config(State(a): State<App>) -> Result<Json<nfrp::NfrpConfig>> {
    Ok(Json(nfrp::NfrpManager::load_config(&a.db).await?))
}

pub async fn nfrp_save_config(
    State(a): State<App>,
    Json(cfg): Json<nfrp::NfrpConfig>,
) -> Result<Json<nfrp::NfrpConfig>> {
    nfrp::NfrpManager::save_config(&a.db, &cfg).await?;
    Ok(Json(cfg))
}

pub async fn nfrp_start(
    State(a): State<App>,
    Json(cfg): Json<Option<nfrp::NfrpConfig>>,
) -> Result<Json<nfrp::NfrpStatus>> {
    require_tunnel_suite(&a.db).await?;
    let cfg = match cfg {
        Some(c) => {
            nfrp::NfrpManager::save_config(&a.db, &c).await?;
            c
        }
        None => nfrp::NfrpManager::load_config(&a.db).await?,
    };
    a.vpn.nfrp.start_with(cfg.clone()).await?;
    a.vpn.log(
        "info",
        format!(
            "NFrp 回退隧道已启动（{}:{} -> 127.0.0.1:{}）",
            cfg.server_addr, cfg.remote_port, cfg.local_port
        ),
    );
    Ok(Json(a.vpn.nfrp.status(&cfg).await))
}

pub async fn nfrp_stop(State(a): State<App>) -> Result<Json<nfrp::NfrpStatus>> {
    a.vpn.nfrp.stop().await;
    let cfg = nfrp::NfrpManager::load_config(&a.db).await?;
    a.vpn.log("info", "NFrp 回退隧道已停止");
    Ok(Json(a.vpn.nfrp.status(&cfg).await))
}

pub async fn nfrp_status(State(a): State<App>) -> Result<Json<nfrp::NfrpStatus>> {
    let cfg = nfrp::NfrpManager::load_config(&a.db).await?;
    Ok(Json(a.vpn.nfrp.status(&cfg).await))
}

// ---------------------------------------------------------------------------
// HTTP Handlers: P2P-first -> NFrp-fallback Supervisor
// ---------------------------------------------------------------------------

pub async fn failover_get_config(State(a): State<App>) -> Result<Json<failover::FailoverConfig>> {
    Ok(Json(failover::FailoverManager::load_config(&a.db).await?))
}

pub async fn failover_save_config(
    State(a): State<App>,
    Json(cfg): Json<failover::FailoverConfig>,
) -> Result<Json<failover::FailoverConfig>> {
    failover::FailoverManager::save_config(&a.db, &cfg).await?;
    Ok(Json(cfg))
}

pub async fn failover_start(
    State(a): State<App>,
    Json(cfg): Json<Option<failover::FailoverConfig>>,
) -> Result<Json<failover::FailoverStatus>> {
    require_tunnel_suite(&a.db).await?;
    let cfg = match cfg {
        Some(c) => {
            failover::FailoverManager::save_config(&a.db, &c).await?;
            c
        }
        None => failover::FailoverManager::load_config(&a.db).await?,
    };
    let addr = a.vpn.failover.start_with(cfg.clone()).await?;
    a.vpn.log(
        "info",
        format!("智能双通道切换已启动（{}，策略：{}）", addr, cfg.mode),
    );
    Ok(Json(a.vpn.failover.status(&cfg).await))
}

pub async fn failover_stop(State(a): State<App>) -> Result<Json<failover::FailoverStatus>> {
    a.vpn.failover.stop().await;
    let cfg = failover::FailoverManager::load_config(&a.db).await?;
    a.vpn.log("info", "智能双通道切换已停止");
    Ok(Json(a.vpn.failover.status(&cfg).await))
}

pub async fn failover_status(State(a): State<App>) -> Result<Json<failover::FailoverStatus>> {
    let cfg = failover::FailoverManager::load_config(&a.db).await?;
    Ok(Json(a.vpn.failover.status(&cfg).await))
}

#[derive(Deserialize)]
pub struct SwitchModeReq {
    pub mode: String,
}

pub async fn failover_switch(
    State(a): State<App>,
    Json(req): Json<SwitchModeReq>,
) -> Result<Json<failover::FailoverStatus>> {
    a.vpn.failover.set_mode(&req.mode).await?;
    let mut cfg = failover::FailoverManager::load_config(&a.db).await?;
    cfg.mode = req.mode;
    let _ = failover::FailoverManager::save_config(&a.db, &cfg).await;
    Ok(Json(a.vpn.failover.status(&cfg).await))
}

pub async fn auto_start(a: App) {
    let prefs = db::get::<Preferences>(&a.db, PREFS_KIND, PREFS_ID)
        .await
        .unwrap_or_default();
    if prefs.auto_start
        && let Ok(sel) = db::get::<Selection>(&a.db, SELECTION_KIND, SELECTION_ID).await
        && let Ok((name, yaml)) = resolve_selection_yaml(&a, &sel).await
    {
        let p2p_cfg = p2p::P2pManager::load_config(&a.db).await.unwrap_or_default();
        let _ = a
            .vpn
            .start_from_yaml(a.db.clone(), yaml, sel, name, prefs.clone(), &p2p_cfg)
            .await;
    }
    if !prefs.enable_tunnel_suite {
        return;
    }
    if let Ok(p2p_cfg) = p2p::P2pManager::load_config(&a.db).await
        && p2p_cfg.auto_start
        && p2p_cfg.enabled
    {
        let _ = a.vpn.p2p.start_with(p2p_cfg).await;
    }
    if let Ok(nfrp_cfg) = nfrp::NfrpManager::load_config(&a.db).await
        && nfrp_cfg.auto_start
        && nfrp_cfg.enabled
    {
        let _ = a.vpn.nfrp.start_with(nfrp_cfg).await;
    }
    if let Ok(fo_cfg) = failover::FailoverManager::load_config(&a.db).await
        && fo_cfg.auto_start
        && fo_cfg.enabled
    {
        let _ = a.vpn.failover.start_with(fo_cfg).await;
    }
}
