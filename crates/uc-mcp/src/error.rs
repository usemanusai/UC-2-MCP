//! Error surface for the UC-2 MCP server.
//!
//! Every tool handler returns [`ToolResult`]; the dispatcher converts a
//! [`UcMcpError`] into either a tool-level error result (the caller sees the
//! message) or a JSON-RPC protocol error (the request could not be routed).

use rmcp::model::ErrorData;

/// Failures raised by the MCP server or the UC-2 subsystems it wraps.
#[derive(Debug, thiserror::Error)]
pub enum UcMcpError {
    /// The requested session id is not registered.
    #[error("unknown session '{0}'; call mcp_uc_browser_launch or mcp_uc_list_sessions")]
    UnknownSession(String),

    /// No session exists and none was named.
    #[error("no browser session is active; call mcp_uc_browser_launch first")]
    NoSession,

    /// The session registry is at capacity.
    #[error("session limit reached ({limit}); close a session with mcp_uc_browser_close")]
    SessionLimit {
        /// Configured maximum.
        limit: usize,
    },

    /// A caller-supplied argument is unusable.
    #[error("invalid argument: {0}")]
    InvalidArgument(String),

    /// The requested capability is not available on this host or build.
    #[error("unsupported: {0}")]
    Unsupported(String),

    /// A bounded operation exceeded its deadline.
    #[error("timeout: {0}")]
    Timeout(String),

    /// Chrome process kernel failure.
    #[error("browser error: {0}")]
    Browser(#[from] uc_browser::BrowserError),

    /// Host integration failure.
    #[error("environment error: {0}")]
    Env(#[from] uc_env::EnvError),

    /// Selector kernel failure.
    #[error("kernel error: {0}")]
    Kernel(#[from] uc_kernel::KernelError),

    /// Reporting failure.
    #[error("reporting error: {0}")]
    Reporting(#[from] uc_reporting::ReportingError),

    /// Core runtime failure.
    #[error("core error: {0}")]
    Core(#[from] uc_core::UcError),

    /// Filesystem failure.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    /// Filesystem failure against a named path.
    ///
    /// A bare `io error: Permission denied` tells an operator nothing about
    /// which mount is misconfigured, and the container constraints ARTEX
    /// applies make that the most likely failure at startup.
    #[error("io error at {path}: {source}")]
    IoAt {
        /// Path the failed operation targeted.
        path: String,
        /// Underlying failure.
        source: std::io::Error,
    },

    /// JSON encoding or decoding failure.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

impl UcMcpError {
    /// Attach a path to a filesystem failure.
    pub fn io_at(path: impl AsRef<std::path::Path>, source: std::io::Error) -> Self {
        UcMcpError::IoAt {
            path: path.as_ref().display().to_string(),
            source,
        }
    }

    /// Whether the caller can fix this by changing its request.
    pub fn is_caller_error(&self) -> bool {
        matches!(
            self,
            UcMcpError::UnknownSession(_)
                | UcMcpError::NoSession
                | UcMcpError::InvalidArgument(_)
                | UcMcpError::SessionLimit { .. }
        )
    }

    /// Convert into the JSON-RPC error the transport reports.
    ///
    /// Caller mistakes become `-32602 invalid_params`; everything else is an
    /// internal error whose message still reaches the caller's log.
    pub fn into_error_data(self) -> ErrorData {
        if self.is_caller_error() {
            ErrorData::invalid_params(self.to_string(), None)
        } else {
            ErrorData::internal_error(self.to_string(), None)
        }
    }
}

/// Result alias used by every tool handler.
pub type ToolResult<T> = std::result::Result<T, UcMcpError>;
