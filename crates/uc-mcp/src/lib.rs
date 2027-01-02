//! UC-2 MCP server.
//!
//! Exposes the UC-2 stealth browser engine — the Chrome process kernel, the
//! four-tier element locator, the human biomechanical interaction models, and
//! the challenge resolution switchboard — as Model Context Protocol tools for
//! ARTEX-RAVERSE worker agents.
//!
//! The crate is a façade: every tool delegates to an existing UC-2 crate and
//! adds only the MCP surface (typed schemas, session lifetime, telemetry).
//! The extension forge is a trigger and a laboratory for the discovering AI:
//! `mcp_uc_autonomous_captcha_extension_forge` serves the
//! `autonomous-captcha-extension-forge` SKILL.md, captures live REA evidence
//! from the headful Chrome session, records the local OCR judge readings and
//! the reinforcement-learning corpus (samples, visual-signature map, policy
//! replay, live trials), validates and packages the Manifest V3 extension the
//! AI wrote, and admits it to the uc-solver-registry catalogue only when the
//! live trial gate is proven (~8/10).

pub mod config;
pub mod display;
pub mod error;
pub mod frame;
pub mod network_capture;
pub mod redact;
pub mod server;
pub mod session;
pub mod state;
pub mod telemetry;
pub mod tools;
pub mod transport;

pub use config::ServerConfig;
pub use error::{ToolResult, UcMcpError};
pub use server::{UcMcpServer, SERVER_INSTRUCTIONS, SERVER_NAME, SERVER_VERSION};
pub use session::{BrowserSession, SessionRegistry, SessionSummary};
pub use state::ServerState;
pub use telemetry::{ExportFormat, ExportReport, TelemetryStore, ToolCallRecord};

/// Names of every tool the server registers, in registration order.
///
/// Kept next to the handlers so ARTEX's anti-polling configuration can be
/// generated from the same list the server advertises.
pub const TOOL_NAMES: [&str; 17] = [
    "mcp_uc_browser_launch",
    "mcp_uc_browser_stealth",
    "mcp_uc_locate_element",
    "mcp_uc_extract_accessibility_tree",
    "mcp_uc_interact_human",
    "mcp_uc_resolve_challenge",
    "mcp_uc_configure_proxy",
    "mcp_uc_seed_session",
    "mcp_uc_list_solvers",
    "mcp_uc_capture_page_evidence",
    "mcp_uc_capture_network",
    "mcp_uc_export_telemetry",
    "mcp_uc_navigate",
    "mcp_uc_screenshot",
    "mcp_uc_browser_close",
    "mcp_uc_list_sessions",
    "mcp_uc_autonomous_captcha_extension_forge",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_name_is_prefixed_and_unique() {
        let mut seen = std::collections::HashSet::new();
        for name in TOOL_NAMES {
            assert!(
                name.starts_with("mcp_uc_"),
                "{name} lacks the mcp_uc_ prefix"
            );
            assert!(seen.insert(name), "{name} is registered twice");
        }
        assert_eq!(seen.len(), TOOL_NAMES.len());
    }
}
