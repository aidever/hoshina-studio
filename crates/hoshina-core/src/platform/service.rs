//! TUN privilege detection & Clash Verge Rev-style Service Mode installation scripts.
//!
//! Desktop TUN creation requires OS-specific elevation:
//! - Linux: `CAP_NET_ADMIN` (via `setcap`) or `systemd` service
//! - macOS: root / `LaunchDaemon` (`utun`)
//! - Windows: Administrator / Windows Service (`sc.exe`) + `wintun.dll`
//! - Android: unprivileged runtime `VpnService.prepare()` (no root required)

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PrivilegeInfo {
    pub os: String,
    pub tun_privileged: bool,
    pub wintun_present: Option<bool>,
    pub hint: String,
    pub service_script_title: String,
    pub service_script: String,
}

/// Detect Linux `CAP_NET_ADMIN` (bit 12) or root euid by parsing `/proc/self/status`.
pub fn parse_linux_proc_status_tun_privileged(status_text: &str) -> bool {
    let mut is_root = false;
    let mut has_cap_net_admin = false;
    for line in status_text.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            // Format: real effective saved fs
            let mut parts = rest.split_whitespace();
            let _real = parts.next();
            if let Some(effective) = parts.next()
                && effective == "0"
            {
                is_root = true;
            }
        } else if let Some(rest) = line.strip_prefix("CapEff:") {
            if let Ok(mask) = u64::from_str_radix(rest.trim(), 16)
                && (mask & (1u64 << 12)) != 0
            {
                has_cap_net_admin = true;
            }
        }
    }
    is_root || has_cap_net_admin
}

pub fn inspect_privileges() -> PrivilegeInfo {
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "/usr/local/bin/hoshina-daemon".into());

    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let privileged = parse_linux_proc_status_tun_privileged(&status);
        let script = format!(
            r#"# 方式一（推荐，免 root 长期运行）：为二进制授予 CAP_NET_ADMIN / CAP_NET_BIND_SERVICE
sudo setcap 'cap_net_admin,cap_net_bind_service=+ep' "{exe}"

# 方式二：安装为无头 Linux systemd 系统服务（开机自启 + TUN 权限）
sudo tee /etc/systemd/system/hoshina-daemon.service >/dev/null <<'EOF'
[Unit]
Description=Hoshina Studio Pure-Rust Core Daemon
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
ExecStart={exe}
Environment=BIND_ADDR=0.0.0.0:3001
Environment=DATABASE_URL=sqlite:///var/lib/hoshina/hoshina.db
AmbientCapabilities=CAP_NET_ADMIN CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_ADMIN CAP_NET_BIND_SERVICE
Restart=on-failure
RestartSec=3

[Install]
WantedBy=multi-user.target
EOF
sudo mkdir -p /var/lib/hoshina
sudo systemctl daemon-reload
sudo systemctl enable --now hoshina-daemon
"#
        );
        PrivilegeInfo {
            os: "linux".into(),
            tun_privileged: privileged,
            wintun_present: None,
            hint: if privileged {
                "当前进程已具备 CAP_NET_ADMIN / root 权限，可直接创建 Linux TUN 网卡".into()
            } else {
                "当前进程无 CAP_NET_ADMIN 权限；如需开启 TUN 模式，请运行下方 setcap 或 systemd 服务模式脚本".into()
            },
            service_script_title: "Linux 提权与 systemd 服务模式脚本".into(),
            service_script: script,
        }
    }

    #[cfg(target_os = "macos")]
    {
        let is_root = std::process::Command::new("id")
            .arg("-u")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
            .unwrap_or(false);
        let script = format!(
            r#"# macOS Service Mode（参考 Clash Verge Rev LaunchDaemon 方案）
sudo tee /Library/LaunchDaemons/dev.hoshina.studio.daemon.plist >/dev/null <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>dev.hoshina.studio.daemon</string>
  <key>ProgramArguments</key>
  <array>
    <string>{exe}</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>BIND_ADDR</key>
    <string>127.0.0.1:3001</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
</dict>
</plist>
EOF
sudo launchctl bootstrap system /Library/LaunchDaemons/dev.hoshina.studio.daemon.plist
"#
        );
        PrivilegeInfo {
            os: "macos".into(),
            tun_privileged: is_root,
            wintun_present: None,
            hint: if is_root {
                "当前以 root 权限运行，可直接创建 macOS utun 设备".into()
            } else {
                "macOS 普通用户进程无法创建 utun；请使用系统代理模式，或安装 LaunchDaemon 服务模式".into()
            },
            service_script_title: "macOS LaunchDaemon 服务模式安装脚本".into(),
            service_script: script,
        }
    }

    #[cfg(target_os = "windows")]
    {
        let is_admin = std::process::Command::new("net")
            .arg("session")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        let wintun = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("wintun.dll").exists()))
            .unwrap_or(false)
            || std::path::Path::new(r"C:\Windows\System32\wintun.dll").exists();
        let script = format!(
            r#"# 以管理员身份在 PowerShell 中运行（参考 Clash Verge Rev Windows Service + WinTun）
# 1. 确保 wintun.dll (amd64) 与可执行文件位于同一目录或 C:\Windows\System32\
sc.exe create HoshinaService binPath= "\"{exe}\"" start= auto DisplayName= "Hoshina Studio Core Service"
sc.exe description HoshinaService "Hoshina Studio Pure-Rust Proxy & TUN Service"
sc.exe start HoshinaService
"#
        );
        PrivilegeInfo {
            os: "windows".into(),
            tun_privileged: is_admin && wintun,
            wintun_present: Some(wintun),
            hint: if is_admin && wintun {
                "已具备管理员权限且检测到 wintun.dll，可直接启用 Windows TUN 模式".into()
            } else if !wintun {
                "未检测到 wintun.dll，请将其放到程序目录或 System32，并以管理员/服务模式运行".into()
            } else {
                "当前非管理员权限；请使用 Windows 系统代理模式，或安装 Windows Service 服务模式".into()
            },
            service_script_title: "Windows Service 服务模式安装脚本 (PowerShell)".into(),
            service_script: script,
        }
    }

    #[cfg(target_os = "android")]
    {
        let _ = exe;
        PrivilegeInfo {
            os: "android".into(),
            tun_privileged: true,
            wintun_present: None,
            hint: "Android 无需 Root：通过系统 VpnService.prepare() 授权后由 HoshinaVpnService 接管 TUN fd".into(),
            service_script_title: "Android VpnService 授权说明".into(),
            service_script: "Android 宿主 App (android/app/src/main/kotlin/dev/hoshina/studio/HoshinaVpnService.kt) 自动完成 VpnService.prepare()、分应用代理与 protect(fd) 防环路。".into(),
        }
    }

    #[cfg(not(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "windows",
        target_os = "android"
    )))]
    {
        let _ = exe;
        PrivilegeInfo {
            os: std::env::consts::OS.into(),
            tun_privileged: false,
            wintun_present: None,
            hint: "当前平台请使用系统代理或内置 Mixed 端口".into(),
            service_script_title: "服务模式说明".into(),
            service_script: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuthorizeTunResult {
    pub ok: bool,
    pub tun_privileged: bool,
    pub message: String,
    pub fallback_script: Option<String>,
}

/// One-click desktop TUN authorization using the OS's native privilege dialog
/// (`pkexec` on Linux desktop, `osascript` on macOS, UAC `RunAs` on Windows).
pub fn authorize_tun_one_click() -> AuthorizeTunResult {
    let info = inspect_privileges();
    if info.tun_privileged {
        return AuthorizeTunResult {
            ok: true,
            tun_privileged: true,
            message: "当前已具备 TUN 权限，可直接开启 TUN 模式".into(),
            fallback_script: None,
        };
    }

    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "/usr/local/bin/hoshina-daemon".into());

    #[cfg(target_os = "linux")]
    {
        let has_gui = std::env::var_os("DISPLAY").is_some()
            || std::env::var_os("WAYLAND_DISPLAY").is_some();
        if has_gui
            && let Ok(status) = std::process::Command::new("pkexec")
                .args(["setcap", "cap_net_admin,cap_net_bind_service=+ep", &exe])
                .status()
            && status.success()
        {
            return AuthorizeTunResult {
                ok: true,
                tun_privileged: true,
                message: "已通过系统弹窗授予 CAP_NET_ADMIN 权限，重启应用后 TUN 即刻可用".into(),
                fallback_script: None,
            };
        }
        return AuthorizeTunResult {
            ok: false,
            tun_privileged: false,
            message: "当前环境无图形提权弹窗，可点「复制命令」在终端执行一次完成授权".into(),
            fallback_script: Some(format!(
                "sudo setcap 'cap_net_admin,cap_net_bind_service=+ep' \"{exe}\""
            )),
        };
    }

    #[cfg(target_os = "macos")]
    {
        let escaped = exe.replace('\'', "'\\''");
        let cmd = format!(
            "chmod u+s '{escaped}' 2>/dev/null || true"
        );
        let script = format!("do shell script \"{cmd}\" with administrator privileges");
        if let Ok(status) = std::process::Command::new("osascript")
            .args(["-e", &script])
            .status()
            && status.success()
        {
            return AuthorizeTunResult {
                ok: true,
                tun_privileged: true,
                message: "已通过 macOS 管理员弹窗完成 TUN 授权".into(),
                fallback_script: None,
            };
        }
        return AuthorizeTunResult {
            ok: false,
            tun_privileged: false,
            message: "已取消 macOS 管理员授权，或请使用系统代理模式（无需管理员权限）".into(),
            fallback_script: Some(info.service_script),
        };
    }

    #[cfg(target_os = "windows")]
    {
        let ps = format!(
            "Start-Process -FilePath sc.exe -Verb RunAs -ArgumentList 'create','HoshinaService','binPath=','\"{}\"'",
            exe.replace('\'', "''")
        );
        if let Ok(status) = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &ps])
            .status()
            && status.success()
        {
            return AuthorizeTunResult {
                ok: true,
                tun_privileged: true,
                message: "已发起 Windows UAC 管理员授权请求，请在弹窗中点击「是」".into(),
                fallback_script: None,
            };
        }
        return AuthorizeTunResult {
            ok: false,
            tun_privileged: false,
            message: "未能拉起 UAC 弹窗，可继续使用免管理员的系统代理模式".into(),
            fallback_script: Some(info.service_script),
        };
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = exe;
        AuthorizeTunResult {
            ok: true,
            tun_privileged: true,
            message: info.hint,
            fallback_script: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_linux_proc_status_capabilities() {
        let root = "Name:\thoshina\nUid:\t0\t0\t0\t0\nCapEff:\t0000000000000000\n";
        assert!(parse_linux_proc_status_tun_privileged(root));

        let non_root_cap = "Name:\thoshina\nUid:\t1000\t1000\t1000\t1000\nCapEff:\t0000000000001000\n";
        assert!(parse_linux_proc_status_tun_privileged(non_root_cap));

        let unprivileged = "Name:\thoshina\nUid:\t1000\t1000\t1000\t1000\nCapEff:\t0000000000000000\n";
        assert!(!parse_linux_proc_status_tun_privileged(unprivileged));
    }
}
