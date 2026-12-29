//! Hoshina Studio pure-Rust cross-platform core.
//!
//! Embeds:
//! - Studio subscription/profile/JS/YAML/versioning engine (SQLite + Boa)
//! - MCP streamable-HTTP server + IdP + audit log
//! - Pure-Rust network engine (`meow-rs` + `easytier` P2P + `nfrp` fallback + failover)
//!
//! Can be started either standalone via `hoshina-daemon` or in-process inside
//! the `nsh` native app (`hoshina-native`) on macOS, Windows, Linux, and Android.

pub mod api;
pub mod auth;
pub mod db;
pub mod error;
pub mod fetcher;
pub mod filter;
pub mod mcp;
pub mod models;
pub mod operations;
pub mod parser;
pub mod platform;
pub mod runtime;
pub mod script_compat;
pub mod service;
pub mod source_write;
pub mod validation;
pub mod vpn;

use axum::{
    Router,
    extract::DefaultBodyLimit,
    routing::{delete, get, post, put},
};
use std::{net::SocketAddr, sync::Arc};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tower_http::cors::CorsLayer;

#[derive(Clone)]
pub struct App {
    pub db: sqlx::SqlitePool,
    pub jobs: Arc<tokio::sync::Semaphore>,
    pub mutations: Arc<tokio::sync::Mutex<()>>,
    pub vpn: Arc<vpn::Manager>,
    pub platform: Arc<platform::PlatformManager>,
}

#[derive(Clone, Debug)]
pub struct ServerOptions {
    pub database_url: String,
    pub bind_addr: String,
    pub auto_start_vpn: bool,
    pub enable_cors: bool,
}

impl Default for ServerOptions {
    fn default() -> Self {
        Self {
            database_url: "sqlite://hoshina.db".into(),
            bind_addr: "127.0.0.1:0".into(),
            auto_start_vpn: true,
            enable_cors: true,
        }
    }
}

pub struct HoshinaServer {
    pub addr: SocketAddr,
    pub base_url: String,
    pub state: App,
    pub shutdown: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl HoshinaServer {
    pub async fn stop(self) {
        self.shutdown.cancel();
        let _ = self.task.await;
    }
}

pub fn build_router(state: App, enable_cors: bool) -> Router {
    let mut router = Router::new()
        .route("/api/health", get(|| async { axum::Json(serde_json::json!({"ok": true, "core": "hoshina-core", "version": env!("CARGO_PKG_VERSION")})) }))
        // VPN (`meow-rs`)
        .route("/api/vpn/status", get(vpn::status))
        .route(
            "/api/vpn/preferences",
            get(vpn::preferences).put(vpn::save_preferences),
        )
        .route("/api/vpn/traffic", get(vpn::traffic))
        .route("/api/vpn/runtime", get(vpn::runtime))
        .route("/api/vpn/connections", get(vpn::connections))
        .route("/api/vpn/connections/{id}", delete(vpn::close_connection))
        .route("/api/vpn/check", post(vpn::check_connection))
        .route(
            "/api/vpn/selection",
            get(vpn::selection).put(vpn::save_selection),
        )
        .route("/api/vpn/start", post(vpn::start))
        .route("/api/vpn/stop", post(vpn::stop))
        .route("/api/vpn/mode", put(vpn::set_mode))
        .route("/api/vpn/nodes", get(vpn::nodes).put(vpn::choose_node))
        .route("/api/vpn/delay", post(vpn::test_delay))
        .route("/api/vpn/logs", get(vpn::logs).delete(vpn::clear_logs))
        // Cross-platform OS adaptations (Clash Verge Rev desktop + FlClash Android)
        .route("/api/platform/status", get(platform::get_status))
        .route(
            "/api/platform/config",
            get(platform::get_config).put(platform::save_config),
        )
        .route("/api/platform/sysproxy", post(platform::set_sysproxy))
        .route("/api/platform/autostart", post(platform::set_autostart))
        .route(
            "/api/platform/android/config",
            get(platform::get_android_config).put(platform::save_android_config),
        )
        .route(
            "/api/platform/service-script",
            get(platform::get_service_script),
        )
        .route("/api/platform/tun/authorize", post(platform::authorize_tun))
        // Zero-config Home-Tunnel Pairing (`hoshina-pair://v1/...`)
        .route("/api/vpn/tunnel/pair-code", get(vpn::tunnel_pair_code))
        .route("/api/vpn/tunnel/host", post(vpn::tunnel_host))
        .route("/api/vpn/tunnel/join", post(vpn::tunnel_join))
        .route("/api/vpn/tunnel/stop-all", post(vpn::tunnel_stop_all))
        // EasyTier P2P
        .route(
            "/api/vpn/p2p/config",
            get(vpn::p2p_get_config).put(vpn::p2p_save_config),
        )
        .route("/api/vpn/p2p/start", post(vpn::p2p_start))
        .route("/api/vpn/p2p/stop", post(vpn::p2p_stop))
        .route("/api/vpn/p2p/status", get(vpn::p2p_status))
        .route("/api/vpn/p2p/client-config", get(vpn::p2p_client_config))
        // NFrp (Rust-Frp) fallback
        .route(
            "/api/vpn/nfrp/config",
            get(vpn::nfrp_get_config).put(vpn::nfrp_save_config),
        )
        .route("/api/vpn/nfrp/start", post(vpn::nfrp_start))
        .route("/api/vpn/nfrp/stop", post(vpn::nfrp_stop))
        .route("/api/vpn/nfrp/status", get(vpn::nfrp_status))
        // Automatic P2P -> NFrp Failover
        .route(
            "/api/vpn/failover/config",
            get(vpn::failover_get_config).put(vpn::failover_save_config),
        )
        .route("/api/vpn/failover/start", post(vpn::failover_start))
        .route("/api/vpn/failover/stop", post(vpn::failover_stop))
        .route("/api/vpn/failover/status", get(vpn::failover_status))
        .route("/api/vpn/failover/switch", post(vpn::failover_switch))
        // Subscriptions, Profiles, Versions, Settings
        .route("/api/subscriptions/refresh", post(api::refresh_all))
        .route(
            "/api/subscriptions/quick-import",
            post(api::quick_import_subscriptions),
        )
        .route(
            "/api/rules/presets",
            get(api::get_rule_presets).put(api::save_rule_presets),
        )
        .route("/api/daemon/connect-uri", get(api::daemon_connect_uri))
        .route(
            "/api/subscriptions/{id}/refresh",
            post(api::refresh_subscription),
        )
        .route("/api/auth", get(api::auth_info))
        .route("/api/cache", delete(api::clear_cache))
        .route("/api/settings", get(api::settings).put(api::save_settings))
        .route(
            "/api/settings/script-tools",
            get(api::script_tools).put(api::save_script_tools),
        )
        .route(
            "/api/subscriptions",
            get(api::subscriptions).post(api::create_subscription),
        )
        .route("/api/subscriptions/{id}/raw", get(api::subscription_raw))
        .route(
            "/api/subscriptions/{id}/nodes",
            get(api::subscription_nodes),
        )
        .route(
            "/api/subscriptions/{id}",
            put(api::update_subscription).delete(api::delete_subscription),
        )
        .route(
            "/api/profiles",
            get(api::profiles).post(api::create_profile),
        )
        .route(
            "/api/profiles/{id}",
            put(api::update_profile).delete(api::delete_profile),
        )
        .route(
            "/api/profiles/{id}/versions",
            post(operations::versions::web),
        )
        .route(
            "/api/profiles/{id}/history/{revision}/yaml",
            get(operations::artifact::download),
        )
        .route("/api/profiles/{id}/history", get(api::profile_history))
        .route(
            "/api/profiles/{id}/history/{revision}/restore",
            post(api::restore_profile),
        )
        .route("/api/profiles/{id}/test", post(api::test_profile))
        .route("/sub/{id}", get(api::subscription_output))
        .merge(mcp::admin::routes())
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth::protect,
        ))
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
        .merge(mcp::transport::routes(&state));

    if enable_cors {
        router = router.layer(CorsLayer::permissive());
    }

    router.with_state(state)
}

pub async fn init_app(database_url: &str) -> anyhow::Result<App> {
    vpn::init_geodata(database_url);
    let db = db::init(database_url)
        .await
        .map_err(|e| anyhow::anyhow!("init db failed: {}", e.2))?;
    if let Err(e) = db::get::<models::Settings>(&db, "settings", "global").await {
        if e.0 == axum::http::StatusCode::NOT_FOUND {
            db::put(&db, "settings", "global", &models::Settings::default(), false)
                .await
                .map_err(|e| anyhow::anyhow!("init settings failed: {}", e.2))?;
        } else {
            return Err(anyhow::anyhow!("load settings failed: {}", e.2));
        }
    }
    auth::validate_env().map_err(|e| anyhow::anyhow!("{e}"))?;
    operations::init(&db)
        .await
        .map_err(|e| anyhow::anyhow!("init operations failed: {}", e.2))?;

    Ok(App {
        db,
        jobs: Arc::new(tokio::sync::Semaphore::new(4)),
        mutations: Arc::new(tokio::sync::Mutex::new(())),
        vpn: Arc::new(vpn::Manager::new()),
        platform: Arc::new(platform::PlatformManager::new()),
    })
}

pub async fn start_server(opts: ServerOptions) -> anyhow::Result<HoshinaServer> {
    let state = init_app(&opts.database_url).await?;
    tokio::spawn(api::auto_update(state.clone()));
    if opts.auto_start_vpn {
        vpn::auto_start(state.clone()).await;
    }

    let router = build_router(state.clone(), opts.enable_cors);
    let listener = TcpListener::bind(&opts.bind_addr).await?;
    let addr = listener.local_addr()?;
    let base_url = format!("http://{addr}");

    let shutdown = CancellationToken::new();
    let cancel = shutdown.clone();
    let state_for_shutdown = state.clone();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move {
                cancel.cancelled().await;
                state_for_shutdown.platform.clear_system_proxy_if_active();
                state_for_shutdown.vpn.shutdown().await;
            })
            .await;
    });

    Ok(HoshinaServer {
        addr,
        base_url,
        state,
        shutdown,
        task,
    })
}

pub fn core_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
