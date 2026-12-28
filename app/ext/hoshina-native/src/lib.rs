//! Native Rust `nshm` bridge for the Hoshina Studio cross-platform NSH app.
//!
//! Runs `hoshina-core` in-process on macOS arm64, Windows amd64, Linux amd64,
//! and Android (arm64-v8a / x86_64) on a dedicated background Tokio runtime and
//! exposes its local loopback API URL directly to TSX.

use nsh_core::prelude::*;
use std::{
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

#[native_module("hoshina-native")]
fn native(registry: &mut Registry) {
    registry.module::<CoreRuntime>();
}

struct EmbeddedState {
    base_url: String,
    data_dir: String,
}

static EMBEDDED: OnceLock<Mutex<Option<EmbeddedState>>> = OnceLock::new();
static LAST_ERROR: OnceLock<Mutex<String>> = OnceLock::new();

fn set_last_error(msg: impl Into<String>) {
    let cell = LAST_ERROR.get_or_init(|| Mutex::new(String::new()));
    if let Ok(mut guard) = cell.lock() {
        *guard = msg.into();
    }
}

fn dir_is_writable(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".hoshina_write_probe");
    if std::fs::write(&probe, b"ok").is_ok() {
        let _ = std::fs::remove_file(&probe);
        true
    } else {
        false
    }
}

fn default_data_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("HOSHINA_DATA_DIR")
        && !dir.trim().is_empty()
    {
        let p = PathBuf::from(dir);
        if dir_is_writable(&p) {
            return Some(p);
        }
    }

    #[cfg(target_os = "android")]
    {
        if let Ok(cmdline) = std::fs::read_to_string("/proc/self/cmdline") {
            let pkg = cmdline
                .split('\0')
                .next()
                .unwrap_or("")
                .split(':')
                .next()
                .unwrap_or("")
                .trim();
            if !pkg.is_empty() {
                for base in [
                    format!("/data/user/0/{pkg}/files/hoshina"),
                    format!("/data/data/{pkg}/files/hoshina"),
                ] {
                    let candidate = PathBuf::from(&base);
                    if dir_is_writable(&candidate) {
                        return Some(candidate);
                    }
                }
            }
        }
        if let Ok(tmpdir) = std::env::var("TMPDIR")
            && !tmpdir.trim().is_empty()
        {
            let candidate = PathBuf::from(tmpdir).join("hoshina-studio");
            if dir_is_writable(&candidate) {
                return Some(candidate);
            }
        }
    }

    if let Ok(home) = std::env::var("HOME")
        && !home.trim().is_empty()
        && home != "/"
    {
        let p = PathBuf::from(home).join(".hoshina-studio");
        if dir_is_writable(&p) {
            return Some(p);
        }
    }
    if let Ok(appdata) = std::env::var("APPDATA")
        && !appdata.trim().is_empty()
    {
        let p = PathBuf::from(appdata).join("HoshinaStudio");
        if dir_is_writable(&p) {
            return Some(p);
        }
    }
    let tmp = std::env::temp_dir().join("hoshina-studio");
    if dir_is_writable(&tmp) {
        return Some(tmp);
    }
    None
}

fn ensure_started_inner(custom_data_dir: Option<String>) -> String {
    let cell = EMBEDDED.get_or_init(|| Mutex::new(None));
    let mut guard = match cell.lock() {
        Ok(g) => g,
        Err(e) => e.into_inner(),
    };
    if let Some(existing) = guard.as_ref() {
        return existing.base_url.clone();
    }

    // Allow headless `nsh test` or remote-override environments to supply a pre-started URL.
    if let Ok(override_url) = std::env::var("HOSHINA_API_URL")
        && !override_url.trim().is_empty()
    {
        let url = override_url.trim().trim_end_matches('/').to_owned();
        *guard = Some(EmbeddedState {
            base_url: url.clone(),
            data_dir: "external".into(),
        });
        return url;
    }

    let in_memory = std::env::var("HOSHINA_IN_MEMORY").ok().as_deref() == Some("1");
    let (db_url, dir_label) = if in_memory {
        ("sqlite::memory:".to_owned(), "memory".to_owned())
    } else {
        let chosen = custom_data_dir
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .filter(|p| dir_is_writable(p))
            .or_else(default_data_dir);
        if let Some(dir) = chosen {
            let db_path = dir.join("hoshina.db");
            (
                format!("sqlite://{}", db_path.to_string_lossy()),
                dir.to_string_lossy().into_owned(),
            )
        } else {
            ("sqlite::memory:".to_owned(), "memory-fallback".to_owned())
        }
    };

    let (tx, rx) = std::sync::mpsc::channel::<Result<(String, String), String>>();
    let spawn_res = std::thread::Builder::new()
        .name("hoshina-core-rt".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .worker_threads(2)
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = tx.send(Err(format!("tokio init failed: {e}")));
                    return;
                }
            };
            rt.block_on(async move {
                let opts = hoshina_core::ServerOptions {
                    database_url: db_url.clone(),
                    bind_addr: "127.0.0.1:0".into(),
                    auto_start_vpn: !in_memory,
                    enable_cors: true,
                };
                match hoshina_core::start_server(opts).await {
                    Ok(server) => {
                        let url = server.base_url.clone();
                        let _ = tx.send(Ok((url, dir_label)));
                        server.shutdown.cancelled().await;
                    }
                    Err(first_err) if db_url != "sqlite::memory:" => {
                        // Never fail to boot on Android/restricted storage: retry in-memory.
                        let fallback = hoshina_core::ServerOptions {
                            database_url: "sqlite::memory:".into(),
                            bind_addr: "127.0.0.1:0".into(),
                            auto_start_vpn: false,
                            enable_cors: true,
                        };
                        match hoshina_core::start_server(fallback).await {
                            Ok(server) => {
                                let url = server.base_url.clone();
                                let _ = tx.send(Ok((
                                    url,
                                    format!("memory-fallback ({first_err})"),
                                )));
                                server.shutdown.cancelled().await;
                            }
                            Err(e) => {
                                let _ = tx.send(Err(format!(
                                    "start_server failed: {first_err}; fallback failed: {e}"
                                )));
                            }
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(format!("start_server failed: {e}")));
                    }
                }
            });
        });

    if let Err(e) = spawn_res {
        set_last_error(format!("spawn runtime thread failed: {e}"));
        return String::new();
    }

    match rx.recv_timeout(std::time::Duration::from_secs(15)) {
        Ok(Ok((url, effective_dir))) => {
            set_last_error("");
            *guard = Some(EmbeddedState {
                base_url: url.clone(),
                data_dir: effective_dir,
            });
            url
        }
        Ok(Err(err)) => {
            set_last_error(err);
            String::new()
        }
        Err(e) => {
            set_last_error(format!("embedded core boot timeout: {e}"));
            String::new()
        }
    }
}

/// Embedded pure-Rust Hoshina Core lifecycle & platform bridge.
#[module]
pub struct CoreRuntime;

#[module]
impl CoreRuntime {
    /// Starts the embedded pure-Rust `hoshina-core` server (if not already
    /// running) and returns its local loopback URL (`http://127.0.0.1:<port>`).
    /// Returns an empty string if startup fails (see `lastError()`).
    pub fn ensure_started(custom_data_dir: Option<String>) -> String {
        let res = std::panic::catch_unwind(|| ensure_started_inner(custom_data_dir));
        match res {
            Ok(url) => url,
            Err(_) => {
                set_last_error("embedded core panicked during startup");
                String::new()
            }
        }
    }

    /// Last startup error message (empty if healthy).
    pub fn last_error() -> String {
        LAST_ERROR
            .get()
            .and_then(|c| c.lock().ok())
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// Core engine version string.
    pub fn version() -> String {
        hoshina_core::core_version().to_owned()
    }

    /// Active data directory used by the embedded SQLite database.
    pub fn data_dir() -> String {
        EMBEDDED
            .get()
            .and_then(|c| c.lock().ok())
            .and_then(|g| g.as_ref().map(|s| s.data_dir.clone()))
            .unwrap_or_default()
    }

    /// Current OS identifier (`macos`, `windows`, `linux`, `android`, `ios`).
    pub fn target_os() -> String {
        std::env::consts::OS.to_owned()
    }

    /// Current CPU architecture (`aarch64`, `x86_64`, etc.).
    pub fn target_arch() -> String {
        std::env::consts::ARCH.to_owned()
    }

    /// Returns a JSON array of installed third-party Android package names on Android
    /// (gracefully returns `"[]"` on desktop or when OS restricts package queries).
    pub fn installed_apps() -> String {
        #[cfg(target_os = "android")]
        {
            let mut pkgs: Vec<String> = Vec::new();
            if let Ok(out) = std::process::Command::new("pm")
                .args(["list", "packages", "-3"])
                .output()
                && out.status.success()
            {
                let text = String::from_utf8_lossy(&out.stdout);
                for line in text.lines() {
                    if let Some(pkg) = line.trim().strip_prefix("package:") {
                        let p = pkg.trim();
                        if !p.is_empty() && p != "dev.hoshina.studio" {
                            pkgs.push(p.to_owned());
                        }
                    }
                }
            }
            pkgs.sort();
            pkgs.dedup();
            let mut json = String::from("[");
            for (i, p) in pkgs.iter().enumerate() {
                if i > 0 {
                    json.push(',');
                }
                json.push('"');
                for ch in p.chars() {
                    if ch == '"' || ch == '\\' {
                        json.push('\\');
                    }
                    json.push(ch);
                }
                json.push('"');
            }
            json.push(']');
            return json;
        }
        #[cfg(not(target_os = "android"))]
        {
            "[]".into()
        }
    }
}
