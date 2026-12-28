//! Cross-platform OS adaptation layer for Hoshina Studio.
//!
//! Inspired by Clash Verge Rev (desktop macOS / Windows / Linux) and FlClash (Android):
//! - Desktop System Proxy (`networksetup`, Windows Registry + WinINet, GNOME/KDE)
//! - Desktop Auto-Launch at Login (`LaunchAgents`, `HKCU\...\Run`, `~/.config/autostart`)
//! - Desktop TUN privilege detection & Service Mode setup scripts (`setcap`/`systemd`, `LaunchDaemon`, `sc.exe` + `wintun.dll`)
//! - Android `VpnService` per-app proxy configuration + `tun_fd`/`protect(fd)` runtime bridge

pub mod android;
pub mod autostart;
pub mod service;
pub mod sysproxy;

use crate::{
    App, db,
    error::{Error, Result},
};
use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use std::sync::Mutex as StdMutex;

const PLATFORM_CFG_KIND: &str = "platform_config";
const PLATFORM_CFG_ID: &str = "default";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PlatformConfig {
    pub system_proxy_enabled: bool,
    pub system_proxy_auto_enable: bool,
    pub system_proxy_bypass: Vec<String>,
    pub auto_launch: bool,
    pub close_to_tray: bool,
    pub tun_enabled: bool,
    pub tun_stack: String,
    pub tun_dns_hijack: bool,
    pub tun_strict_route: bool,
    pub android: android::AndroidVpnConfig,
}

impl Default for PlatformConfig {
    fn default() -> Self {
        Self {
            system_proxy_enabled: false,
            system_proxy_auto_enable: false,
            system_proxy_bypass: sysproxy::default_bypass_list(),
            auto_launch: false,
            close_to_tray: true,
            tun_enabled: false,
            tun_stack: "mixed".into(),
            tun_dns_hijack: true,
            tun_strict_route: true,
            android: android::AndroidVpnConfig::default(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlatformStatus {
    pub os: String,
    pub arch: String,
    pub desktop_env: String,
    pub system_proxy_supported: bool,
    pub system_proxy_active: bool,
    pub system_proxy_endpoint: Option<String>,
    pub system_proxy_backend: String,
    pub auto_launch_supported: bool,
    pub auto_launch_enabled: bool,
    pub close_to_tray_supported: bool,
    pub tun_privileged: bool,
    pub wintun_present: Option<bool>,
    pub tun_privilege_hint: String,
    pub service_script_title: String,
    pub service_script: String,
    pub shell_proxy_export: String,
    pub android_bridge: android::AndroidBridgeStatus,
}

struct RuntimePlatformState {
    system_proxy_active: bool,
    system_proxy_endpoint: Option<String>,
    system_proxy_backend: String,
}

impl Default for RuntimePlatformState {
    fn default() -> Self {
        Self {
            system_proxy_active: false,
            system_proxy_endpoint: None,
            system_proxy_backend: sysproxy::detect_desktop_env(),
        }
    }
}

pub struct PlatformManager {
    runtime: StdMutex<RuntimePlatformState>,
    pub android_bridge: android::AndroidVpnBridge,
}

impl Default for PlatformManager {
    fn default() -> Self {
        Self::new()
    }
}

impl PlatformManager {
    pub fn new() -> Self {
        Self {
            runtime: StdMutex::new(RuntimePlatformState::default()),
            android_bridge: android::AndroidVpnBridge::new(),
        }
    }

    pub async fn load_config(&self, pool: &sqlx::SqlitePool) -> PlatformConfig {
        match db::get::<PlatformConfig>(pool, PLATFORM_CFG_KIND, PLATFORM_CFG_ID).await {
            Ok(cfg) => cfg,
            Err(_) => PlatformConfig::default(),
        }
    }

    pub async fn save_config(
        &self,
        pool: &sqlx::SqlitePool,
        cfg: &PlatformConfig,
    ) -> Result<()> {
        cfg.android
            .validate()
            .map_err(|msg| Error::bad("INVALID_ANDROID_CONFIG", msg))?;
        db::put(pool, PLATFORM_CFG_KIND, PLATFORM_CFG_ID, cfg, false).await
    }

    pub fn apply_system_proxy(
        &self,
        enabled: bool,
        host: &str,
        port: u16,
        bypass: &[String],
    ) -> Result<sysproxy::SysProxyApplyResult> {
        let res = sysproxy::apply(enabled, host, port, bypass)
            .map_err(|msg| Error::bad("SYSPROXY_FAILED", msg))?;
        if let Ok(mut rt) = self.runtime.lock() {
            rt.system_proxy_active = res.active;
            rt.system_proxy_endpoint = if res.active {
                Some(format!("{host}:{port}"))
            } else {
                None
            };
            rt.system_proxy_backend = res.backend.clone();
        }
        Ok(res)
    }

    /// Always clear the OS system proxy if we previously turned it on (called on VPN stop / app quit).
    pub fn clear_system_proxy_if_active(&self) {
        let was_active = self
            .runtime
            .lock()
            .map(|rt| rt.system_proxy_active)
            .unwrap_or(false);
        if was_active {
            let _ = self.apply_system_proxy(false, "127.0.0.1", 7890, &[]);
        }
    }

    pub async fn status(&self, pool: &sqlx::SqlitePool, mixed_port: u16) -> PlatformStatus {
        let cfg = self.load_config(pool).await;
        let priv_info = service::inspect_privileges();
        let (active, endpoint, backend) = self
            .runtime
            .lock()
            .map(|rt| {
                (
                    rt.system_proxy_active,
                    rt.system_proxy_endpoint.clone(),
                    rt.system_proxy_backend.clone(),
                )
            })
            .unwrap_or_else(|_| (false, None, sysproxy::detect_desktop_env()));

        PlatformStatus {
            os: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
            desktop_env: sysproxy::detect_desktop_env(),
            system_proxy_supported: sysproxy::is_supported(),
            system_proxy_active: active,
            system_proxy_endpoint: endpoint,
            system_proxy_backend: backend,
            auto_launch_supported: autostart::is_supported(),
            auto_launch_enabled: autostart::is_enabled(),
            close_to_tray_supported: cfg!(any(
                target_os = "macos",
                target_os = "windows",
                target_os = "linux"
            )),
            tun_privileged: priv_info.tun_privileged,
            wintun_present: priv_info.wintun_present,
            tun_privilege_hint: priv_info.hint,
            service_script_title: priv_info.service_script_title,
            service_script: priv_info.service_script,
            shell_proxy_export: sysproxy::shell_proxy_export(
                "127.0.0.1",
                mixed_port,
                &cfg.system_proxy_bypass,
            ),
            android_bridge: self.android_bridge.status(),
        }
    }
}

// ---------------------------------------------------------------------------
// HTTP Handlers
// ---------------------------------------------------------------------------

pub async fn get_status(State(a): State<App>) -> Json<PlatformStatus> {
    let snap = a.vpn.snapshot().await;
    let port = snap.mixed_port.unwrap_or(7890);
    Json(a.platform.status(&a.db, port).await)
}

pub async fn get_config(State(a): State<App>) -> Json<PlatformConfig> {
    Json(a.platform.load_config(&a.db).await)
}

pub async fn save_config(
    State(a): State<App>,
    Json(cfg): Json<PlatformConfig>,
) -> Result<Json<PlatformConfig>> {
    a.platform.save_config(&a.db, &cfg).await?;
    Ok(Json(cfg))
}

#[derive(Deserialize)]
pub struct SysProxyRequest {
    pub enabled: bool,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub bypass: Option<Vec<String>>,
}

pub async fn set_sysproxy(
    State(a): State<App>,
    Json(req): Json<SysProxyRequest>,
) -> Result<Json<sysproxy::SysProxyApplyResult>> {
    let mut cfg = a.platform.load_config(&a.db).await;
    let host = req.host.unwrap_or_else(|| "127.0.0.1".into());
    let snap = a.vpn.snapshot().await;
    let port = req.port.or(snap.mixed_port).unwrap_or(7890);
    if let Some(bypass) = req.bypass {
        cfg.system_proxy_bypass = bypass;
    }
    let result = a
        .platform
        .apply_system_proxy(req.enabled, &host, port, &cfg.system_proxy_bypass)?;
    cfg.system_proxy_enabled = result.active;
    let _ = a.platform.save_config(&a.db, &cfg).await;
    a.vpn.log("info", &result.message);
    Ok(Json(result))
}

#[derive(Deserialize)]
pub struct AutoStartRequest {
    pub enabled: bool,
}

#[derive(Serialize)]
pub struct AutoStartResponse {
    pub supported: bool,
    pub enabled: bool,
}

pub async fn set_autostart(
    State(a): State<App>,
    Json(req): Json<AutoStartRequest>,
) -> Result<Json<AutoStartResponse>> {
    let enabled = autostart::set_enabled(req.enabled)
        .map_err(|msg| Error::bad("AUTOSTART_FAILED", msg))?;
    let mut cfg = a.platform.load_config(&a.db).await;
    cfg.auto_launch = enabled;
    let _ = a.platform.save_config(&a.db, &cfg).await;
    Ok(Json(AutoStartResponse {
        supported: autostart::is_supported(),
        enabled,
    }))
}

pub async fn get_android_config(State(a): State<App>) -> Json<android::AndroidVpnConfig> {
    let cfg = a.platform.load_config(&a.db).await;
    Json(cfg.android)
}

pub async fn save_android_config(
    State(a): State<App>,
    Json(android_cfg): Json<android::AndroidVpnConfig>,
) -> Result<Json<android::AndroidVpnConfig>> {
    android_cfg
        .validate()
        .map_err(|msg| Error::bad("INVALID_ANDROID_CONFIG", msg))?;
    let mut cfg = a.platform.load_config(&a.db).await;
    cfg.android = android_cfg.clone();
    a.platform.save_config(&a.db, &cfg).await?;
    Ok(Json(android_cfg))
}

pub async fn get_service_script(State(_a): State<App>) -> (StatusCode, Json<service::PrivilegeInfo>) {
    (StatusCode::OK, Json(service::inspect_privileges()))
}

pub async fn authorize_tun(State(_a): State<App>) -> Json<service::AuthorizeTunResult> {
    let res = tokio::task::spawn_blocking(service::authorize_tun_one_click)
        .await
        .unwrap_or_else(|e| service::AuthorizeTunResult {
            ok: false,
            tun_privileged: false,
            message: format!("提权任务中断：{e}"),
            fallback_script: None,
        });
    Json(res)
}
