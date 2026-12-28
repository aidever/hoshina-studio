//! Embedded Rust-Frp (`nfrp-common v0.7.11`) TCP fallback tunnel engine.
//!
//! Connects directly to an official Go `frps` or `nfrp-server` over frp wire
//! protocol v1 or v2, registers a TCP proxy forwarding to the local embedded
//! `meow-rs` bridge (`127.0.0.1:<local_port>`), answers `ReqWorkConn` work
//! streams concurrently, sends keepalive pings, and automatically reconnects
//! with backoff when the control connection drops.

use crate::{
    db,
    error::{Error, Result},
};
use nfrp_common::{
    frp::{
        WireVersion, conn,
        msg::{FrpMessage, NewProxy, NfrpCaps},
        stream::BoxStream,
    },
    security::Credential,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::AsyncWriteExt,
    net::TcpStream,
    sync::Mutex,
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

pub const CONFIG_KIND: &str = "nfrp_config";
pub const CONFIG_ID: &str = "default";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct NfrpConfig {
    pub enabled: bool,
    pub auto_start: bool,
    /// `frps` / `nfrp-server` host or IP.
    pub server_addr: String,
    /// `frps` control port (usually 7000).
    pub server_port: u16,
    pub token: String,
    /// `"v1"` (default, compatible with official Go frps) or `"v2"`.
    pub wire_version: String,
    pub proxy_name: String,
    /// Public TCP port exposed on `frps`.
    pub remote_port: u16,
    /// Local target port to forward to (defaults to the meow-rs bridge port).
    pub local_port: u16,
    pub client_id: String,
}

impl Default for NfrpConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_start: false,
            server_addr: String::new(),
            server_port: 7000,
            token: String::new(),
            wire_version: "v1".into(),
            proxy_name: "hoshina-home-fallback".into(),
            remote_port: 18388,
            local_port: 18388,
            client_id: "hoshina-frpc".into(),
        }
    }
}

impl NfrpConfig {
    pub fn validate(&self) -> Result<()> {
        if self.server_addr.trim().is_empty() {
            return Err(Error::bad("NFRP_INVALID_CONFIG", "FRP 服务端地址不能为空"));
        }
        if self.server_port == 0 {
            return Err(Error::bad("NFRP_INVALID_CONFIG", "FRP 服务端端口无效"));
        }
        if self.remote_port == 0 || self.local_port == 0 {
            return Err(Error::bad("NFRP_INVALID_CONFIG", "远端或本地转发端口不能为 0"));
        }
        if !matches!(self.wire_version.as_str(), "v1" | "v2") {
            return Err(Error::bad(
                "NFRP_INVALID_CONFIG",
                "协议版本仅支持 v1 或 v2",
            ));
        }
        if self.proxy_name.trim().is_empty() {
            return Err(Error::bad("NFRP_INVALID_CONFIG", "代理名称不能为空"));
        }
        Ok(())
    }

    pub fn version(&self) -> WireVersion {
        if self.wire_version == "v2" {
            WireVersion::V2
        } else {
            WireVersion::V1
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NfrpStatus {
    pub state: String,
    pub server: String,
    pub wire_version: String,
    pub proxy_name: String,
    pub remote_port: u16,
    pub local_port: u16,
    pub run_id: Option<String>,
    pub work_conns_served: u64,
    pub reconnects: u64,
    pub error: Option<String>,
}

struct SharedState {
    state: Mutex<String>,
    run_id: Mutex<Option<String>>,
    error: Mutex<Option<String>>,
    work_conns_served: AtomicU64,
    reconnects: AtomicU64,
}

impl SharedState {
    fn new() -> Self {
        Self {
            state: Mutex::new("stopped".into()),
            run_id: Mutex::new(None),
            error: Mutex::new(None),
            work_conns_served: AtomicU64::new(0),
            reconnects: AtomicU64::new(0),
        }
    }
}

struct RunningClient {
    config: NfrpConfig,
    cancel: CancellationToken,
    task: JoinHandle<()>,
}

pub struct NfrpManager {
    running: Mutex<Option<RunningClient>>,
    shared: Arc<SharedState>,
}

impl Default for NfrpManager {
    fn default() -> Self {
        Self::new()
    }
}

impl NfrpManager {
    pub fn new() -> Self {
        Self {
            running: Mutex::new(None),
            shared: Arc::new(SharedState::new()),
        }
    }

    pub async fn load_config(db: &sqlx::SqlitePool) -> Result<NfrpConfig> {
        match db::get::<NfrpConfig>(db, CONFIG_KIND, CONFIG_ID).await {
            Ok(cfg) => Ok(cfg),
            Err(e) if e.0 == axum::http::StatusCode::NOT_FOUND => {
                let cfg = NfrpConfig::default();
                db::put(db, CONFIG_KIND, CONFIG_ID, &cfg, false).await?;
                Ok(cfg)
            }
            Err(e) => Err(e),
        }
    }

    pub async fn save_config(db: &sqlx::SqlitePool, cfg: &NfrpConfig) -> Result<()> {
        if cfg.enabled {
            cfg.validate()?;
        }
        db::put(db, CONFIG_KIND, CONFIG_ID, cfg, false).await
    }

    pub async fn start_with(&self, cfg: NfrpConfig) -> Result<()> {
        cfg.validate()?;
        self.stop().await;

        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let shared = Arc::clone(&self.shared);
        *shared.state.lock().await = "connecting".into();
        *shared.error.lock().await = None;
        *shared.run_id.lock().await = None;

        let cfg_clone = cfg.clone();
        let task = tokio::spawn(async move {
            run_supervisor(cfg_clone, token, shared).await;
        });

        *self.running.lock().await = Some(RunningClient {
            config: cfg,
            cancel,
            task,
        });
        Ok(())
    }

    pub async fn stop(&self) {
        if let Some(client) = self.running.lock().await.take() {
            client.cancel.cancel();
            let _ = tokio::time::timeout(Duration::from_secs(3), client.task).await;
        }
        *self.shared.state.lock().await = "stopped".into();
        *self.shared.run_id.lock().await = None;
    }

    pub async fn status(&self, saved: &NfrpConfig) -> NfrpStatus {
        let guard = self.running.lock().await;
        let cfg = guard.as_ref().map(|r| &r.config).unwrap_or(saved);
        NfrpStatus {
            state: self.shared.state.lock().await.clone(),
            server: if cfg.server_addr.is_empty() {
                String::new()
            } else {
                format!("{}:{}", cfg.server_addr, cfg.server_port)
            },
            wire_version: cfg.wire_version.clone(),
            proxy_name: cfg.proxy_name.clone(),
            remote_port: cfg.remote_port,
            local_port: cfg.local_port,
            run_id: self.shared.run_id.lock().await.clone(),
            work_conns_served: self.shared.work_conns_served.load(Ordering::Relaxed),
            reconnects: self.shared.reconnects.load(Ordering::Relaxed),
            error: self.shared.error.lock().await.clone(),
        }
    }
}

async fn run_supervisor(
    cfg: NfrpConfig,
    cancel: CancellationToken,
    shared: Arc<SharedState>,
) {
    let mut attempt: u64 = 0;
    loop {
        if cancel.is_cancelled() {
            break;
        }
        if attempt > 0 {
            shared.reconnects.fetch_add(1, Ordering::Relaxed);
            let backoff = Duration::from_secs((attempt.min(5)) * 2);
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = tokio::time::sleep(backoff) => {}
            }
        }
        attempt += 1;

        *shared.state.lock().await = "connecting".into();
        match run_once(&cfg, &cancel, &shared).await {
            Ok(()) => break,
            Err(e) => {
                *shared.state.lock().await = "reconnecting".into();
                *shared.error.lock().await = Some(e.to_string());
                *shared.run_id.lock().await = None;
            }
        }
    }
}

async fn run_once(
    cfg: &NfrpConfig,
    cancel: &CancellationToken,
    shared: &Arc<SharedState>,
) -> anyhow::Result<()> {
    let target_host = format!("{}:{}", cfg.server_addr.trim(), cfg.server_port);
    let tcp = tokio::time::timeout(Duration::from_secs(10), TcpStream::connect(&target_host))
        .await
        .map_err(|_| anyhow::anyhow!("连接 FRP 服务端 {target_host} 超时"))??;
    let peer_addr = tcp.peer_addr()?;
    let stream: BoxStream = Box::pin(tcp);

    let cred = Credential::Token(cfg.token.clone());
    let metas = HashMap::new();
    let (mut ctrl, run_id, _udp_bin, _caps) = conn::client_handshake(
        stream,
        cfg.version(),
        &cred,
        &cfg.client_id,
        "",
        &metas,
        0,
        NfrpCaps::default(),
    )
    .await?;

    let reg = NewProxy {
        proxy_name: cfg.proxy_name.clone(),
        proxy_type: "tcp".into(),
        remote_port: cfg.remote_port,
        ..Default::default()
    };
    ctrl.send_msg(&FrpMessage::NewProxy(reg)).await?;
    match ctrl.recv_msg().await? {
        Some(FrpMessage::NewProxyResp(resp)) if resp.error.is_empty() => {}
        Some(FrpMessage::NewProxyResp(resp)) => {
            anyhow::bail!("FRP 服务端拒绝注册代理：{}", resp.error);
        }
        other => anyhow::bail!("FRP 注册响应异常：{other:?}"),
    }

    *shared.state.lock().await = "connected".into();
    *shared.run_id.lock().await = Some(run_id.clone());
    *shared.error.lock().await = None;

    let local_target: SocketAddr = SocketAddr::from(([127, 0, 0, 1], cfg.local_port));
    let mut heartbeat = tokio::time::interval(Duration::from_secs(25));
    heartbeat.tick().await;

    loop {
        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            _ = heartbeat.tick() => {
                let ts = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
                let ping = FrpMessage::Ping(nfrp_common::frp::msg::Ping {
                    privilege_key: nfrp_common::frp::msg::auth_key(&cfg.token, ts),
                    timestamp: ts,
                });
                ctrl.send_msg(&ping).await?;
            }
            msg = ctrl.recv_msg() => {
                match msg? {
                    Some(FrpMessage::ReqWorkConn) => {
                        let work_token = cfg.token.clone();
                        let work_run_id = run_id.clone();
                        let work_ver = cfg.version();
                        let work_shared = Arc::clone(shared);
                        tokio::spawn(async move {
                            let _ = handle_work_conn(peer_addr, work_ver, &work_token, &work_run_id, local_target, work_shared).await;
                        });
                    }
                    Some(FrpMessage::Pong(_)) => {}
                    Some(_) => {}
                    None => anyhow::bail!("FRP 控制连接已断开"),
                }
            }
        }
    }
}

async fn handle_work_conn(
    server_addr: SocketAddr,
    version: WireVersion,
    auth_token: &str,
    run_id: &str,
    local_target: SocketAddr,
    shared: Arc<SharedState>,
) -> anyhow::Result<()> {
    let tcp = TcpStream::connect(server_addr).await?;
    let stream: BoxStream = Box::pin(tcp);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let (mut work, leftover, _start) =
        conn::client_work_conn(stream, version, run_id, auth_token, ts).await?;
    let mut local = TcpStream::connect(local_target).await?;
    if !leftover.is_empty() {
        local.write_all(&leftover).await?;
    }
    shared.work_conns_served.fetch_add(1, Ordering::Relaxed);
    let _ = tokio::io::copy_bidirectional(&mut work, &mut local).await;
    let _ = local.shutdown().await;
    Ok(())
}
