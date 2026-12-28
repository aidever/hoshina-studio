//! OS-native Login Auto-Launch management (modeled after Clash Verge Rev).
//!
//! - macOS: `~/Library/LaunchAgents/dev.hoshina.studio.plist`
//! - Windows: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\HoshinaStudio`
//! - Linux: `~/.config/autostart/dev.hoshina.studio.desktop`
//! - Android: handled via `RECEIVE_BOOT_COMPLETED` in `AndroidManifest.xml`

use std::path::PathBuf;

pub const APP_BUNDLE_ID: &str = "dev.hoshina.studio";
pub const APP_DISPLAY_NAME: &str = "Hoshina Studio";

pub fn is_supported() -> bool {
    cfg!(any(
        target_os = "macos",
        target_os = "windows",
        target_os = "linux"
    ))
}

pub fn render_macos_plist(exec_path: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{APP_BUNDLE_ID}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{exec_path}</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <false/>
</dict>
</plist>
"#
    )
}

pub fn render_linux_desktop_entry(exec_path: &str) -> String {
    format!(
        r#"[Desktop Entry]
Type=Application
Version=1.0
Name={APP_DISPLAY_NAME}
Comment=Hoshina Studio Cross-Platform Proxy & P2P Studio
Exec="{exec_path}"
Terminal=false
X-GNOME-Autostart-enabled=true
Categories=Network;
"#
    )
}

#[cfg(target_os = "macos")]
fn macos_plist_path() -> Result<PathBuf, String> {
    let home = std::env::var("HOME").map_err(|_| "无法读取 HOME 环境变量".to_owned())?;
    Ok(PathBuf::from(home)
        .join("Library")
        .join("LaunchAgents")
        .join(format!("{APP_BUNDLE_ID}.plist")))
}

#[cfg(target_os = "linux")]
fn linux_desktop_path() -> Result<PathBuf, String> {
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|_| std::env::var("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map_err(|_| "无法读取 HOME / XDG_CONFIG_HOME 环境变量".to_owned())?;
    Ok(base
        .join("autostart")
        .join(format!("{APP_BUNDLE_ID}.desktop")))
}

pub fn is_enabled() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos_plist_path().map(|p| p.exists()).unwrap_or(false)
    }
    #[cfg(target_os = "linux")]
    {
        linux_desktop_path().map(|p| p.exists()).unwrap_or(false)
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("reg")
            .args([
                "query",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                "/v",
                "HoshinaStudio",
            ])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        false
    }
}

pub fn set_enabled(enabled: bool) -> Result<bool, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("无法获取当前可执行文件路径：{e}"))?
        .to_string_lossy()
        .into_owned();

    #[cfg(target_os = "macos")]
    {
        let path = macos_plist_path()?;
        if enabled {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("创建 LaunchAgents 目录失败：{e}"))?;
            }
            std::fs::write(&path, render_macos_plist(&exe))
                .map_err(|e| format!("写入 LaunchAgent 失败：{e}"))?;
        } else if path.exists() {
            std::fs::remove_file(&path).map_err(|e| format!("删除 LaunchAgent 失败：{e}"))?;
        }
        Ok(enabled)
    }
    #[cfg(target_os = "linux")]
    {
        let path = linux_desktop_path()?;
        if enabled {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("创建 autostart 目录失败：{e}"))?;
            }
            std::fs::write(&path, render_linux_desktop_entry(&exe))
                .map_err(|e| format!("写入 .desktop 自启动项失败：{e}"))?;
        } else if path.exists() {
            std::fs::remove_file(&path).map_err(|e| format!("删除 .desktop 自启动项失败：{e}"))?;
        }
        Ok(enabled)
    }
    #[cfg(target_os = "windows")]
    {
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        let out = if enabled {
            let quoted = format!("\"{exe}\"");
            std::process::Command::new("reg")
                .args(["add", key, "/v", "HoshinaStudio", "/t", "REG_SZ", "/d", &quoted, "/f"])
                .output()
        } else {
            std::process::Command::new("reg")
                .args(["delete", key, "/v", "HoshinaStudio", "/f"])
                .output()
        }
        .map_err(|e| format!("调用 reg.exe 失败：{e}"))?;

        if !out.status.success() && enabled {
            return Err(format!(
                "写入开机自启注册表失败：{}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(enabled)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = (enabled, exe);
        Err("当前平台请通过系统应用设置或 Android 开机广播管理自启".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_valid_macos_plist_and_linux_desktop_entry() {
        let plist = render_macos_plist("/Applications/Hoshina Studio.app/Contents/MacOS/hoshina");
        assert!(plist.contains("<string>dev.hoshina.studio</string>"));
        assert!(plist.contains("<key>RunAtLoad</key>"));

        let desktop = render_linux_desktop_entry("/usr/local/bin/hoshina");
        assert!(desktop.contains("[Desktop Entry]"));
        assert!(desktop.contains("X-GNOME-Autostart-enabled=true"));
    }
}
