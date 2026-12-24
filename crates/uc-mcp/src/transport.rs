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

/// Host allow-list for the Streamable HTTP transport.
///
/// rmcp matches the request's `Host` header exactly. A wildcard bind accepts
/// whatever address the container or host is reached on, so the list is left
/// empty (rmcp treats an empty list as "allow all") and the caller warns that
/// the transport has no authentication.
pub fn allowed_hosts_for(bind: &str, port: u16) -> Vec<String> {
    let trimmed = bind.trim();
    if trimmed.is_empty() || matches!(trimmed, "0.0.0.0" | "::" | "[::]") {
        return Vec::new();
    }
    let mut hosts = vec![
        "localhost".to_string(),
        "127.0.0.1".to_string(),
        "::1".to_string(),
    ];
    if !hosts.iter().any(|host| host == trimmed) {
        hosts.push(trimmed.to_string());
    }
    hosts.push(format!("{trimmed}:{port}"));
    hosts
}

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
    http_config.allowed_hosts = allowed_hosts_for(bind, port);
    if http_config.allowed_hosts.is_empty() {
        tracing::warn!(
            "[uc-mcp] HTTP transport is bound to {bind}:{port} with no Host allow-list and no authentication; keep it on a trusted network"
        );
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wildcard_bind_allows_any_host() {
        assert!(allowed_hosts_for("0.0.0.0", 8790).is_empty());
        assert!(allowed_hosts_for("::", 8790).is_empty());
    }

    #[test]
    fn a_specific_bind_keeps_loopback_and_the_bound_host() {
        let hosts = allowed_hosts_for("172.17.0.2", 8790);
        assert!(hosts.contains(&"localhost".to_string()));
        assert!(hosts.contains(&"127.0.0.1".to_string()));
        assert!(hosts.contains(&"172.17.0.2".to_string()));
        assert!(hosts.contains(&"172.17.0.2:8790".to_string()));
    }
}
