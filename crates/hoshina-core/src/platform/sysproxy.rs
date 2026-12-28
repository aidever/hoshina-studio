//! OS-native System Proxy integration (modeled after Clash Verge Rev).
//!
//! - macOS: `networksetup` across active hardware network services
//! - Windows: `HKCU\...\Internet Settings` registry + WinINet live refresh
//! - Linux: GNOME (`gsettings`) / KDE Plasma (`kwriteconfig6`/`kwriteconfig5` + D-Bus)
//!   with automatic shell `export http_proxy=...` snippet for headless / tiling WMs
//! - Android / iOS: not applicable (Android uses `VpnService` per-app TUN)

use serde::{Deserialize, Serialize};
use std::process::Command;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SysProxyApplyResult {
    pub supported: bool,
    pub active: bool,
    pub backend: String,
    pub message: String,
}

/// Default bypass list modeled on Clash Verge Rev defaults across macOS/Windows/Linux.
pub fn default_bypass_list() -> Vec<String> {
    vec![
        "localhost".into(),
        "127.0.0.1".into(),
        "::1".into(),
        "10.0.0.0/8".into(),
        "172.16.0.0/12".into(),
        "192.168.0.0/16".into(),
        "100.64.0.0/10".into(),
        "*.local".into(),
        "*.lan".into(),
    ]
}

/// Detect desktop environment on Linux (or return OS name on other platforms).
pub fn detect_desktop_env() -> String {
    #[cfg(target_os = "macos")]
    {
        "macOS".into()
    }
    #[cfg(target_os = "windows")]
    {
        "Windows".into()
    }
    #[cfg(target_os = "android")]
    {
        "Android".into()
    }
    #[cfg(target_os = "ios")]
    {
        "iOS".into()
    }
    #[cfg(target_os = "linux")]
    {
        let raw = std::env::var("XDG_CURRENT_DESKTOP")
            .or_else(|_| std::env::var("DESKTOP_SESSION"))
            .unwrap_or_default();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            if std::env::var("DISPLAY").is_err() && std::env::var("WAYLAND_DISPLAY").is_err() {
                "headless".into()
            } else {
                "linux-generic".into()
            }
        } else {
            trimmed.to_owned()
        }
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        target_os = "android",
        target_os = "ios",
        target_os = "linux"
    )))]
    {
        std::env::consts::OS.into()
    }
}

/// Whether the current OS/environment supports mutating the OS system proxy directly.
pub fn is_supported() -> bool {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        true
    }
    #[cfg(target_os = "linux")]
    {
        let de = detect_desktop_env().to_ascii_lowercase();
        if de == "headless" {
            return false;
        }
        has_cmd("gsettings") || has_cmd("kwriteconfig6") || has_cmd("kwriteconfig5")
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        false
    }
}

/// Format bypass list for Windows `ProxyOverride` registry value (`;` separated + `<local>`).
pub fn format_windows_bypass(bypass: &[String]) -> String {
    let mut parts: Vec<String> = bypass
        .iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    if !parts.iter().any(|s| s.eq_ignore_ascii_case("<local>")) {
        parts.push("<local>".into());
    }
    parts.join(";")
}

/// Format bypass list for GNOME `gsettings` GVariant string array.
pub fn format_gsettings_bypass(bypass: &[String]) -> String {
    let items: Vec<String> = bypass
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| format!("'{}'", s.replace('\'', "")))
        .collect();
    format!("[{}]", items.join(", "))
}

/// Generate a copyable shell proxy export command for terminal / headless Linux / macOS users.
pub fn shell_proxy_export(host: &str, port: u16, bypass: &[String]) -> String {
    let no_proxy = if bypass.is_empty() {
        "localhost,127.0.0.1,::1,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16".to_owned()
    } else {
        bypass
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("<local>"))
            .collect::<Vec<_>>()
            .join(",")
    };
    format!(
        "export http_proxy=http://{host}:{port} https_proxy=http://{host}:{port} all_proxy=socks5://{host}:{port} no_proxy=\"{no_proxy}\""
    )
}

#[cfg(target_os = "linux")]
fn has_cmd(name: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {name} >/dev/null 2>&1")])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Apply or clear the OS-level system proxy.
pub fn apply(enabled: bool, host: &str, port: u16, bypass: &[String]) -> Result<SysProxyApplyResult, String> {
    #[cfg(target_os = "macos")]
    {
        apply_macos(enabled, host, port, bypass)
    }
    #[cfg(target_os = "windows")]
    {
        apply_windows(enabled, host, port, bypass)
    }
    #[cfg(target_os = "linux")]
    {
        apply_linux(enabled, host, port, bypass)
    }
    #[cfg(target_os = "android")]
    {
        let _ = (enabled, host, port, bypass);
        Ok(SysProxyApplyResult {
            supported: false,
            active: false,
            backend: "android-vpnservice".into(),
            message: "Android 平台不使用桌面系统代理，请通过 HoshinaVpnService（TUN 分应用代理）接管流量".into(),
        })
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        let _ = (enabled, host, port, bypass);
        Ok(SysProxyApplyResult {
            supported: false,
            active: false,
            backend: std::env::consts::OS.into(),
            message: "当前平台暂不支持自动修改系统代理".into(),
        })
    }
}

#[cfg(target_os = "macos")]
fn apply_macos(enabled: bool, host: &str, port: u16, bypass: &[String]) -> Result<SysProxyApplyResult, String> {
    let out = Command::new("networksetup")
        .arg("-listallnetworkservices")
        .output()
        .map_err(|e| format!("调用 networksetup 失败：{e}"))?;
    if !out.status.success() {
        return Err(format!(
            "networksetup 返回错误：{}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let services: Vec<String> = text
        .lines()
        .skip(1)
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('*'))
        .map(ToOwned::to_owned)
        .collect();
    if services.is_empty() {
        return Err("未找到可用的 macOS 网络服务（Wi-Fi / Ethernet）".into());
    }

    let port_str = port.to_string();
    let mut updated = 0usize;
    for svc in &services {
        if enabled {
            let _ = Command::new("networksetup")
                .args(["-setwebproxy", svc, host, &port_str])
                .status();
            let _ = Command::new("networksetup")
                .args(["-setsecurewebproxy", svc, host, &port_str])
                .status();
            let _ = Command::new("networksetup")
                .args(["-setsocksfirewallproxy", svc, host, &port_str])
                .status();
            let _ = Command::new("networksetup")
                .args(["-setwebproxystate", svc, "on"])
                .status();
            let _ = Command::new("networksetup")
                .args(["-setsecurewebproxystate", svc, "on"])
                .status();
            let _ = Command::new("networksetup")
                .args(["-setsocksfirewallproxystate", svc, "on"])
                .status();
            if !bypass.is_empty() {
                let mut args = vec!["-setproxybypassdomains".to_owned(), svc.clone()];
                args.extend(bypass.iter().cloned());
                let _ = Command::new("networksetup").args(&args).status();
            }
        } else {
            let _ = Command::new("networksetup")
                .args(["-setwebproxystate", svc, "off"])
                .status();
            let _ = Command::new("networksetup")
                .args(["-setsecurewebproxystate", svc, "off"])
                .status();
            let _ = Command::new("networksetup")
                .args(["-setsocksfirewallproxystate", svc, "off"])
                .status();
        }
        updated += 1;
    }

    Ok(SysProxyApplyResult {
        supported: true,
        active: enabled,
        backend: "macos-networksetup".into(),
        message: if enabled {
            format!("已为 {updated} 个 macOS 网络接口开启系统代理（{host}:{port}）")
        } else {
            format!("已为 {updated} 个 macOS 网络接口关闭系统代理")
        },
    })
}

#[cfg(target_os = "windows")]
fn apply_windows(enabled: bool, host: &str, port: u16, bypass: &[String]) -> Result<SysProxyApplyResult, String> {
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings";
    if enabled {
        let server = format!("{host}:{port}");
        let override_list = format_windows_bypass(bypass);
        run_reg(&["add", key, "/v", "ProxyEnable", "/t", "REG_DWORD", "/d", "1", "/f"])?;
        run_reg(&["add", key, "/v", "ProxyServer", "/t", "REG_SZ", "/d", &server, "/f"])?;
        run_reg(&["add", key, "/v", "ProxyOverride", "/t", "REG_SZ", "/d", &override_list, "/f"])?;
    } else {
        run_reg(&["add", key, "/v", "ProxyEnable", "/t", "REG_DWORD", "/d", "0", "/f"])?;
    }

    // Notify WinINet (INTERNET_OPTION_SETTINGS_CHANGED = 39, INTERNET_OPTION_REFRESH = 37)
    let ps_refresh = r#"
Add-Type -Namespace Hoshina -Name WinInet -MemberDefinition '
[System.Runtime.InteropServices.DllImport("wininet.dll", SetLastError = true)]
public static extern bool InternetSetOption(System.IntPtr hInternet, int dwOption, System.IntPtr lpBuffer, int dwBufferLength);
';
[Hoshina.WinInet]::InternetSetOption([System.IntPtr]::Zero, 39, [System.IntPtr]::Zero, 0) | Out-Null;
[Hoshina.WinInet]::InternetSetOption([System.IntPtr]::Zero, 37, [System.IntPtr]::Zero, 0) | Out-Null;
"#;
    let _ = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", ps_refresh])
        .status();

    Ok(SysProxyApplyResult {
        supported: true,
        active: enabled,
        backend: "windows-wininet".into(),
        message: if enabled {
            format!("已开启 Windows 系统代理（{host}:{port}）并刷新 WinINet")
        } else {
            "已关闭 Windows 系统代理并刷新 WinINet".into()
        },
    })
}

#[cfg(target_os = "windows")]
fn run_reg(args: &[&str]) -> Result<(), String> {
    let out = Command::new("reg")
        .args(args)
        .output()
        .map_err(|e| format!("调用 reg.exe 失败：{e}"))?;
    if !out.status.success() {
        return Err(format!(
            "reg.exe 写入注册表失败：{}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn apply_linux(enabled: bool, host: &str, port: u16, bypass: &[String]) -> Result<SysProxyApplyResult, String> {
    let de = detect_desktop_env().to_ascii_lowercase();
    if de == "headless" {
        return Ok(SysProxyApplyResult {
            supported: false,
            active: false,
            backend: "linux-headless".into(),
            message: "当前为无头 Linux 环境，请复制下方终端代理环境变量或启用 TUN/Docker 模式".into(),
        });
    }

    // KDE Plasma
    if de.contains("kde") || de.contains("plasma") {
        let tool = if has_cmd("kwriteconfig6") {
            Some("kwriteconfig6")
        } else if has_cmd("kwriteconfig5") {
            Some("kwriteconfig5")
        } else {
            None
        };
        if let Some(cmd) = tool {
            let group = ["Proxy Settings"];
            if enabled {
                let http_url = format!("http://{host}:{port}");
                let socks_url = format!("socks://{host}:{port}");
                let no_proxy = bypass.join(",");
                let _ = Command::new(cmd)
                    .args(["--file", "kioslaverc", "--group", group[0], "--key", "ProxyType", "1"])
                    .status();
                let _ = Command::new(cmd)
                    .args(["--file", "kioslaverc", "--group", group[0], "--key", "httpProxy", &http_url])
                    .status();
                let _ = Command::new(cmd)
                    .args(["--file", "kioslaverc", "--group", group[0], "--key", "httpsProxy", &http_url])
                    .status();
                let _ = Command::new(cmd)
                    .args(["--file", "kioslaverc", "--group", group[0], "--key", "socksProxy", &socks_url])
                    .status();
                let _ = Command::new(cmd)
                    .args(["--file", "kioslaverc", "--group", group[0], "--key", "NoProxyFor", &no_proxy])
                    .status();
            } else {
                let _ = Command::new(cmd)
                    .args(["--file", "kioslaverc", "--group", group[0], "--key", "ProxyType", "0"])
                    .status();
            }
            if has_cmd("dbus-send") {
                let _ = Command::new("dbus-send")
                    .args([
                        "--type=signal",
                        "/KIO/Scheduler",
                        "org.kde.KIO.Scheduler.reparseSlaveConfiguration",
                        "string:",
                    ])
                    .status();
            }
            return Ok(SysProxyApplyResult {
                supported: true,
                active: enabled,
                backend: format!("linux-kde-{cmd}"),
                message: if enabled {
                    format!("已通过 {cmd} 开启 KDE 系统代理（{host}:{port}）")
                } else {
                    format!("已通过 {cmd} 关闭 KDE 系统代理")
                },
            });
        }
    }

    // GNOME / Cinnamon / Budgie / Unity / fallback gsettings
    if has_cmd("gsettings") {
        let port_str = port.to_string();
        if enabled {
            let _ = Command::new("gsettings")
                .args(["set", "org.gnome.system.proxy", "mode", "manual"])
                .status();
            for schema in ["http", "https", "socks"] {
                let full = format!("org.gnome.system.proxy.{schema}");
                let _ = Command::new("gsettings")
                    .args(["set", &full, "host", host])
                    .status();
                let _ = Command::new("gsettings")
                    .args(["set", &full, "port", &port_str])
                    .status();
            }
            let bypass_val = format_gsettings_bypass(bypass);
            let _ = Command::new("gsettings")
                .args(["set", "org.gnome.system.proxy", "ignore-hosts", &bypass_val])
                .status();
        } else {
            let _ = Command::new("gsettings")
                .args(["set", "org.gnome.system.proxy", "mode", "none"])
                .status();
        }
        return Ok(SysProxyApplyResult {
            supported: true,
            active: enabled,
            backend: "linux-gnome-gsettings".into(),
            message: if enabled {
                format!("已通过 gsettings 开启 GNOME 系统代理（{host}:{port}）")
            } else {
                "已通过 gsettings 关闭 GNOME 系统代理".into()
            },
        });
    }

    Ok(SysProxyApplyResult {
        supported: false,
        active: false,
        backend: format!("linux-{de}"),
        message: "未检测到 gsettings 或 kwriteconfig，请使用终端环境变量或 TUN 模式".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_windows_and_gsettings_bypass_lists() {
        let bypass = vec!["localhost".into(), "127.0.0.1".into(), "*.local".into()];
        assert_eq!(
            format_windows_bypass(&bypass),
            "localhost;127.0.0.1;*.local;<local>"
        );
        assert_eq!(
            format_gsettings_bypass(&bypass),
            "['localhost', '127.0.0.1', '*.local']"
        );
    }

    #[test]
    fn generates_shell_proxy_export() {
        let cmd = shell_proxy_export("127.0.0.1", 7890, &["localhost".into(), "127.0.0.1".into()]);
        assert!(cmd.contains("http_proxy=http://127.0.0.1:7890"));
        assert!(cmd.contains("all_proxy=socks5://127.0.0.1:7890"));
        assert!(cmd.contains("no_proxy=\"localhost,127.0.0.1\""));
    }
}
