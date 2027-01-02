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
use crate::tools::extension_forge::{self, ForgeCaptchaExtensionArgs};
use crate::tools::interact::{self, InteractHumanArgs};
use crate::tools::locate::{self, AccessibilityTreeArgs, LocateElementArgs};
use crate::tools::network::{self, CaptureNetworkArgs};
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
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Instructions sent to the client with the handshake.
pub const SERVER_INSTRUCTIONS: &str = "\
UC-2 stealth browser engine exposed as MCP tools for ARTEX-RAVERSE workers.

Call mcp_uc_browser_launch first: it starts Chrome behind the ARTEX recording \
proxy and returns a session_id. Every other tool accepts that session_id and \
falls back to the most recently launched session when it is omitted.

Element resolution is four-tier: pass explicit_selector for Tier 1, a field \
role for the 9,936-selector heuristic corpus in Tier 2, neither for the \
deterministic DOM tree search in Tier 3, and the REA extension's live selector \
map for Tier 4. Interactions use Bézier cursor paths and Gaussian typing \
jitter, so they take real wall-clock time.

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

    /// Run one tool body under the configured per-call deadline.
    async fn with_timeout<F>(&self, tool: &'static str, body: F) -> ToolResult<Value>
    where
        F: Future<Output = ToolResult<Value>>,
    {
        let limit = self.state.config.tool_timeout;
        match tokio::time::timeout(limit, body).await {
            Ok(outcome) => outcome,
            Err(_) => Err(crate::error::UcMcpError::Timeout(format!(
                "{tool} exceeded the {}s tool deadline",
                limit.as_secs()
            ))),
        }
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
        let outcome = self.with_timeout(tool, body).await;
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
        let outcome = self
            .with_timeout("mcp_uc_browser_launch", browser::launch(&self.state, args))
            .await;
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
        description = "Locates target HTML elements using UC-2's four-tier resolver: explicit selector, 9,936-selector heuristic corpus, DOM tree search, then the REA extension's live selector map. When explicit_selector is supplied, strict_explicit (default true) rejects a lower-tier fallback with resolved=false, fallback=true, requested_selector, and fallback_selector instead of silently accepting a different element; set strict_explicit=false to keep the fallback resolved with the same metadata."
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
        description = "Resolves a verification challenge through in-browser solving, the local CPU OCR tier, the solver extensions, a Claude proxy bridge health probe, or provider APIs. Each path reports its own outcome, measured from the page where a token exists."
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
        description = "Lists the ten-entry UC-2 solver catalogue (eight Chrome Web Store packages plus the local REA capture suite and the local inpainting slider solver) with CAPTCHA capabilities, host scopes, priority, and required credentials. Merges the external uc-solver-registry index over the built-in records once per process and reports the registry state."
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
        name = "mcp_uc_autonomous_captcha_extension_forge",
        description = "Trigger and laboratory for the autonomous-captcha-extension-forge skill: the AI that discovered an uncovered CAPTCHA family develops the Manifest V3 Chrome extension itself. action \"trigger\" (default) serves the SKILL.md with the related autonomous-reinforcement-learning, autonomous-rea-full-capture and autonomous-challenge-forge skills, opens a workspace and reports catalogue coverage; \"capture\" records live REA page evidence (snapshot, HAR, API, OpenAPI, headful screenshots) from the Chrome session; \"ocr\" runs the existing local OCR tier with its 11-judge panel and records votes/share/agreement/candidates; \"sample\" records real observations into the RL corpus (outcome, verdict class, timing, arithmetic check, reward, visual-signature cluster, OCR link); \"evaluate\" replays policy candidates over the real samples; \"trial\" records live canary trials and promotes a policy only when its offline gate passed and its trials are proven (~8/10); \"validate\" checks the AI-written extension (Manifest V3, real PNG icons, referenced files, no remote code or embedded credentials); \"package\" builds a deterministic zip with a pinned sha256; \"register\" admits the proven extension into the uc-solver-registry Google Chrome Extensions catalogue (registry_dir writes registry/extensions/<slug>.json and rebuilds index.json and the README table; registry_index merges a local index.json) only after validation, a promoted policy and proven trials; \"rollback\" removes a registered record; \"status\" reports every gate."
    )]
    async fn autonomous_captcha_extension_forge(
        &self,
        Parameters(args): Parameters<ForgeCaptchaExtensionArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.dispatch(
            extension_forge::TOOL_NAME,
            None,
            extension_forge::forge_captcha_extension(&self.state, args),
        )
        .await
    }

    #[tool(
        name = "mcp_uc_capture_page_evidence",
        description = "Asks the REA capture extension for the current page's login-form selectors (six strategies per field) and its passive anti-bot verdict, returning both as one evidence record. challenge_stage classifies where a challenge sits: clear, page_challenge, inline_form_captcha, inline_or_page_challenge, or challenge, with recommended_action and the matched categories; blocked_page reports title/challenge-summary block markers as a diagnostic for egress or risk blocks. Set include_snapshot for innerHTML/outerHTML, visible text, every form, storage key names, resource hosts, and a post-login read. Set include_har/include_api/include_openapi for the redacted CDP network capture: HAR 1.2 with headers, cookies, timings, and bodies, inferred API endpoint schemas, and an OpenAPI 3.1 document. Never fills a field and never exposes a cookie, token, or storage value."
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
        name = "mcp_uc_capture_network",
        description = "Captures the session's live network traffic as a redacted HAR 1.2 document, an API endpoint inventory with inferred request/response schemas, and an OpenAPI 3.1 document. The CDP Network domain is enabled at launch, so the capture spans the launch document, XHR/fetch, WebSockets, and server-sent events. Response bodies are fetched while Chrome holds them; sensitive headers, cookies, query/form parameters, and JSON keys are redacted. Optionally writes har.json, api.json, and openapi.json to output_dir."
    )]
    async fn capture_network(
        &self,
        Parameters(args): Parameters<CaptureNetworkArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = args.session_id.clone();
        self.dispatch(
            "mcp_uc_capture_network",
            session,
            network::capture_network(&self.state, args),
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
            forge_root: dir.path().join("forge"),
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

    #[tokio::test]
    async fn a_tool_call_past_the_deadline_times_out() {
        let dir = tempfile::tempdir().unwrap();
        let state = ServerState::new(crate::config::ServerConfig {
            settings_path: None,
            egress_proxy: None,
            telemetry_db: dir.path().join("telemetry.sqlite"),
            profile_root: dir.path().join("profiles"),
            forge_root: dir.path().join("forge"),
            chrome_binary: None,
            max_sessions: 2,
            tool_timeout: std::time::Duration::from_millis(10),
        })
        .await
        .unwrap();
        let server = UcMcpServer::new(state);
        let outcome = server
            .with_timeout("test", async {
                std::future::pending::<ToolResult<Value>>().await
            })
            .await;
        assert!(matches!(outcome, Err(crate::error::UcMcpError::Timeout(_))));
    }

    // Documentation parity: the README and docs tables are the published
    // catalog, so they must list exactly what this build registers and ships.

    use std::collections::{BTreeMap, BTreeSet};
    use std::path::{Path, PathBuf};

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("repository root")
    }

    fn read_doc(rel: &str) -> String {
        std::fs::read_to_string(repo_root().join(rel))
            .unwrap_or_else(|error| panic!("cannot read {rel}: {error}"))
    }

    /// Lines of the section whose heading is `heading` (e.g. `"## Tools"` or
    /// `"### Solver extensions"`), up to the next heading of the same or a
    /// higher level.
    fn section<'a>(text: &'a str, heading: &str) -> Vec<&'a str> {
        let level = heading.chars().take_while(|c| *c == '#').count();
        assert!(level >= 2, "heading `{heading}` needs at least two #");
        let mut lines = text.lines();
        let found = lines.by_ref().any(|line| line.trim_end() == heading);
        assert!(found, "missing `{heading}` section");
        lines
            .take_while(|line| {
                let hashes = line.chars().take_while(|c| *c == '#').count();
                !(hashes >= 1 && hashes <= level && line.chars().nth(hashes) == Some(' '))
            })
            .collect()
    }

    fn table_rows(lines: &[&str]) -> Vec<Vec<String>> {
        lines
            .iter()
            .filter(|line| line.starts_with("| `"))
            .map(|line| {
                line.split('|')
                    .map(|cell| cell.trim().to_string())
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    fn first_column(lines: &[&str]) -> Vec<String> {
        table_rows(lines)
            .into_iter()
            .map(|cells| cells[1].trim_matches('`').to_string())
            .collect()
    }

    fn documented_solvers(rel: &str, heading: &str) -> BTreeMap<String, u16> {
        let text = read_doc(rel);
        let lines = section(&text, heading);
        let rows = table_rows(&lines);
        assert!(
            !rows.is_empty(),
            "{rel} has no solver table under `{heading}`"
        );
        let mut out = BTreeMap::new();
        for cells in rows {
            let slug = cells[1].trim_matches('`').to_string();
            let priority: u16 = cells[3]
                .parse()
                .unwrap_or_else(|_| panic!("{rel}: {slug} has no numeric priority in column 3"));
            assert!(
                out.insert(slug.clone(), priority).is_none(),
                "{rel}: {slug} is listed twice"
            );
        }
        out
    }

    fn catalogue_solvers() -> BTreeMap<String, u16> {
        uc_env::solvers::solvers()
            .iter()
            .map(|solver| (solver.slug.to_string(), solver.priority))
            .collect()
    }

    fn skill_dirs(plugin_root: &Path) -> BTreeSet<String> {
        std::fs::read_dir(plugin_root.join("skills"))
            .unwrap_or_else(|error| panic!("cannot list {}/skills: {error}", plugin_root.display()))
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().join("SKILL.md").is_file())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn the_registered_tools_are_exactly_tool_names() {
        let registered: BTreeSet<String> = UcMcpServer::tool_router()
            .list_all()
            .into_iter()
            .map(|tool| tool.name.to_string())
            .collect();
        let declared: BTreeSet<String> = crate::TOOL_NAMES
            .iter()
            .map(|name| name.to_string())
            .collect();
        assert_eq!(
            registered, declared,
            "TOOL_NAMES drifted from the #[tool] handlers"
        );
        assert_eq!(
            registered.len(),
            crate::TOOL_NAMES.len(),
            "a tool is registered twice"
        );
    }

    #[test]
    fn readme_tools_table_matches_the_registered_tools() {
        let registered: BTreeSet<String> = UcMcpServer::tool_router()
            .list_all()
            .into_iter()
            .map(|tool| tool.name.to_string())
            .collect();
        let readme = read_doc("README.md");
        let listed = first_column(&section(&readme, "## Tools"));
        let documented: BTreeSet<String> = listed.iter().cloned().collect();
        assert_eq!(
            documented.len(),
            listed.len(),
            "README Tools table lists a tool twice"
        );
        assert_eq!(
            documented,
            registered,
            "README Tools table drifted from the registered tools: missing {:?}, extra {:?}",
            registered.difference(&documented).collect::<Vec<_>>(),
            documented.difference(&registered).collect::<Vec<_>>()
        );
    }

    #[test]
    fn solver_tables_match_the_catalogue() {
        let catalogue = catalogue_solvers();
        let readme = documented_solvers("README.md", "## Solver extensions");
        assert_eq!(
            readme, catalogue,
            "README Solver extensions table drifted from uc_env::solvers::SOLVERS"
        );
        let deployment = documented_solvers("docs/artex-deployment.md", "### Solver extensions");
        assert_eq!(
            deployment, catalogue,
            "docs/artex-deployment.md Solver extensions table drifted from uc_env::solvers::SOLVERS"
        );
    }

    #[test]
    fn readme_skills_table_matches_the_skills_directory() {
        let canonical = skill_dirs(&repo_root());
        assert!(!canonical.is_empty(), "skills/ has no SKILL.md folders");
        let readme = read_doc("README.md");
        let listed = first_column(&section(&readme, "## Skills"));
        let documented: BTreeSet<String> = listed.iter().cloned().collect();
        assert_eq!(
            documented.len(),
            listed.len(),
            "README Skills table lists a skill twice"
        );
        assert_eq!(
            documented,
            canonical,
            "README Skills table drifted from skills/: missing {:?}, extra {:?}",
            canonical.difference(&documented).collect::<Vec<_>>(),
            documented.difference(&canonical).collect::<Vec<_>>()
        );
    }

    #[test]
    fn plugin_bundle_matches_the_skills_directory() {
        let root = repo_root();
        let canonical = skill_dirs(&root);
        let bundle_root = root.join("plugins/uc-autonomous-login");
        let bundled = skill_dirs(&bundle_root);
        assert_eq!(
            bundled, canonical,
            "plugin bundle drifted from skills/: run scripts/sync-autonomous-login-bundle.sh"
        );
        for name in &canonical {
            let canonical_file =
                std::fs::read(root.join("skills").join(name).join("SKILL.md")).unwrap();
            let bundled_file =
                std::fs::read(bundle_root.join("skills").join(name).join("SKILL.md")).unwrap();
            assert_eq!(
                canonical_file, bundled_file,
                "plugin bundle copy of {name} is stale: run scripts/sync-autonomous-login-bundle.sh"
            );
        }
        let plugin_readme = read_doc("plugins/uc-autonomous-login/README.md");
        let listed = first_column(&section(&plugin_readme, "## Skills"));
        let documented: BTreeSet<String> = listed.iter().cloned().collect();
        assert_eq!(
            documented, canonical,
            "plugin README Skills table drifted from skills/"
        );
    }

    #[test]
    fn bundle_evals_cover_every_skill() {
        let evals: Value =
            serde_json::from_str(&read_doc("evals/evals.json")).expect("evals/evals.json parses");
        let covered: BTreeSet<String> = evals["evals"]
            .as_array()
            .expect("evals array")
            .iter()
            .filter_map(|entry| entry["expected_skill"].as_str())
            .filter(|skill| *skill != "none")
            .map(|skill| skill.to_string())
            .collect();
        let canonical = skill_dirs(&repo_root());
        assert_eq!(
            covered,
            canonical,
            "evals/evals.json does not cover every skill in skills/: missing {:?}, unknown {:?}",
            canonical.difference(&covered).collect::<Vec<_>>(),
            covered.difference(&canonical).collect::<Vec<_>>()
        );
    }

    #[test]
    fn deployment_doc_names_every_skill() {
        let doc = read_doc("docs/artex-deployment.md");
        for skill in skill_dirs(&repo_root()) {
            assert!(
                doc.contains(&format!("`{skill}`")),
                "docs/artex-deployment.md does not name the skill `{skill}`"
            );
        }
    }
}
