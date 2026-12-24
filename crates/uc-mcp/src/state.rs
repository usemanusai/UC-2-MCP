//! Shared server state.
//!
//! One [`ServerState`] is created per process and cloned into every transport
//! session, so a browser launched over STDIO is visible to a call arriving over
//! Streamable HTTP.

use std::sync::Arc;

use tokio::sync::RwLock;

use crate::config::ServerConfig;
use crate::error::ToolResult;
use crate::session::SessionRegistry;
use crate::telemetry::TelemetryStore;

/// Everything a tool handler needs.
pub struct ServerState {
    /// Resolved configuration.
    pub config: ServerConfig,
    /// Live browser sessions.
    pub sessions: SessionRegistry,
    /// SQLite telemetry store.
    pub telemetry: TelemetryStore,
    /// Runtime egress override set by `mcp_uc_configure_proxy`.
    egress_override: RwLock<Option<String>>,
}

impl ServerState {
    /// Build the state, opening the telemetry database.
    pub async fn new(config: ServerConfig) -> ToolResult<Arc<Self>> {
        let telemetry = TelemetryStore::open(config.telemetry_db.clone()).await?;
        let sessions = SessionRegistry::new(config.max_sessions);
        Ok(Arc::new(ServerState {
            config,
            sessions,
            telemetry,
            egress_override: RwLock::new(None),
        }))
    }

    /// Replace the runtime egress proxy override.
    pub async fn set_egress_override(&self, value: Option<String>) {
        *self.egress_override.write().await = value;
    }

    /// The configured egress proxy, with the runtime override taking priority.
    pub async fn egress_proxy(&self) -> Option<String> {
        if let Some(value) = self.egress_override.read().await.clone() {
            return Some(value);
        }
        self.config.egress_proxy.clone()
    }

    /// Kill every browser, stop the virtual display, and flush telemetry.
    pub async fn shutdown(&self) {
        let killed = self.sessions.shutdown_all().await;
        if killed > 0 {
            tracing::info!("[uc-mcp] terminated {killed} browser session(s)");
        }
        crate::display::shutdown_display();
    }
}
