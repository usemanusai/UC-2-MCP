//! MCP server definition: the tool registry and the handshake metadata.
//!
//! Every tool is a thin façade. Argument validation, session resolution, and
//! telemetry live in [`crate::tools`]; the UC-2 crates own the behaviour.

use std::future::Future;
use std::sync::Arc;
use std::time::Instant;

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ErrorData, Implementation, ServerCapabilities, ServerConfig};
use rmcp::{tool, tool_handler, tool_router, ServerHandler};
use serde_json::Value;

use crate::error::ToolResult;
use crate::state::ServerState;
use crate::tools::challenge::{self, ResolveChallengeArgs};
use crate::tools::evidence::{self, CapturePageEvidenceArgs};
use crate::tools::interact::{self, InteractHumanArgs};
use crate::tools::locate::{self, AccessibilityTreeArgs, LocateElementArgs};
use crate::tools::proxy::{self, ConfigureProxyArgs};
use crate::tools::seed::{self, SeedSessionArgs};
use crate::tools::solvers::{self, ListSolversArgs};
use crate::tools::telemetry::{self, ExportTelemetryArgs};
use crate::tools::{
    browser::{
        self, BrowserCloseArgs, BrowserLaunchArgs, BrowserStealthArgs, ListSessionsArgs,
        NavigateArgs, ScreenshotArgs,
    },
    finish_call,
};

/// Server name reported during `initialize`.
pub const SERVER_NAME: &str = "uc-mcp-server";

/// Server version reported during `initialize`.
pub const SERVER_VERSION: &str = "2.0.0";

/// Instructions sent to the client with the handshake.
pub const SERVER_INSTRUCTIONS: &str = "\
UC-2 stealth browser engine exposed as MCP tools for ARTEX-RAVERSE workers.

Call mcp_uc_browser_launch first: it starts Chrome behind the ARTEX recording \
proxy and returns a session_id. Every other tool accepts that session_id and \
falls back to the most recently launched session when it is omitted.

Element resolution is three-tier: pass explicit_selector for Tier 1, a field \
role for the 510-selector heuristic corpus in Tier 2, and neither for the \
deterministic DOM tree search in Tier 3. Interactions use Bézier cursor paths \
and Gaussian typing jitter, so they take real wall-clock time.

Close sessions with mcp_uc_browser_close; a leaked session keeps a Chrome \
process alive until the server exits.";

/// The MCP server.
#[derive(Clone)]
pub struct UcMcpServer {
    state: Arc<ServerState>,
}

#[tool_router]
impl UcMcpServer {
    /// Build a server over shared state.
    pub fn new(state: Arc<ServerState>) -> Self {
        UcMcpServer { state }
    }

    /// Shared state, for transports that need to shut it down.
    pub fn state(&self) -> &Arc<ServerState> {
        &self.state
    }

    /// Run one tool body and record it.
    async fn dispatch<F>(
        &self,
        tool: &'static str,
        session_id: Option<String>,
        body: F,
    ) -> Result<CallToolResult, ErrorData>
    where
        F: Future<Output = ToolResult<Value>>,
    {
        let started = Instant::now();
        let outcome = body.await;
        finish_call(&self.state, tool, session_id.as_deref(), started, outcome).await
    }

    #[tool(
        name = "mcp_uc_browser_launch",
        description = "Launches a Chrome browser engine instance with configuration parameters and proxy binding. Returns the session_id every other tool accepts."
    )]
    async fn browser_launch(
        &self,
        Parameters(args): Parameters<BrowserLaunchArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let started = Instant::now();
        let outcome = browser::launch(&self.state, args).await;
        let session = outcome
            .as_ref()
            .ok()
            .and_then(|value| value.get("session_id"))
            .and_then(Value::as_str)
            .map(str::to_string);
        finish_call(
            &self.state,
            "mcp_uc_browser_launch",
            session.as_deref(),
            started,
            outcome,
        )
        .await
    }

    #[tool(
        name = "mcp_uc_browser_stealth",
        description = "Evaluates fingerprint compliance and hardens the active browser session context with navigator, WebGL, canvas, and audio patches."
    )]
    async fn browser_stealth(
        &self,
        Parameters(args): Parameters<BrowserStealthArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = args.session_id.clone();
        self.dispatch(
            "mcp_uc_browser_stealth",
            session,
            browser::stealth(&self.state, args),
        )
        .await
    }

    #[tool(
        name = "mcp_uc_locate_element",
        description = "Locates target HTML elements using UC-2's 3-tier CSS fallback engine: explicit selector, 510-selector heuristic corpus, then DOM tree search."
    )]
    async fn locate_element(
        &self,
        Parameters(args): Parameters<LocateElementArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = args.session_id.clone();
        self.dispatch(
            "mcp_uc_locate_element",
            session,
            locate::locate_element(&self.state, args),
        )
        .await
    }

    #[tool(
        name = "mcp_uc_extract_accessibility_tree",
        description = "Returns the page's accessibility node graph as JSON, including roles, names, values, and parent/child links."
    )]
    async fn extract_accessibility_tree(
        &self,
        Parameters(args): Parameters<AccessibilityTreeArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = args.session_id.clone();
        self.dispatch(
            "mcp_uc_extract_accessibility_tree",
            session,
            locate::extract_accessibility_tree(&self.state, args),
        )
        .await
    }

    #[tool(
        name = "mcp_uc_interact_human",
        description = "Executes clicks or typing using Bézier cursor paths, Langevin micro-tremor, and Gaussian WPM typing jitter."
    )]
    async fn interact_human(
        &self,
        Parameters(args): Parameters<InteractHumanArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = args.session_id.clone();
        self.dispatch(
            "mcp_uc_interact_human",
            session,
            interact::interact_human(&self.state, args),
        )
        .await
    }

    #[tool(
        name = "mcp_uc_resolve_challenge",
        description = "Executes automated verification challenge resolution via in-browser solving, the local Claude OCR proxy bridge, or provider APIs."
    )]
    async fn resolve_challenge(
        &self,
        Parameters(args): Parameters<ResolveChallengeArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = args.session_id.clone();
        self.dispatch(
            "mcp_uc_resolve_challenge",
            session,
            challenge::resolve_challenge(&self.state, args),
        )
        .await
    }

    #[tool(
        name = "mcp_uc_configure_proxy",
        description = "Maps network proxies, handles round-robin or rotating selection, validates residential ASN quality, and reports the ARTEX egress binding."
    )]
    async fn configure_proxy(
        &self,
        Parameters(args): Parameters<ConfigureProxyArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = args.session_id.clone();
        self.dispatch(
            "mcp_uc_configure_proxy",
            session,
            proxy::configure_proxy(&self.state, args),
        )
        .await
    }

    #[tool(
        name = "mcp_uc_seed_session",
        description = "Seeds Chrome preferences, pre-authorizes solver extensions, and initializes isolated profile directories before a launch."
    )]
    async fn seed_session(
        &self,
        Parameters(args): Parameters<SeedSessionArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.dispatch(
            "mcp_uc_seed_session",
            None,
            seed::seed_session(&self.state, args),
        )
        .await
    }

    #[tool(
        name = "mcp_uc_list_solvers",
        description = "Lists the seven Chrome Web Store solver extensions in the UC-2 catalogue with their CAPTCHA capabilities, host scopes, priority, and required credentials."
    )]
    async fn list_solvers(
        &self,
        Parameters(args): Parameters<ListSolversArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.dispatch(
            "mcp_uc_list_solvers",
            None,
            solvers::list_solvers(&self.state, args),
        )
        .await
    }

    #[tool(
        name = "mcp_uc_capture_page_evidence",
        description = "Asks the REA capture extension for the current page's login-form selectors (six strategies per field) and its passive anti-bot verdict, returning both as one evidence record. Set include_snapshot to also get the page's innerHTML and outerHTML, its visible text, every form, storage key names, resource hosts, and an honest post-login read. Never fills a field and never reads a cookie or storage value."
    )]
    async fn capture_page_evidence(
        &self,
        Parameters(args): Parameters<CapturePageEvidenceArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = args.session_id.clone();
        self.dispatch(
            "mcp_uc_capture_page_evidence",
            session,
            evidence::capture_page_evidence(&self.state, args),
        )
        .await
    }

    #[tool(
        name = "mcp_uc_export_telemetry",
        description = "Exports solver statistics, session execution logs, and structured findings as JSON or CSV for ARTEX exploration records."
    )]
    async fn export_telemetry(
        &self,
        Parameters(args): Parameters<ExportTelemetryArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = args.session_id.clone();
        self.dispatch(
            "mcp_uc_export_telemetry",
            session,
            telemetry::export_telemetry(&self.state, args),
        )
        .await
    }

    #[tool(
        name = "mcp_uc_navigate",
        description = "Navigates the attached page to a URL and waits for the document to reach readyState complete."
    )]
    async fn navigate(
        &self,
        Parameters(args): Parameters<NavigateArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = args.session_id.clone();
        self.dispatch(
            "mcp_uc_navigate",
            session,
            browser::navigate(&self.state, args),
        )
        .await
    }

    #[tool(
        name = "mcp_uc_screenshot",
        description = "Captures a PNG of the attached page, either inline as base64 or written to a path for evidence binding."
    )]
    async fn screenshot(
        &self,
        Parameters(args): Parameters<ScreenshotArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = args.session_id.clone();
        self.dispatch(
            "mcp_uc_screenshot",
            session,
            browser::screenshot(&self.state, args),
        )
        .await
    }

    #[tool(
        name = "mcp_uc_browser_close",
        description = "Terminates one browser session, or every session when no session_id is given, and releases its Chrome processes."
    )]
    async fn browser_close(
        &self,
        Parameters(args): Parameters<BrowserCloseArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = args.session_id.clone();
        self.dispatch(
            "mcp_uc_browser_close",
            session,
            browser::close(&self.state, args),
        )
        .await
    }

    #[tool(
        name = "mcp_uc_list_sessions",
        description = "Lists live browser sessions with their debugging ports, profiles, egress proxies, and served call counts."
    )]
    async fn list_sessions(
        &self,
        Parameters(args): Parameters<ListSessionsArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.dispatch(
            "mcp_uc_list_sessions",
            None,
            browser::list_sessions(&self.state, args),
        )
        .await
    }
}

#[tool_handler]
impl ServerHandler for UcMcpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(SERVER_NAME, SERVER_VERSION))
            .with_instructions(SERVER_INSTRUCTIONS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_handshake_advertises_tools_and_identity() {
        let dir = tempfile::tempdir().unwrap();
        let state = ServerState::new(crate::config::ServerConfig {
            settings_path: None,
            egress_proxy: None,
            telemetry_db: dir.path().join("telemetry.sqlite"),
            profile_root: dir.path().join("profiles"),
            chrome_binary: None,
            max_sessions: 2,
            tool_timeout: std::time::Duration::from_secs(30),
        })
        .await
        .unwrap();
        let server = UcMcpServer::new(state);
        let info = server.get_info();
        assert!(info.capabilities.tools.is_some());
        assert_eq!(info.server_info.name, SERVER_NAME);
        assert_eq!(info.server_info.version, SERVER_VERSION);
        assert!(info.instructions.is_some());
    }
}
