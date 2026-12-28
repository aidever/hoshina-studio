//! Android VpnService configuration & native FFI/JNI bridge (modeled after FlClash).
//!
//! FlClash adapts to Android via:
//! 1. `VpnService.Builder` creating a TUN fd without root, configured with:
//!    - Per-app proxy (`all` / `bypass` / `allow` via `addDisallowedApplication` / `addAllowedApplication`)
//!    - Self-package exclusion (`addDisallowedApplication(packageName)`) to prevent routing loops
//!    - `protect(socketFd)` callback so outbound proxy & EasyTier sockets bypass the TUN interface
//!    - Bypass LAN private CIDRs + custom MTU (default 9000) + DNS hijack
//! 2. Foreground Service notification + Android Quick Settings `TileService`.

use serde::{Deserialize, Serialize};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicI32, Ordering},
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AndroidVpnConfig {
    /// `"all"` (proxy all apps except self), `"bypass"` (exclude `package_list`), `"allow"` (only `package_list`).
    pub per_app_mode: String,
    /// Android application package names (e.g. `com.tencent.mm`, `com.android.chrome`).
    pub package_list: Vec<String>,
    /// Exclude private LAN subnets (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, etc.) from VPN routes.
    pub bypass_lan: bool,
    /// Allow apps to call `VpnService.Builder.allowBypass()` on Android.
    pub allow_bypass: bool,
    /// Virtual TUN interface MTU (FlClash default: 9000).
    pub mtu: u16,
    /// Virtual TUN IPv4 address in CIDR notation.
    pub ipv4_address: String,
    /// DNS servers injected into `VpnService.Builder.addDnsServer(...)`.
    pub dns_servers: Vec<String>,
    /// Enable IPv6 TUN route & address.
    pub enable_ipv6: bool,
    /// Foreground notification title while VPN is running.
    pub notification_title: String,
    /// Auto-start VPN after `ACTION_BOOT_COMPLETED`.
    pub auto_connect_on_boot: bool,
    /// Expose Android Quick Settings Tile (`HoshinaTileService`).
    pub quick_tile_enabled: bool,
}

impl Default for AndroidVpnConfig {
    fn default() -> Self {
        Self {
            per_app_mode: "bypass".into(),
            package_list: vec![
                "com.tencent.mm".into(),
                "com.eg.android.AlipayGphone".into(),
            ],
            bypass_lan: true,
            allow_bypass: true,
            mtu: 9000,
            ipv4_address: "172.19.0.1/30".into(),
            dns_servers: vec!["172.19.0.2".into(), "223.5.5.5".into()],
            enable_ipv6: false,
            notification_title: "星奈小筑 VPN 运行中".into(),
            auto_connect_on_boot: false,
            quick_tile_enabled: true,
        }
    }
}

impl AndroidVpnConfig {
    pub fn validate(&self) -> Result<(), String> {
        match self.per_app_mode.as_str() {
            "all" | "bypass" | "allow" => {}
            other => {
                return Err(format!(
                    "无效的 Android 分应用模式：{other}（仅支持 all / bypass / allow）"
                ));
            }
        }
        if self.mtu < 576 {
            return Err(format!("MTU 必须在 576..=65535 之间（当前 {}）", self.mtu));
        }
        if !self.ipv4_address.contains('/') {
            return Err("IPv4 地址必须采用 CIDR 格式，例如 172.19.0.1/30".into());
        }
        if self.dns_servers.is_empty() {
            return Err("至少需要配置一个 Android VPN DNS 服务器".into());
        }
        Ok(())
    }
}

pub type ProtectCallback = Arc<dyn Fn(i32) -> bool + Send + Sync>;

/// Runtime bridge connecting Android's Kotlin `HoshinaVpnService` to the pure-Rust core.
#[derive(Default)]
pub struct AndroidVpnBridge {
    tun_fd: AtomicI32,
    protect_cb: Mutex<Option<ProtectCallback>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AndroidBridgeStatus {
    pub tun_fd_attached: bool,
    pub protect_registered: bool,
}

impl AndroidVpnBridge {
    pub fn new() -> Self {
        Self {
            tun_fd: AtomicI32::new(-1),
            protect_cb: Mutex::new(None),
        }
    }

    /// Attach a detached TUN file descriptor created by `VpnService.Builder.establish()`.
    pub fn attach_tun_fd(&self, fd: i32) {
        self.tun_fd.store(fd, Ordering::SeqCst);
    }

    pub fn detach_tun_fd(&self) -> Option<i32> {
        let prev = self.tun_fd.swap(-1, Ordering::SeqCst);
        if prev >= 0 { Some(prev) } else { None }
    }

    pub fn current_tun_fd(&self) -> Option<i32> {
        let fd = self.tun_fd.load(Ordering::SeqCst);
        if fd >= 0 { Some(fd) } else { None }
    }

    /// Register Kotlin `VpnService.protect(fd)` callback so outbound sockets never loop back into TUN.
    pub fn register_protect_callback(&self, cb: ProtectCallback) {
        if let Ok(mut guard) = self.protect_cb.lock() {
            *guard = Some(cb);
        }
    }

    pub fn clear_protect_callback(&self) {
        if let Ok(mut guard) = self.protect_cb.lock() {
            *guard = None;
        }
    }

    /// Invoke `VpnService.protect(socket_fd)` if registered on Android.
    pub fn protect_socket_fd(&self, socket_fd: i32) -> bool {
        if let Ok(guard) = self.protect_cb.lock()
            && let Some(cb) = guard.as_ref()
        {
            return cb(socket_fd);
        }
        true
    }

    pub fn status(&self) -> AndroidBridgeStatus {
        let protect_registered = self
            .protect_cb
            .lock()
            .map(|g| g.is_some())
            .unwrap_or(false);
        AndroidBridgeStatus {
            tun_fd_attached: self.current_tun_fd().is_some(),
            protect_registered,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_android_vpn_config() {
        let mut cfg = AndroidVpnConfig::default();
        assert!(cfg.validate().is_ok());

        cfg.per_app_mode = "invalid".into();
        assert!(cfg.validate().is_err());

        cfg.per_app_mode = "allow".into();
        cfg.mtu = 100;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn android_bridge_tracks_tun_fd_and_protect_cb() {
        let bridge = AndroidVpnBridge::new();
        assert!(!bridge.status().tun_fd_attached);
        bridge.attach_tun_fd(42);
        assert_eq!(bridge.current_tun_fd(), Some(42));
        bridge.register_protect_callback(Arc::new(|fd| fd == 99));
        assert!(bridge.status().protect_registered);
        assert!(bridge.protect_socket_fd(99));
        assert!(!bridge.protect_socket_fd(10));
        assert_eq!(bridge.detach_tun_fd(), Some(42));
        assert_eq!(bridge.current_tun_fd(), None);
    }
}
