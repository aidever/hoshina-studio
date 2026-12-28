//! Native Rust `nshm` bridge for the Hoshina Studio cross-platform NSH app.
//!
//! Runs `hoshina-core` in-process on macOS arm64, Windows amd64, Linux amd64,
//! and Android (arm64-v8a / x86_64) on a dedicated background Tokio runtime and
//! exposes its local loopback API URL directly to TSX.

use nsh_core::prelude::*;
use std::{
    path::PathBuf,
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

fn default_data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("HOSHINA_DATA_DIR")
        && !dir.trim().is_empty()
    {
        return PathBuf::from(dir);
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
                    if std::fs::create_dir_all(&candidate).is_ok() {
                        return candidate;
                    }
                }
            }
        }
        if let Ok(tmpdir) = std::env::var("TMPDIR")
            && !tmpdir.trim().is_empty()
        {
            let candidate = PathBuf::from(tmpdir).join("hoshina-studio");
            if std::fs::create_dir_all(&candidate).is_ok() {
                return candidate;
            }
        }
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.trim().is_empty()
        && home != "/"
    {
        return PathBuf::from(home).join(".hoshina-studio");
    }
    if let Ok(appdata) = std::env::var("APPDATA")
        && !appdata.trim().is_empty()
    {
        return PathBuf::from(appdata).join("HoshinaStudio");
    }
    std::env::temp_dir().join("hoshina-studio")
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
        let cell = EMBEDDED.get_or_init(|| Mutex::new(None));
        let mut guard = cell.lock().unwrap();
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
            let dir = custom_data_dir
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(default_data_dir);
            let _ = std::fs::create_dir_all(&dir);
            let db_path = dir.join("hoshina.db");
            (
                format!("sqlite://{}", db_path.to_string_lossy()),
                dir.to_string_lossy().into_owned(),
            )
        };

        let (tx, rx) = std::sync::mpsc::channel::<Result<String, String>>();
        std::thread::Builder::new()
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
                        database_url: db_url,
                        bind_addr: "127.0.0.1:0".into(),
                        auto_start_vpn: !in_memory,
                        enable_cors: true,
                    };
                    match hoshina_core::start_server(opts).await {
                        Ok(server) => {
                            let url = server.base_url.clone();
                            let _ = tx.send(Ok(url));
                            server.shutdown.cancelled().await;
                        }
                        Err(e) => {
                            let _ = tx.send(Err(format!("start_server failed: {e}")));
                        }
                    }
                });
            })
            .ok();

        match rx.recv() {
            Ok(Ok(url)) => {
                *guard = Some(EmbeddedState {
                    base_url: url.clone(),
                    data_dir: dir_label,
                });
                url
            }
            _ => String::new(),
        }
    }

    /// Core engine version string.
    pub fn version() -> String {
        hoshina_core::core_version().to_owned()
    }

    /// Current compiled target operating system (`macos`, `windows`, `linux`, `android`).
    pub fn target_os() -> String {
        std::env::consts::OS.to_owned()
    }

    /// Current compiled target CPU architecture (`aarch64`, `x86_64`, ...).
    pub fn target_arch() -> String {
        std::env::consts::ARCH.to_owned()
    }

    /// Active data directory path used by the embedded SQLite database.
    pub fn data_dir() -> String {
        EMBEDDED
            .get()
            .and_then(|m| m.lock().ok())
            .and_then(|g| g.as_ref().map(|s| s.data_dir.clone()))
            .unwrap_or_default()
    }
}
