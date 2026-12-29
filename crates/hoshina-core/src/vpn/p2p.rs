//! Embedded EasyTier v2.7.2 P2P mesh engine (`no_tun = true`, pure userspace smoltcp).
//!
//! Supports both:
//! - **Exit-Node mode** (home / intranet host): joins EasyTier P2P mesh with
//!   public STUN/relays and forwards inbound virtual-IP TCP traffic to the
//!   local embedded `meow-rs` Shadowsocks bridge listener (`127.0.0.1:<port>`).
//! - **Client mode** (laptop / phone outside): joins the same EasyTier P2P
//!   network and exposes a local SOCKS5/TCP portal (`127.0.0.1:<socks5_port>`)
//!   reaching the home exit node's virtual IP with zero root/TUN permissions.

use crate::{
    db,
    error::{Error, Result},
};
use easytier::{
    common::config::{ConfigLoader as _, FlagsPatch, NetworkIdentity, PeerConfig, TomlConfig},
    instance::factory::{NativeCoreInstance, create_native_instance},
};
use serde::{Deserialize, Serialize};
use std::{net::Ipv4Addr, sync::Arc};
use tokio::sync::Mutex;

pub const CONFIG_KIND: &str = "p2p_config";
pub const CONFIG_ID: &str = "default";

/// Legacy EasyTier public server domains whose DNS records now return NXDOMAIN.
const DEAD_LEGACY_PEER_HOSTS: &[&str] = &["public.easytier.top", "public.easytier.cn"];

pub fn is_dead_legacy_peer(raw: &str) -> bool {
    url::Url::parse(raw.trim())
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
        .is_some_and(|h| DEAD_LEGACY_PEER_HOSTS.contains(&h.as_str()))
}

pub fn parse_peers_list(raw: &str) -> Vec<String> {
    raw.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .map(str::trim)
        .filter(|s| !s.is_empty() && !is_dead_legacy_peer(s))
        .map(ToOwned::to_owned)
        .collect()
}

pub fn env_public_peers() -> Option<Vec<String>> {
    let raw = std::env::var("EASYTIER_PEERS").ok()?;
    let peers = parse_peers_list(&raw);
    if peers.is_empty() { None } else { Some(peers) }
}

fn sanitize_public_peers(peers: &mut Vec<String>) -> usize {
    let before = peers.len();
    peers.retain(|p| {
        let trimmed = p.trim();
        !trimmed.is_empty() && !is_dead_legacy_peer(trimmed)
    });
    for p in peers.iter_mut() {
        *p = p.trim().to_owned();
    }
    before.saturating_sub(peers.len())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct P2pConfig {
    pub enabled: bool,
    pub auto_start: bool,
    /// `"exit_node"` (home server exposing bridge) or `"client"` (external device connecting home).
    pub role: String,
    pub hostname: String,
    pub network_name: String,
    pub network_secret: String,
    pub virtual_ip: String,
    /// Virtual IP of the home exit node (used in client mode and client config generation).
    pub target_virtual_ip: String,
    pub listen_port: u16,
    pub public_peers: Vec<String>,
    /// Local SOCKS5 portal port in client mode (0 = disabled).
    pub client_socks5_port: u16,
    /// Shadowsocks bridge cipher/password/port used when bridging into `meow-rs`.
    pub bridge_port: u16,
    pub bridge_cipher: String,
    pub bridge_password: String,
    /// Optional target proxy or group inside `meow-rs` (empty = follow rules).
    pub bridge_target_proxy: String,
    /// Whether to also enable `no_tun = true` (always recommended; TUN requires root).
    pub no_tun: bool,
}

impl Default for P2pConfig {
    fn default() -> Self {
        let rand_suffix: u32 = rand::random::<u32>() % 9000 + 1000;
        let secret_bytes: [u8; 12] = rand::random();
        let secret: String = secret_bytes.iter().map(|b| format!("{b:02x}")).collect();
        let pass_bytes: [u8; 12] = rand::random();
        let pass: String = pass_bytes.iter().map(|b| format!("{b:02x}")).collect();
        Self {
            enabled: false,
            auto_start: false,
            role: "exit_node".into(),
            hostname: format!("hoshina-{rand_suffix}"),
            network_name: format!("hoshina-net-{rand_suffix}"),
            network_secret: secret,
            virtual_ip: "10.144.144.1".into(),
            target_virtual_ip: "10.144.144.1".into(),
            listen_port: 11010,
            public_peers: env_public_peers().unwrap_or_default(),
            client_socks5_port: 10808,
            bridge_port: 18388,
            bridge_cipher: "aes-128-gcm".into(),
            bridge_password: pass,
            bridge_target_proxy: String::new(),
            no_tun: true,
        }
    }
}

impl P2pConfig {
    pub fn validate(&self) -> Result<()> {
        if self.network_name.trim().is_empty() {
            return Err(Error::bad("P2P_INVALID_CONFIG", "网络名称不能为空"));
        }
        if self.network_secret.trim().len() < 4 {
            return Err(Error::bad("P2P_INVALID_CONFIG", "网络密钥至少需要 4 位"));
        }
        let ip_only = self.virtual_ip.split('/').next().unwrap_or("").trim();
        ip_only
            .parse::<Ipv4Addr>()
            .map_err(|_| Error::bad("P2P_INVALID_CONFIG", "虚拟 IP 格式无效（例如 10.144.144.1）"))?;
        if !self.target_virtual_ip.trim().is_empty() {
            let tip = self.target_virtual_ip.split('/').next().unwrap_or("").trim();
            tip.parse::<Ipv4Addr>().map_err(|_| {
                Error::bad("P2P_INVALID_CONFIG", "目标节点虚拟 IP 格式无效")
            })?;
        }
        if !matches!(self.role.as_str(), "exit_node" | "client") {
            return Err(Error::bad(
                "P2P_INVALID_CONFIG",
                "角色必须是 exit_node 或 client",
            ));
        }
        for peer in &self.public_peers {
            let trimmed = peer.trim();
            if !trimmed.is_empty() && url::Url::parse(trimmed).is_err() {
                return Err(Error::bad(
                    "P2P_INVALID_CONFIG",
                    format!("中继/STUN 节点地址无效：{trimmed}"),
                ));
            }
        }
        Ok(())
    }

    pub fn ipv4_only(&self) -> &str {
        self.virtual_ip.split('/').next().unwrap_or("10.144.144.1").trim()
    }

    pub fn cidr_string(&self) -> String {
        if self.virtual_ip.contains('/') {
            self.virtual_ip.trim().to_owned()
        } else {
            format!("{}/24", self.virtual_ip.trim())
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PeerStatus {
    pub hostname: String,
    pub ipv4: String,
    pub cost: i32,
    pub latency_ms: f64,
    pub tunnel_proto: String,
    pub nat_type: String,
    pub is_p2p: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct P2pStatus {
    pub state: String,
    pub role: String,
    pub hostname: String,
    pub virtual_ip: String,
    pub network_name: String,
    pub listen_port: u16,
    pub bridge_port: u16,
    pub client_socks5_port: u16,
    pub peers: Vec<PeerStatus>,
    pub p2p_connected: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClientConfigResponse {
    pub easytier_cli: String,
    pub clash_proxy_yaml: String,
    pub failover_group_yaml: String,
    pub summary: String,
}

struct RunningNode {
    instance: Arc<NativeCoreInstance>,
    config: P2pConfig,
}

pub struct P2pManager {
    running: Mutex<Option<RunningNode>>,
    last_error: Mutex<Option<String>>,
}

impl Default for P2pManager {
    fn default() -> Self {
        Self::new()
    }
}

impl P2pManager {
    pub fn new() -> Self {
        Self {
            running: Mutex::new(None),
            last_error: Mutex::new(None),
        }
    }

    pub async fn load_config(db: &sqlx::SqlitePool) -> Result<P2pConfig> {
        match db::get::<P2pConfig>(db, CONFIG_KIND, CONFIG_ID).await {
            Ok(mut cfg) => {
                let removed = sanitize_public_peers(&mut cfg.public_peers);
                if cfg.public_peers.is_empty()
                    && let Some(env_peers) = env_public_peers()
                {
                    cfg.public_peers = env_peers;
                }
                if removed > 0 {
                    tracing::warn!(
                        removed,
                        "pruned defunct EasyTier public peer(s) (public.easytier.top/cn); configure EASYTIER_PEERS or custom public_peers if NAT traversal is needed"
                    );
                }
                Ok(cfg)
            }
            Err(e) if e.0 == axum::http::StatusCode::NOT_FOUND => {
                let cfg = P2pConfig::default();
                db::put(db, CONFIG_KIND, CONFIG_ID, &cfg, false).await?;
                Ok(cfg)
            }
            Err(e) => Err(e),
        }
    }

    pub async fn save_config(db: &sqlx::SqlitePool, cfg: &P2pConfig) -> Result<()> {
        let mut clean = cfg.clone();
        sanitize_public_peers(&mut clean.public_peers);
        clean.validate()?;
        db::put(db, CONFIG_KIND, CONFIG_ID, &clean, false).await
    }

    pub async fn start_with(&self, mut cfg: P2pConfig) -> Result<()> {
        let removed = sanitize_public_peers(&mut cfg.public_peers);
        if removed > 0 {
            tracing::warn!(
                removed,
                "ignored defunct EasyTier public peer(s) (public.easytier.top/cn)"
            );
        }
        if cfg.public_peers.is_empty()
            && let Some(env_peers) = env_public_peers()
        {
            cfg.public_peers = env_peers;
        }
        cfg.validate()?;
        self.stop().await;

        if cfg.public_peers.is_empty() {
            tracing::warn!(
                listen_port = cfg.listen_port,
                "EasyTier starting without external peers; set EASYTIER_PEERS or configure public_peers with an active public/self-hosted EasyTier peer for NAT traversal"
            );
        }

        let toml_cfg = TomlConfig::default();
        toml_cfg.set_inst_name(cfg.hostname.clone());
        toml_cfg.set_hostname(Some(cfg.hostname.clone()));
        let parsed_cidr = cfg
            .cidr_string()
            .parse()
            .map_err(|e| Error::bad("P2P_INVALID_CONFIG", format!("虚拟 IP 解析失败：{e}")))?;
        toml_cfg.set_ipv4(Some(parsed_cidr));
        toml_cfg.set_dhcp(false);
        toml_cfg.set_network_identity(NetworkIdentity::new(
            cfg.network_name.clone(),
            cfg.network_secret.clone(),
        ));

        let mut peer_cfgs = Vec::new();
        for raw in &cfg.public_peers {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let uri = url::Url::parse(trimmed).map_err(|e| {
                Error::bad("P2P_INVALID_CONFIG", format!("无效中继节点 {trimmed}: {e}"))
            })?;
            peer_cfgs.push(PeerConfig {
                uri,
                peer_public_key: None,
            });
        }
        toml_cfg.set_peers(peer_cfgs);

        if cfg.listen_port > 0 {
            let mut listeners = Vec::new();
            if let Ok(u) = url::Url::parse(&format!("tcp://0.0.0.0:{}", cfg.listen_port)) {
                listeners.push(u);
            }
            if let Ok(u) = url::Url::parse(&format!("udp://0.0.0.0:{}", cfg.listen_port)) {
                listeners.push(u);
            }
            toml_cfg.set_listeners(listeners);
        } else {
            toml_cfg.set_listeners(Vec::new());
        }

        if cfg.role == "client" && cfg.client_socks5_port > 0 {
            let portal = url::Url::parse(&format!("socks5://127.0.0.1:{}", cfg.client_socks5_port))
                .map_err(|e| Error::bad("P2P_INVALID_CONFIG", e))?;
            toml_cfg.set_socks5_portal(Some(portal));
        }

        // Critical for no_tun + unprivileged containers/Android + loopback tests:
        // disable physical NIC binding when no_tun is active.
        toml_cfg.patch_flags(FlagsPatch {
            no_tun: Some(cfg.no_tun),
            use_smoltcp: Some(cfg.no_tun),
            enable_encryption: Some(true),
            bind_device: Some(!cfg.no_tun),
            ..Default::default()
        });

        let instance = create_native_instance(toml_cfg).map_err(|e| {
            let msg = format!("创建 EasyTier 实例失败：{e}");
            Error::bad("P2P_START_ERROR", msg)
        })?;

        if let Err(e) = instance.start().await {
            let msg = format!("启动 EasyTier 节点失败：{e}");
            *self.last_error.lock().await = Some(msg.clone());
            return Err(Error::bad("P2P_START_ERROR", msg));
        }

        *self.last_error.lock().await = None;
        *self.running.lock().await = Some(RunningNode {
            instance,
            config: cfg,
        });
        Ok(())
    }

    pub async fn stop(&self) {
        if let Some(node) = self.running.lock().await.take() {
            node.instance.stop().await;
        }
    }

    pub async fn is_running(&self) -> bool {
        self.running.lock().await.is_some()
    }

    pub async fn status(&self, saved: &P2pConfig) -> P2pStatus {
        let err = self.last_error.lock().await.clone();
        let guard = self.running.lock().await;
        if let Some(node) = guard.as_ref() {
            let routes = node.instance.route_snapshots().await;
            let peer_snaps = node.instance.peer_snapshots().await;
            let my_peer_id = node.instance.peer_id();
            let mut conn_map = std::collections::HashMap::new();
            for p in peer_snaps {
                conn_map.insert(p.peer_id, p);
            }
            let mut peers = Vec::new();
            let mut p2p_connected = false;
            for route in routes {
                if route.peer_id == my_peer_id {
                    continue;
                }
                let ip = route
                    .ipv4_addr
                    .as_ref()
                    .and_then(|a| a.address.as_ref())
                    .map(|addr| Ipv4Addr::from(addr.addr).to_string())
                    .unwrap_or_default();
                let is_p2p = route.cost <= 1;
                if is_p2p {
                    p2p_connected = true;
                }
                let mut latency_ms = route.path_latency as f64;
                let mut tunnel_proto = if is_p2p { "p2p" } else { "relay" }.to_owned();
                if let Some(ps) = conn_map.get(&route.peer_id) {
                    for c in &ps.conns {
                        if let Some(st) = &c.stats
                            && st.latency_us > 0
                        {
                            latency_ms = st.latency_us as f64 / 1000.0;
                        }
                        if let Some(t) = &c.tunnel {
                            tunnel_proto = t.tunnel_type.clone();
                        }
                    }
                }
                peers.push(PeerStatus {
                    hostname: route.hostname,
                    ipv4: ip,
                    cost: route.cost,
                    latency_ms,
                    tunnel_proto,
                    nat_type: route
                        .stun_info
                        .as_ref()
                        .map(|s| format!("{:?}", s.udp_nat_type))
                        .unwrap_or_else(|| "unknown".into()),
                    is_p2p,
                });
            }
            P2pStatus {
                state: "running".into(),
                role: node.config.role.clone(),
                hostname: node.config.hostname.clone(),
                virtual_ip: node.config.ipv4_only().to_owned(),
                network_name: node.config.network_name.clone(),
                listen_port: node.config.listen_port,
                bridge_port: node.config.bridge_port,
                client_socks5_port: node.config.client_socks5_port,
                peers,
                p2p_connected,
                error: err,
            }
        } else {
            P2pStatus {
                state: if err.is_some() { "failed" } else { "stopped" }.into(),
                role: saved.role.clone(),
                hostname: saved.hostname.clone(),
                virtual_ip: saved.ipv4_only().to_owned(),
                network_name: saved.network_name.clone(),
                listen_port: saved.listen_port,
                bridge_port: saved.bridge_port,
                client_socks5_port: saved.client_socks5_port,
                peers: Vec::new(),
                p2p_connected: false,
                error: err,
            }
        }
    }

    pub fn build_client_config(cfg: &P2pConfig, frp_host: &str, frp_port: u16) -> ClientConfigResponse {
        let peers_flags = cfg
            .public_peers
            .iter()
            .filter(|s| !s.trim().is_empty())
            .map(|p| format!("-p {}", p.trim()))
            .collect::<Vec<_>>()
            .join(" ");

        let easytier_cli = format!(
            "easytier-core --no-tun --use-smoltcp --bind-device=false --network-name {} --network-secret {} -d --socks5-portal socks5://127.0.0.1:{} {}",
            cfg.network_name, cfg.network_secret, cfg.client_socks5_port, peers_flags
        );

        let target_ip = if cfg.target_virtual_ip.trim().is_empty() {
            cfg.ipv4_only()
        } else {
            cfg.target_virtual_ip.split('/').next().unwrap_or(cfg.ipv4_only()).trim()
        };

        let clash_proxy_yaml = format!(
            "proxies:\n  - name: \"Home-P2P\"\n    type: ss\n    server: {target_ip}\n    port: {port}\n    cipher: {cipher}\n    password: \"{pass}\"\n    udp: true\n  - name: \"Home-FRP-Fallback\"\n    type: ss\n    server: {frp_host}\n    port: {frp_port}\n    cipher: {cipher}\n    password: \"{pass}\"\n    udp: true\n",
            port = cfg.bridge_port,
            cipher = cfg.bridge_cipher,
            pass = cfg.bridge_password,
            frp_host = if frp_host.trim().is_empty() {
                "your-frps-domain.example.com"
            } else {
                frp_host.trim()
            },
            frp_port = if frp_port == 0 { 18388 } else { frp_port },
        );

        let failover_group_yaml = "proxy-groups:\n  - name: \"Home-Auto\"\n    type: fallback\n    proxies:\n      - Home-P2P\n      - Home-FRP-Fallback\n    url: http://www.gstatic.com/generate_204\n    interval: 30\n".to_owned();

        let summary = format!(
            "P2P 网络 `{}` -> 内网节点 `{}:{}` (cipher: {})，失败自动回退 NFrp",
            cfg.network_name, target_ip, cfg.bridge_port, cfg.bridge_cipher
        );

        ClientConfigResponse {
            easytier_cli,
            clash_proxy_yaml,
            failover_group_yaml,
            summary,
        }
    }
}
