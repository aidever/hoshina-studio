//! Headless Hoshina Studio server / intranet exit-node daemon.
//!
//! Runs the full pure-Rust core (subscriptions, profiles, JS sandbox, MCP server,
//! meow-rs proxy, EasyTier P2P mesh, and NFrp fallback tunnel) without any GUI
//! dependencies — ideal for home Linux servers, NAS, routers, or Docker.

use hoshina_core::{ServerOptions, start_server};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,easytier=warn".into()),
        )
        .try_init();

    let database_url =
        std::env::var("DATABASE_URL").unwrap_or_else(|_| "sqlite://hoshina.db".into());
    let bind_addr = std::env::var("BIND_ADDR").unwrap_or_else(|_| "127.0.0.1:3001".into());

    let server = start_server(ServerOptions {
        database_url,
        bind_addr,
        auto_start_vpn: true,
        enable_cors: true,
    })
    .await?;

    println!(
        "Hoshina Daemon v{} listening on {}",
        hoshina_core::core_version(),
        server.base_url
    );

    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = term.recv() => {},
        }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c().await?;
    }

    println!("Shutting down Hoshina Daemon...");
    server.stop().await;
    Ok(())
}
