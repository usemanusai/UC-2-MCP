//! Shared server state.
//!
//! One [`ServerState`] is created per process and cloned into every transport
//! session, so a browser launched over STDIO is visible to a call arriving over
//! Streamable HTTP.

use std::sync::Arc;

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
        }))
    }

    /// Kill every browser and flush telemetry.
    pub async fn shutdown(&self) {
        let killed = self.sessions.shutdown_all().await;
        if killed > 0 {
            tracing::info!("[uc-mcp] terminated {killed} browser session(s)");
        }
    }
}
