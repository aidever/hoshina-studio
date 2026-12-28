//! Automatic P2P-first -> NFrp-fallback dual-path TCP relay & health supervisor.
//!
//! Runs on the external client (macOS/Windows/Linux/Android) and exposes a local
//! loopback TCP entrypoint (`127.0.0.1:<listen_port>`):
//! - In `auto` mode, probes the EasyTier P2P target (either direct virtual IP
//!   via EasyTier's local SOCKS5 portal or direct TCP) every 5 seconds.
//! - When P2P is reachable, all connections flow over P2P (high speed, zero relay).
//! - When P2P fails, traffic transparently fails over to the configured NFrp
//!   public TCP endpoint so home/intranet access never drops.
//! - Users can also manually lock `mode` to `"auto" | "p2p" | "nfrp"`.

use crate::{
    db,
    error::{Error, Result},
};
use serde::{Deserialize, Serialize};
use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Mutex,
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

pub const CONFIG_KIND: &str = "failover_config";
pub const CONFIG_ID: &str = "default";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct FailoverConfig {
    pub enabled: bool,
    pub auto_start: bool,
    /// `"auto"` (P2P preferred, auto-fallback to NFrp), `"p2p"`, or `"nfrp"`.
    pub mode: String,
    /// Local loopback TCP port this relay listens on (for `meow-rs` or Clash to dial).
    pub listen_port: u16,
    /// EasyTier local SOCKS5 portal port (if > 0, P2P dials `p2p_target` through this SOCKS5 portal).
    pub p2p_socks5_port: u16,
    /// Target host:port inside EasyTier mesh (e.g. `10.144.144.1:18388`).
    pub p2p_target: String,
    /// NFrp public fallback endpoint `host:port` (e.g. `frp.example.com:18388`).
    pub nfrp_target: String,
    /// Health probe interval in seconds (minimum 3s).
    pub probe_interval_secs: u64,
}

impl Default for FailoverConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_start: false,
            mode: "auto".into(),
            listen_port: 18390,
            p2p_socks5_port: 10808,
            p2p_target: "10.144.144.1:18388".into(),
            nfrp_target: String::new(),
            probe_interval_secs: 5,
        }
    }
}

impl FailoverConfig {
    pub fn validate(&self) -> Result<()> {
        if !matches!(self.mode.as_str(), "auto" | "p2p" | "nfrp") {
            return Err(Error::bad(
                "FAILOVER_INVALID_CONFIG",
                "切换策略必须是 auto、p2p 或 nfrp",
            ));
        }
        if self.listen_port == 0 {
            return Err(Error::bad("FAILOVER_INVALID_CONFIG", "本地监听端口不能为 0"));
        }
        if self.p2p_target.trim().is_empty() && self.nfrp_target.trim().is_empty() {
            return Err(Error::bad(
                "FAILOVER_INVALID_CONFIG",
                "P2P 目标地址和 NFrp 回退地址不能同时为空",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FailoverStatus {
    pub state: String,
    pub mode: String,
    pub active_path: String,
    pub listen_addr: Option<String>,
    pub p2p_healthy: bool,
    pub p2p_latency_ms: Option<u64>,
    pub nfrp_healthy: bool,
    pub nfrp_latency_ms: Option<u64>,
    pub switches: u64,
    pub connections_total: u64,
    pub last_error: Option<String>,
}

struct SharedState {
    mode: Mutex<String>,
    active_path: Mutex<String>,
    p2p_healthy: Mutex<bool>,
    p2p_latency_ms: Mutex<Option<u64>>,
    nfrp_healthy: Mutex<bool>,
    nfrp_latency_ms: Mutex<Option<u64>>,
    last_error: Mutex<Option<String>>,
    switches: AtomicU64,
    connections_total: AtomicU64,
}

impl SharedState {
    fn new() -> Self {
        Self {
            mode: Mutex::new("auto".into()),
            active_path: Mutex::new("stopped".into()),
            p2p_healthy: Mutex::new(false),
            p2p_latency_ms: Mutex::new(None),
            nfrp_healthy: Mutex::new(false),
            nfrp_latency_ms: Mutex::new(None),
            last_error: Mutex::new(None),
            switches: AtomicU64::new(0),
            connections_total: AtomicU64::new(0),
        }
    }
}

struct RunningFailover {
    listen_addr: SocketAddr,
    cancel: CancellationToken,
    tasks: Vec<JoinHandle<()>>,
}

pub struct FailoverManager {
    running: Mutex<Option<RunningFailover>>,
    shared: Arc<SharedState>,
}

impl Default for FailoverManager {
    fn default() -> Self {
        Self::new()
    }
}

impl FailoverManager {
    pub fn new() -> Self {
        Self {
            running: Mutex::new(None),
            shared: Arc::new(SharedState::new()),
        }
    }

    pub async fn load_config(db: &sqlx::SqlitePool) -> Result<FailoverConfig> {
        match db::get::<FailoverConfig>(db, CONFIG_KIND, CONFIG_ID).await {
            Ok(cfg) => Ok(cfg),
            Err(e) if e.0 == axum::http::StatusCode::NOT_FOUND => {
                let cfg = FailoverConfig::default();
                db::put(db, CONFIG_KIND, CONFIG_ID, &cfg, false).await?;
                Ok(cfg)
            }
            Err(e) => Err(e),
        }
    }

    pub async fn save_config(db: &sqlx::SqlitePool, cfg: &FailoverConfig) -> Result<()> {
        if cfg.enabled {
            cfg.validate()?;
        }
        db::put(db, CONFIG_KIND, CONFIG_ID, cfg, false).await
    }

    pub async fn set_mode(&self, mode: &str) -> Result<()> {
        if !matches!(mode, "auto" | "p2p" | "nfrp") {
            return Err(Error::bad(
                "FAILOVER_INVALID_CONFIG",
                "切换策略必须是 auto、p2p 或 nfrp",
            ));
        }
        *self.shared.mode.lock().await = mode.to_owned();
        if mode == "p2p" || mode == "nfrp" {
            let mut active = self.shared.active_path.lock().await;
            if *active != mode && *active != "stopped" {
                self.shared.switches.fetch_add(1, Ordering::Relaxed);
                *active = mode.to_owned();
            }
        }
        Ok(())
    }

    pub async fn start_with(&self, cfg: FailoverConfig) -> Result<SocketAddr> {
        cfg.validate()?;
        self.stop().await;

        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], cfg.listen_port)))
            .await
            .map_err(|e| {
                Error::bad(
                    "FAILOVER_BIND_ERROR",
                    format!("绑定智能切换端口 {} 失败：{e}", cfg.listen_port),
                )
            })?;
        let listen_addr = listener.local_addr().map_err(|e| {
            Error::bad("FAILOVER_BIND_ERROR", format!("读取监听地址失败：{e}"))
        })?;

        *self.shared.mode.lock().await = cfg.mode.clone();
        *self.shared.active_path.lock().await = "probing".into();
        *self.shared.last_error.lock().await = None;

        let cancel = CancellationToken::new();
        let probe_cancel = cancel.clone();
        let probe_cfg = cfg.clone();
        let probe_shared = Arc::clone(&self.shared);
        let probe_task = tokio::spawn(async move {
            run_probe_loop(probe_cfg, probe_cancel, probe_shared).await;
        });

        let accept_cancel = cancel.clone();
        let accept_cfg = cfg.clone();
        let accept_shared = Arc::clone(&self.shared);
        let accept_task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = accept_cancel.cancelled() => break,
                    accepted = listener.accept() => {
                        let Ok((mut inbound, _)) = accepted else { continue };
                        let conn_cfg = accept_cfg.clone();
                        let conn_shared = Arc::clone(&accept_shared);
                        tokio::spawn(async move {
                            conn_shared.connections_total.fetch_add(1, Ordering::Relaxed);
                            if let Ok((mut outbound, used_path)) = dial_best_path(&conn_cfg, &conn_shared).await {
                                let mut active = conn_shared.active_path.lock().await;
                                if *active != used_path {
                                    if *active == "p2p" || *active == "nfrp" {
                                        conn_shared.switches.fetch_add(1, Ordering::Relaxed);
                                    }
                                    *active = used_path;
                                }
                                drop(active);
                                let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
                                let _ = outbound.shutdown().await;
                            }
                        });
                    }
                }
            }
        });

        *self.running.lock().await = Some(RunningFailover {
            listen_addr,
            cancel,
            tasks: vec![probe_task, accept_task],
        });
        Ok(listen_addr)
    }

    pub async fn stop(&self) {
        if let Some(running) = self.running.lock().await.take() {
            running.cancel.cancel();
            for task in running.tasks {
                task.abort();
            }
        }
        *self.shared.active_path.lock().await = "stopped".into();
        *self.shared.p2p_healthy.lock().await = false;
        *self.shared.nfrp_healthy.lock().await = false;
    }

    pub async fn status(&self, saved: &FailoverConfig) -> FailoverStatus {
        let guard = self.running.lock().await;
        let running = guard.is_some();
        let listen_addr = guard.as_ref().map(|r| r.listen_addr.to_string());
        drop(guard);
        FailoverStatus {
            state: if running { "running" } else { "stopped" }.into(),
            mode: if running {
                self.shared.mode.lock().await.clone()
            } else {
                saved.mode.clone()
            },
            active_path: self.shared.active_path.lock().await.clone(),
            listen_addr,
            p2p_healthy: *self.shared.p2p_healthy.lock().await,
            p2p_latency_ms: *self.shared.p2p_latency_ms.lock().await,
            nfrp_healthy: *self.shared.nfrp_healthy.lock().await,
            nfrp_latency_ms: *self.shared.nfrp_latency_ms.lock().await,
            switches: self.shared.switches.load(Ordering::Relaxed),
            connections_total: self.shared.connections_total.load(Ordering::Relaxed),
            last_error: self.shared.last_error.lock().await.clone(),
        }
    }
}

async fn run_probe_loop(
    cfg: FailoverConfig,
    cancel: CancellationToken,
    shared: Arc<SharedState>,
) {
    let interval = Duration::from_secs(cfg.probe_interval_secs.max(3));
    loop {
        let p2p_res = probe_p2p(&cfg).await;
        let nfrp_res = probe_nfrp(&cfg).await;

        *shared.p2p_healthy.lock().await = p2p_res.is_ok();
        *shared.p2p_latency_ms.lock().await = p2p_res.as_ref().ok().copied();
        *shared.nfrp_healthy.lock().await = nfrp_res.is_ok();
        *shared.nfrp_latency_ms.lock().await = nfrp_res.as_ref().ok().copied();

        let mode = shared.mode.lock().await.clone();
        let next = match mode.as_str() {
            "p2p" => {
                if p2p_res.is_ok() { "p2p" } else { "down" }
            }
            "nfrp" => {
                if nfrp_res.is_ok() { "nfrp" } else { "down" }
            }
            _ => {
                if p2p_res.is_ok() {
                    "p2p"
                } else if nfrp_res.is_ok() {
                    "nfrp"
                } else {
                    "down"
                }
            }
        };

        let mut active = shared.active_path.lock().await;
        if *active != next {
            if *active == "p2p" || *active == "nfrp" {
                shared.switches.fetch_add(1, Ordering::Relaxed);
            }
            *active = next.to_owned();
        }
        drop(active);

        if next == "down" {
            let err_msg = format!(
                "P2P: {}; NFrp: {}",
                p2p_res.err().unwrap_or_else(|| "ok".into()),
                nfrp_res.err().unwrap_or_else(|| "ok".into())
            );
            *shared.last_error.lock().await = Some(err_msg);
        } else {
            *shared.last_error.lock().await = None;
        }

        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = tokio::time::sleep(interval) => {}
        }
    }
}

async fn dial_best_path(
    cfg: &FailoverConfig,
    shared: &Arc<SharedState>,
) -> std::result::Result<(TcpStream, String), String> {
    let mode = shared.mode.lock().await.clone();
    match mode.as_str() {
        "p2p" => dial_p2p(cfg).await.map(|s| (s, "p2p".into())),
        "nfrp" => dial_nfrp(cfg).await.map(|s| (s, "nfrp".into())),
        _ => match dial_p2p(cfg).await {
            Ok(stream) => Ok((stream, "p2p".into())),
            Err(p2p_err) => match dial_nfrp(cfg).await {
                Ok(stream) => Ok((stream, "nfrp".into())),
                Err(nfrp_err) => Err(format!("P2P({p2p_err}) & NFrp({nfrp_err}) 均不可用")),
            },
        },
    }
}

async fn probe_p2p(cfg: &FailoverConfig) -> std::result::Result<u64, String> {
    let start = Instant::now();
    let mut s = dial_p2p(cfg).await?;
    let _ = s.shutdown().await;
    Ok(start.elapsed().as_millis() as u64)
}

async fn probe_nfrp(cfg: &FailoverConfig) -> std::result::Result<u64, String> {
    let start = Instant::now();
    let mut s = dial_nfrp(cfg).await?;
    let _ = s.shutdown().await;
    Ok(start.elapsed().as_millis() as u64)
}

async fn dial_p2p(cfg: &FailoverConfig) -> std::result::Result<TcpStream, String> {
    let target = cfg.p2p_target.trim();
    if target.is_empty() {
        return Err("未配置 P2P 目标".into());
    }
    if cfg.p2p_socks5_port > 0 {
        let portal = SocketAddr::from(([127, 0, 0, 1], cfg.p2p_socks5_port));
        let mut s = tokio::time::timeout(Duration::from_secs(3), TcpStream::connect(portal))
            .await
            .map_err(|_| "P2P SOCKS5 门户连接超时".to_owned())?
            .map_err(|e| format!("P2P SOCKS5 门户不可达: {e}"))?;
        socks5_connect(&mut s, target).await?;
        Ok(s)
    } else {
        tokio::time::timeout(Duration::from_secs(3), TcpStream::connect(target))
            .await
            .map_err(|_| "P2P 目标连接超时".to_owned())?
            .map_err(|e| format!("P2P 目标不可达: {e}"))
    }
}

async fn dial_nfrp(cfg: &FailoverConfig) -> std::result::Result<TcpStream, String> {
    let target = cfg.nfrp_target.trim();
    if target.is_empty() {
        return Err("未配置 NFrp 回退目标".into());
    }
    tokio::time::timeout(Duration::from_secs(4), TcpStream::connect(target))
        .await
        .map_err(|_| "NFrp 回退地址连接超时".to_owned())?
        .map_err(|e| format!("NFrp 回退不可达: {e}"))
}

async fn socks5_connect(stream: &mut TcpStream, target: &str) -> std::result::Result<(), String> {
    let (host, port_str) = target
        .rsplit_once(':')
        .ok_or_else(|| format!("目标地址格式错误: {target}"))?;
    let port: u16 = port_str
        .parse()
        .map_err(|_| format!("目标端口无效: {port_str}"))?;

    stream
        .write_all(&[0x05, 0x01, 0x00])
        .await
        .map_err(|e| format!("SOCKS5 握手写失败: {e}"))?;
    let mut greet = [0u8; 2];
    tokio::time::timeout(Duration::from_secs(3), stream.read_exact(&mut greet))
        .await
        .map_err(|_| "SOCKS5 握手超时".to_owned())?
        .map_err(|e| format!("SOCKS5 握手读失败: {e}"))?;
    if greet != [0x05, 0x00] {
        return Err("SOCKS5 门户拒绝无认证连接".into());
    }

    let mut req = vec![0x05, 0x01, 0x00];
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        req.push(0x01);
        req.extend_from_slice(&ip.octets());
    } else {
        let bytes = host.as_bytes();
        if bytes.len() > 255 {
            return Err("目标域名过长".into());
        }
        req.push(0x03);
        req.push(bytes.len() as u8);
        req.extend_from_slice(bytes);
    }
    req.extend_from_slice(&port.to_be_bytes());
    stream
        .write_all(&req)
        .await
        .map_err(|e| format!("SOCKS5 CONNECT 写失败: {e}"))?;

    let mut head = [0u8; 4];
    tokio::time::timeout(Duration::from_secs(4), stream.read_exact(&mut head))
        .await
        .map_err(|_| "SOCKS5 CONNECT 响应超时".to_owned())?
        .map_err(|e| format!("SOCKS5 CONNECT 读失败: {e}"))?;
    if head[0] != 0x05 || head[1] != 0x00 {
        return Err(format!("SOCKS5 代理拨号失败，错误码 {}", head[1]));
    }
    let addr_len = match head[3] {
        0x01 => 4usize,
        0x04 => 16usize,
        0x03 => {
            let mut l = [0u8; 1];
            stream
                .read_exact(&mut l)
                .await
                .map_err(|e| format!("SOCKS5 读域名长度失败: {e}"))?;
            l[0] as usize
        }
        _ => return Err("SOCKS5 响应地址类型未知".into()),
    };
    let mut skip = vec![0u8; addr_len + 2];
    stream
        .read_exact(&mut skip)
        .await
        .map_err(|e| format!("SOCKS5 读绑定地址失败: {e}"))?;
    Ok(())
}
