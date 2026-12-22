//! Transports.
//!
//! ARTEX speaks MCP over STDIO for child-process servers and over Streamable
//! HTTP for containerised ones, so both are served from the same state: a
//! browser launched over one transport is visible to calls arriving on the other.

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::Context;
use rmcp::transport::stdio;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::ServiceExt;

use crate::server::UcMcpServer;
use crate::state::ServerState;

/// Path the Streamable HTTP transport is mounted on.
pub const HTTP_PATH: &str = "/mcp";

/// Serve MCP over STDIO until the client closes the pipe.
pub async fn serve_stdio(state: Arc<ServerState>) -> anyhow::Result<()> {
    let server = UcMcpServer::new(Arc::clone(&state));
    tracing::info!("[uc-mcp] serving MCP over STDIO");
    let running = server
        .serve(stdio())
        .await
        .context("MCP handshake over STDIO failed")?;
    let reason = running
        .waiting()
        .await
        .context("STDIO service task failed")?;
    tracing::info!("[uc-mcp] STDIO transport closed: {reason:?}");
    state.shutdown().await;
    Ok(())
}

/// Serve MCP over Streamable HTTP until the process is stopped.
pub async fn serve_http(state: Arc<ServerState>, bind: &str, port: u16) -> anyhow::Result<()> {
    let address: SocketAddr = format!("{bind}:{port}")
        .parse()
        .with_context(|| format!("invalid bind address '{bind}:{port}'"))?;

    let factory_state = Arc::clone(&state);
    let mut http_config = StreamableHttpServerConfig::default();
    // The transport is bound to a container network, so the loopback-only
    // default would reject every request ARTEX sends.
    http_config.allowed_hosts = vec![
        "localhost".to_string(),
        "127.0.0.1".to_string(),
        bind.to_string(),
        format!("{bind}:{port}"),
    ];
    let service = StreamableHttpService::new(
        move || Ok(UcMcpServer::new(Arc::clone(&factory_state))),
        LocalSessionManager::default().into(),
        http_config,
    );

    let router = axum::Router::new().nest_service(HTTP_PATH, service);
    let listener = tokio::net::TcpListener::bind(address)
        .await
        .with_context(|| format!("could not bind {address}"))?;
    tracing::info!("[uc-mcp] serving MCP over HTTP at http://{address}{HTTP_PATH}");

    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("HTTP server failed")?;

    state.shutdown().await;
    Ok(())
}

/// Resolve when the process is asked to stop.
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("[uc-mcp] shutdown signal received");
}
