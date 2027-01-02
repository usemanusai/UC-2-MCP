//! Browser lifecycle tools: launch, stealth, navigate, screenshot, close, list.
//!
//! Every handler delegates to `uc-browser`, which owns the Chrome process
//! kernel, the DevTools readiness contract, and the fingerprint patch set.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

use uc_browser::page::AutomationPage;
use uc_browser::solver_switchboard::{switchboard_arguments, SolverSwitchboard};
use uc_browser::stealth::{apply_stealth, install_stealth_source, probe_stealth};
use uc_browser::tab_monitor::port_open;
use uc_browser::{
    find_free_port, launch_with_retries, CdpSession, DeviceFingerprint, LaunchOptions, RetryPolicy,
};
use uc_personas::StealthPersonaGenerator;

use crate::config::ensure_dir;
use crate::error::{ToolResult, UcMcpError};
use crate::network_capture::{flush_events, NetworkRecorder};
use crate::session::{
    validate_profile_directory, validate_session_id, BrowserSession, SessionHandle,
};
use crate::state::ServerState;

/// Default debugging port from the tool contract.
pub const DEFAULT_DEBUG_PORT: u16 = 9222;

/// Port probe timeout when checking whether a port is already bound.
const PORT_PROBE_TIMEOUT: Duration = Duration::from_millis(250);

/// Arguments for `mcp_uc_browser_launch`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct BrowserLaunchArgs {
    /// Target web application URL.
    pub target_url: String,
    /// Headless or headed execution mode.
    #[serde(default = "default_true")]
    pub headless_mode: bool,
    /// Remote debugging port; `0` picks a free port automatically.
    #[serde(default = "default_debug_port")]
    pub debug_port: u16,
    /// Egress proxy URL; defaults to `ARTEX_EGRESS_PROXY_URL`.
    #[serde(default = "default_egress_proxy")]
    pub egress_proxy: String,
    /// User-Agent string override.
    #[serde(default)]
    pub custom_user_agent: Option<String>,
    /// Profile sandbox path; a per-session directory is created when omitted.
    #[serde(default)]
    pub profile_path: Option<String>,
    /// Profile name inside the sandbox (`Default` when omitted).
    #[serde(default)]
    pub profile_directory: Option<String>,
    /// Explicit session id; generated when omitted.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Seed for the behavioural persona and interaction RNG.
    #[serde(default)]
    pub persona_seed: Option<u64>,
    /// Override whether the fingerprint stealth payload runs at all.
    #[serde(default)]
    pub fingerprint_patches: Option<bool>,
    /// Override the WebGL vendor/renderer patch.
    #[serde(default)]
    pub fingerprint_webgl: Option<bool>,
    /// Override the canvas noise patch.
    #[serde(default)]
    pub fingerprint_canvas: Option<bool>,
    /// Override the audio noise patch.
    #[serde(default)]
    pub fingerprint_audio: Option<bool>,
    /// Host suffixes that bypass the egress proxy (Chrome --proxy-bypass-list).
    #[serde(default)]
    pub proxy_bypass: Vec<String>,
    /// Unpacked extension directories to load.
    #[serde(default)]
    pub extension_dirs: Vec<String>,
    /// Deadline for Chrome to answer on its DevTools port.
    #[serde(default = "default_launch_timeout")]
    pub timeout_secs: u64,
    /// Launch attempts before the call fails.
    #[serde(default = "default_launch_attempts")]
    pub max_attempts: usize,
}

fn default_debug_port() -> u16 {
    DEFAULT_DEBUG_PORT
}

/// Default egress proxy: the configured ARTEX recording proxy, the task's
/// scoped container proxy, or the compose service name when neither is set.
fn default_egress_proxy() -> String {
    crate::config::resolve_egress_proxy()
        .unwrap_or_else(|| crate::config::DEFAULT_EGRESS_PROXY.to_string())
}

fn default_launch_timeout() -> u64 {
    60
}

fn default_launch_attempts() -> usize {
    3
}

/// Branded desktop User-Agent for the running platform.
///
/// Used when a headless launch has no caller-supplied UA: Chrome's headless
/// build puts HeadlessChrome/<major> there and reports an 800x600 screen, and
/// risk engines treat that pair as automation.
pub fn desktop_user_agent(chrome_major: &str) -> String {
    let version = format!("{chrome_major}.0.0.0");
    #[cfg(target_os = "windows")]
    let platform = "Windows NT 10.0; Win64; x64";
    #[cfg(target_os = "macos")]
    let platform = "Macintosh; Intel Mac OS X 10_15_7";
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    let platform = "X11; Linux x86_64";
    format!("Mozilla/5.0 ({platform}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{version} Safari/537.36")
}

/// Arguments for `mcp_uc_browser_stealth`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct BrowserStealthArgs {
    /// Session to harden; defaults to the most recent session.
    #[serde(default)]
    pub session_id: Option<String>,
    /// `navigator.languages`, most preferred first.
    #[serde(default)]
    pub languages: Option<Vec<String>>,
    /// `navigator.vendor`.
    #[serde(default)]
    pub vendor: Option<String>,
    /// `navigator.platform`.
    #[serde(default)]
    pub platform: Option<String>,
    /// `UNMASKED_VENDOR_WEBGL` answer.
    #[serde(default)]
    pub webgl_vendor: Option<String>,
    /// `UNMASKED_RENDERER_WEBGL` answer.
    #[serde(default)]
    pub webgl_renderer: Option<String>,
    /// Apply the hairline rect fix.
    #[serde(default = "default_true")]
    pub fix_hairline: bool,
    /// `document`, `new_documents`, or `both`.
    #[serde(default = "default_install_mode")]
    pub install_mode: String,
    /// Read the patched values back after applying them.
    #[serde(default = "default_true")]
    pub probe: bool,
    /// Apply the anti-fingerprinting patches at all. Turn this off to register
    /// a no-op: the canvas and WebGL perturbations (getImageData/toDataURL
    /// noise) are themselves a signal to Aliyun's risk engine, so a solver must
    /// run this tool after the captcha rather than before it.
    #[serde(default = "default_true")]
    pub apply_patches: bool,
    /// Host suffixes (e.g. `example.com`) that never receive the patches, even
    /// when `apply_patches` is true. Matching is on the URL host or any parent
    /// domain, so `app.example.com` matches `example.com`.
    #[serde(default)]
    pub exclude_hosts: Vec<String>,
    /// Override the WebGL vendor/renderer noise for this call.
    #[serde(default)]
    pub patch_webgl: Option<bool>,
    /// Override the canvas getImageData/toDataURL noise for this call.
    #[serde(default)]
    pub patch_canvas: Option<bool>,
    /// Override the audio analyser noise for this call.
    #[serde(default)]
    pub patch_audio: Option<bool>,
}

fn default_true() -> bool {
    true
}

fn default_install_mode() -> String {
    "both".to_string()
}

/// Arguments for `mcp_uc_navigate`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct NavigateArgs {
    /// Session to drive; defaults to the most recent session.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Destination URL.
    pub url: String,
    /// Seconds to wait for `document.readyState === "complete"`.
    #[serde(default = "default_navigate_timeout")]
    pub timeout_secs: u64,
}

fn default_navigate_timeout() -> u64 {
    30
}

/// Arguments for `mcp_uc_screenshot`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ScreenshotArgs {
    /// Session to capture; defaults to the most recent session.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Write the PNG here instead of returning it inline.
    #[serde(default)]
    pub output_path: Option<String>,
    /// Capture the full scrollable page rather than the viewport.
    #[serde(default)]
    pub full_page: bool,
}

/// Arguments for `mcp_uc_browser_close`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct BrowserCloseArgs {
    /// Session to close; every session is closed when omitted.
    #[serde(default)]
    pub session_id: Option<String>,
}

/// Arguments for `mcp_uc_list_sessions`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListSessionsArgs {
    /// Include the resolved Chrome binary and profile root.
    #[serde(default)]
    pub include_config: bool,
}

/// Resolve the Chrome binary to launch.
pub fn resolve_chrome_binary(state: &ServerState) -> ToolResult<PathBuf> {
    if let Some(binary) = &state.config.chrome_binary {
        if binary.is_file() {
            return Ok(binary.clone());
        }
        return Err(UcMcpError::InvalidArgument(format!(
            "UC_MCP_CHROME_BINARY points at {} which is not a file",
            binary.display()
        )));
    }
    uc_env::find_chrome_binary().ok_or_else(|| {
        UcMcpError::Unsupported(
            "no Chrome installation found; set UC_MCP_CHROME_BINARY to the executable".to_string(),
        )
    })
}

/// Generate a session id.
fn new_session_id(rng: &mut StdRng) -> String {
    format!(
        "uc-{:016x}{:016x}",
        rng.random::<u64>(),
        rng.random::<u64>()
    )
}

/// Pick a debugging port that is not already bound.
fn choose_port(requested: u16) -> u16 {
    if requested != 0 && !port_open(requested, PORT_PROBE_TIMEOUT) {
        return requested;
    }
    find_free_port(&HashSet::new())
}

/// Launch Chrome, attach a CDP page session, and register it.
pub async fn launch(state: &ServerState, args: BrowserLaunchArgs) -> ToolResult<Value> {
    if args.target_url.trim().is_empty() {
        return Err(UcMcpError::InvalidArgument(
            "target_url must not be empty".to_string(),
        ));
    }

    let chrome_binary = resolve_chrome_binary(state)?;
    let mut rng = StdRng::seed_from_u64(args.persona_seed.unwrap_or_else(rand::random));
    let session_id = match args.session_id.as_deref() {
        Some(raw) => validate_session_id(raw).map_err(UcMcpError::InvalidArgument)?,
        None => new_session_id(&mut rng),
    };
    if state.sessions.contains(&session_id).await {
        return Err(UcMcpError::InvalidArgument(format!(
            "session id '{session_id}' is already registered"
        )));
    }
    if state.sessions.len().await >= state.sessions.max_sessions() {
        return Err(UcMcpError::SessionLimit {
            limit: state.sessions.max_sessions(),
        });
    }

    let profile_dir = match &args.profile_path {
        Some(path) if !path.trim().is_empty() => PathBuf::from(path),
        _ => state.config.profile_dir_for(&session_id),
    };
    ensure_dir(&profile_dir)?;

    let profile_directory = match args.profile_directory.as_deref() {
        Some(value) if !value.trim().is_empty() => {
            validate_profile_directory(value).map_err(UcMcpError::InvalidArgument)?
        }
        _ => "Default".to_string(),
    };

    let chrome_version = uc_env::chrome_major_version(&chrome_binary);
    let chrome_major = chrome_version.clone().unwrap_or_else(|| "158".to_string());
    let mut fingerprint =
        DeviceFingerprint::load_or_create(&profile_dir, args.persona_seed, &chrome_major);

    let default_proxy = default_egress_proxy();
    let (egress_proxy, proxy_source) = if args.egress_proxy.trim().is_empty() {
        (None, "disabled")
    } else if args.egress_proxy.trim() != default_proxy {
        (Some(args.egress_proxy.trim().to_string()), "argument")
    } else if let Some(configured) = state.egress_proxy().await {
        (Some(configured), "configured")
    } else if let Some(rotated) = uc_core::proxy::ProxyRotator::global().get_next("http") {
        (Some(rotated), "rotator")
    } else {
        (Some(default_proxy), "default")
    };

    let port = choose_port(args.debug_port);

    let mut extra_arguments: Vec<String> = Vec::new();
    if let Some(proxy) = &egress_proxy {
        crate::redact::validate_browser_proxy(proxy).map_err(UcMcpError::InvalidArgument)?;
        extra_arguments.push(format!("--proxy-server={proxy}"));
        if !args.proxy_bypass.is_empty() {
            let list = args
                .proxy_bypass
                .iter()
                .map(|value| value.trim())
                .filter(|value| !value.is_empty())
                .collect::<Vec<_>>()
                .join(";");
            if !list.is_empty() {
                extra_arguments.push(format!("--proxy-bypass-list={list}"));
            }
        }
        // The ARTEX recording proxy terminates TLS with its own CA.
        extra_arguments.push("--ignore-certificate-errors-spki-list=".to_string());
    }
    // Every profile carries its own persistent device identity. A caller UA
    // overrides the generated UA for this launch; otherwise the fingerprint UA
    // is used, and headless never advertises HeadlessChrome or an 800x600 screen.
    let mut headless_user_agent_patched = false;
    let mut user_agent: Option<String> = args
        .custom_user_agent
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if let Some(current) = &user_agent {
        if current.contains("HeadlessChrome") {
            let patched = current.replace("HeadlessChrome", "Chrome");
            if args.headless_mode {
                headless_user_agent_patched = true;
            }
            user_agent = Some(patched);
        }
    } else {
        user_agent = Some(fingerprint.user_agent.clone());
        if args.headless_mode {
            headless_user_agent_patched = true;
        }
    }
    if let Some(agent) = &user_agent {
        if agent != &fingerprint.user_agent {
            fingerprint.user_agent = agent.clone();
        }
        extra_arguments.push(format!("--user-agent={agent}"));
    }
    extra_arguments.push(format!(
        "--lang={}",
        fingerprint
            .languages
            .first()
            .cloned()
            .unwrap_or_else(|| "en-US".to_string())
    ));
    extra_arguments.push(format!("--accept-lang={}", fingerprint.languages.join(",")));
    let window_size_flag = format!(
        "--window-size={},{}",
        fingerprint.screen_width, fingerprint.screen_height
    );
    if args.headless_mode {
        extra_arguments.push(window_size_flag.clone());
        extra_arguments.push("--window-position=0,0".to_string());
    }
    let extension_dirs: Vec<PathBuf> = args
        .extension_dirs
        .iter()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .collect();
    for directory in &extension_dirs {
        // Branded Chrome 137+ ignores `--load-extension`; the flag is kept for
        // older builds and the packages are loaded over CDP below.
        extra_arguments.push(format!("--load-extension={}", directory.display()));
    }
    if !extension_dirs.is_empty() {
        extra_arguments.extend(switchboard_arguments());
    }

    // A headful Chrome needs a window server. Cloudflare's managed challenge
    // clears for a headful browser and never clears for `--headless=new`, so
    // the display is started on demand rather than left to the operator.
    #[allow(unused_mut)]
    let mut display: Option<crate::display::Display> = None;
    if !args.headless_mode {
        extra_arguments.push(window_size_flag.clone());
        extra_arguments.push("--window-position=0,0".to_string());
        // Linux needs a window server; Windows and macOS have one natively.
        #[cfg(target_os = "linux")]
        {
            match crate::display::ensure_display() {
                Ok(resolved) => {
                    // The task container runs as an unprivileged uid with no
                    // user namespaces and no GPU, so Chrome's setuid sandbox
                    // cannot start and the GPU process has nothing to bind.
                    extra_arguments.push("--no-sandbox".to_string());
                    extra_arguments.push("--disable-gpu".to_string());
                    display = Some(resolved);
                }
                Err(error) => return Err(UcMcpError::InvalidArgument(error)),
            }
        }
    }

    let options = LaunchOptions::new(chrome_binary.clone(), profile_dir.clone())
        .with_profile_directory(profile_directory.clone())
        .with_headless(args.headless_mode)
        .with_start_url("about:blank".to_string())
        .with_port(port)
        .with_timeout(Duration::from_secs(args.timeout_secs))
        .with_extra_arguments(extra_arguments);

    let policy = RetryPolicy {
        max_retries: args.max_attempts.max(1),
        backoff: Duration::from_secs(2),
        kill_existing: false,
        prune_tabs: true,
    };

    let browser = launch_with_retries(&options, &policy).await?;
    let resolved_port = browser.port();
    let pid = browser.pid();

    let mut cdp = CdpSession::attach(&browser, Some("about:blank")).await?;
    // Enable network capture before the first navigation so the launch document,
    // XHR/fetch calls, WebSockets, and SSE streams are all recorded.
    cdp.call(
        "Network.enable",
        json!({
            "maxTotalBufferSize": 104_857_600,
            "maxResourceBufferSize": 20_971_520,
            "maxPostDataSize": 1_048_576
        }),
    )
    .await?;
    let mut fingerprint_config = fingerprint.stealth_config();
    if let Some(value) = args.fingerprint_patches {
        fingerprint_config.apply_patches = value;
    }
    if let Some(value) = args.fingerprint_webgl {
        fingerprint_config.patch_webgl = value;
    }
    if let Some(value) = args.fingerprint_canvas {
        fingerprint_config.patch_canvas = value;
    }
    if let Some(value) = args.fingerprint_audio {
        fingerprint_config.patch_audio = value;
    }
    let fingerprint_report = fingerprint
        .apply_with_config(&mut cdp, &fingerprint_config)
        .await?;
    let fingerprint_applied = fingerprint_report
        .get("script_id")
        .and_then(Value::as_str)
        .is_some();
    // Branded Chrome 137+ refuses `--load-extension`, so unpacked packages are
    // loaded through the `Extensions` domain once the browser is up.
    let mut loaded_extensions: Vec<Value> = Vec::new();
    if !extension_dirs.is_empty() {
        match SolverSwitchboard::connect(resolved_port).await {
            Ok(mut switchboard) => {
                for directory in &extension_dirs {
                    match switchboard.load_unpacked(directory, false).await {
                        Ok(id) => loaded_extensions.push(json!({
                            "directory": directory.display().to_string(),
                            "id": id,
                            "loaded": true,
                        })),
                        Err(error) => loaded_extensions.push(json!({
                            "directory": directory.display().to_string(),
                            "loaded": false,
                            "error": error.to_string(),
                        })),
                    }
                }
            }
            Err(error) => loaded_extensions.push(json!({
                "loaded": false,
                "error": format!("Extensions domain unavailable: {error}"),
            })),
        }
    }

    // Chrome only wakes an extension's service worker once its popup has run,
    // and the solver packages read their settings from that context, so each
    // rule is applied in the extension's own page before the first navigation.
    let extension_config = if extension_dirs.is_empty() {
        None
    } else {
        let report = uc_browser::extension_config::configure_extensions_post_launch(
            resolved_port,
            &extension_dirs,
            Some(Duration::from_secs(20)),
        )
        .await;
        Some(json!({
            "configured": report.configured,
            "expected": report.expected,
            "success": report.success(),
            "error": report.error,
        }))
    };

    // The first navigation happens after the extensions are loaded and their
    // settings are written: a content script is injected into a page when the
    // page loads, so a solver that was configured after the page had already
    // loaded never saw its settings or its frames.
    if !args.target_url.trim().is_empty() && args.target_url.trim() != "about:blank" {
        cdp.navigate(&args.target_url).await?;
    }

    // Extensions and their onboarding pages open tabs after the launcher's own
    // prune, and the MCP session keeps driving the page it attached to while
    // those steal the foreground. A hidden tab never paints a frame, so every
    // human-shaped action (which awaits one) stalls for minutes. Close the
    // strays, then bring the driven page to the front.
    let primary_target = cdp.target_id().map(str::to_string);
    let page_count = |targets: Vec<uc_browser::TargetInfo>| -> usize {
        targets
            .into_iter()
            .filter(|target| target.target_type == "page")
            .count()
    };
    let tabs_before = browser.targets().await.map(page_count).unwrap_or(0);
    if tabs_before > 1 {
        if let Err(error) = browser.prune_tabs(primary_target.as_deref(), None).await {
            tracing::warn!("[uc-mcp] could not prune auxiliary tabs: {error}");
        }
    }
    let tabs_after = browser
        .targets()
        .await
        .map(page_count)
        .unwrap_or(tabs_before);
    let foreground = cdp.bring_to_front().await.unwrap_or(false);

    let hour = chrono::Utc::now()
        .format("%H")
        .to_string()
        .parse()
        .unwrap_or(0);
    let persona = StealthPersonaGenerator::generate_seeded(
        args.persona_seed.unwrap_or_else(rand::random),
        hour,
    );

    let fingerprint_script_id = fingerprint_report
        .get("script_id")
        .and_then(Value::as_str)
        .map(str::to_string);
    let mut network = NetworkRecorder::new();
    let buffered_network_events = flush_events(&mut cdp, &mut network);
    let session = BrowserSession {
        id: session_id.clone(),
        browser,
        cdp,
        persona: persona.clone(),
        fingerprint: fingerprint.clone(),
        fingerprint_config: fingerprint_config.clone(),
        fingerprint_applied,
        rng,
        target_url: args.target_url.clone(),
        profile_dir: profile_dir.clone(),
        profile_directory: profile_directory.clone(),
        egress_proxy: egress_proxy.clone(),
        stealth_installed: fingerprint_applied,
        stealth_script_id: fingerprint_script_id,
        launched_at: chrono::Utc::now(),
        calls: 0,
        network,
    };
    state.sessions.insert(session).await?;

    Ok(json!({
        "session_id": session_id,
        "target_url": args.target_url,
        "debug_port": resolved_port,
        "debug_port_requested": args.debug_port,
        "debug_port_auto_selected": resolved_port != args.debug_port,
        "pid": pid,
        "profile_dir": profile_dir.display().to_string(),
        "profile_directory": profile_directory,
        "chrome_binary": chrome_binary.display().to_string(),
        "chrome_major_version": chrome_version,
        "headless": args.headless_mode,
        "user_agent": user_agent,
        "headless_user_agent_patched": headless_user_agent_patched,
        "tabs_before_prune": tabs_before,
        "tabs_after_prune": tabs_after,
        "primary_tab": primary_target,
        "foreground": foreground,
        "display": display.as_ref().map(|resolved| resolved.value().to_string()),
        "egress_proxy": egress_proxy.as_deref().map(crate::redact::redact_url),
        "proxy_source": proxy_source,
        "persona": persona,
        "fingerprint": fingerprint,
        "fingerprint_applied": fingerprint_applied,
        "network_capture": {
            "enabled": true,
            "buffered_events": buffered_network_events,
        },
        "fingerprint_patches": {
            "apply_patches": fingerprint_config.apply_patches,
            "webgl": fingerprint_config.patch_webgl,
            "canvas": fingerprint_config.patch_canvas,
            "audio": fingerprint_config.patch_audio,
        },
        "fingerprint_report": {
            "applied": fingerprint_report.get("applied").cloned().unwrap_or(Value::Null),
            "errors": fingerprint_report.get("errors").cloned().unwrap_or(Value::Null),
            "script_id": fingerprint_report.get("script_id").cloned().unwrap_or(Value::Null),
            "file": fingerprint_report.get("file").cloned().unwrap_or(Value::Null),
        },
        "launch_attempts_allowed": policy.max_retries,
        "extensions": loaded_extensions,
        "extension_config": extension_config,
    }))
}

/// Apply fingerprint patches to a live session.
pub async fn stealth(state: &ServerState, args: BrowserStealthArgs) -> ToolResult<Value> {
    let handle = state.sessions.resolve(args.session_id.as_deref()).await?;
    let mut session = handle.lock().await;
    note_call(&mut session);

    let mut config = session.fingerprint_config.clone();
    if let Some(languages) = &args.languages {
        if !languages.is_empty() {
            config.languages = languages.clone();
        }
    }
    if let Some(vendor) = &args.vendor {
        config.vendor = vendor.clone();
    }
    if let Some(platform) = &args.platform {
        config.platform = platform.clone();
    }
    if let Some(webgl_vendor) = &args.webgl_vendor {
        config.webgl_vendor = webgl_vendor.clone();
    }
    if let Some(webgl_renderer) = &args.webgl_renderer {
        config.webgl_renderer = webgl_renderer.clone();
    }
    config.fix_hairline = args.fix_hairline;
    config.apply_patches = args.apply_patches;
    if let Some(value) = args.patch_webgl {
        config.patch_webgl = value;
    }
    if let Some(value) = args.patch_canvas {
        config.patch_canvas = value;
    }
    if let Some(value) = args.patch_audio {
        config.patch_audio = value;
    }
    config.exclude_hosts = args
        .exclude_hosts
        .iter()
        .map(|host| host.trim().to_ascii_lowercase())
        .filter(|host| !host.is_empty())
        .collect();

    let mode = args.install_mode.trim().to_ascii_lowercase();
    let apply_now = matches!(mode.as_str(), "document" | "both");
    let register = matches!(mode.as_str(), "new_documents" | "both");
    if !apply_now && !register {
        return Err(UcMcpError::InvalidArgument(format!(
            "install_mode must be document, new_documents, or both (got '{}')",
            args.install_mode
        )));
    }

    let mut applied = false;
    let mut script_id = None;
    if apply_now {
        applied = apply_stealth(&mut session.cdp, &config).await;
    }
    if register {
        script_id = install_stealth_source(&mut session.cdp, &config).await;
        if script_id.is_some() {
            session.stealth_installed = true;
            session.stealth_script_id = script_id.clone();
        }
    }

    let probe = if args.probe {
        probe_stealth(&mut session.cdp).await
    } else {
        None
    };

    Ok(json!({
        "session_id": session.id,
        "applied_to_current_document": applied,
        "registered_for_new_documents": script_id.is_some(),
        "script_id": script_id,
        "config": {
            "languages": config.languages,
            "vendor": config.vendor,
            "platform": config.platform,
            "webgl_vendor": config.webgl_vendor,
            "webgl_renderer": config.webgl_renderer,
            "fix_hairline": config.fix_hairline,
            "apply_patches": config.apply_patches,
            "webgl": config.patch_webgl,
            "canvas": config.patch_canvas,
            "audio": config.patch_audio,
            "exclude_hosts": config.exclude_hosts,
            "user_agent": config.user_agent,
            "hardware_concurrency": config.hardware_concurrency,
            "device_memory": config.device_memory,
            "screen_width": config.screen_width,
            "screen_height": config.screen_height,
            "noise_seed": config.noise_seed,
        },
        "probe": probe,
    }))
}

/// Navigate the attached page.
pub async fn navigate(state: &ServerState, args: NavigateArgs) -> ToolResult<Value> {
    if args.url.trim().is_empty() {
        return Err(UcMcpError::InvalidArgument(
            "url must not be empty".to_string(),
        ));
    }
    let handle = state.sessions.resolve(args.session_id.as_deref()).await?;
    let mut session = handle.lock().await;
    note_call(&mut session);

    session.cdp.navigate(&args.url).await.map_err(|error| {
        UcMcpError::Browser(uc_browser::BrowserError::DevTools(format!(
            "navigating to {}: {error}",
            args.url
        )))
    })?;

    let ready = session
        .cdp
        .wait_for_ready_state("complete", Duration::from_secs(args.timeout_secs))
        .await
        .is_ok();
    let url = session.cdp.current_url().await.unwrap_or_default();
    let title = session.cdp.title().await.unwrap_or_default();

    Ok(json!({
        "session_id": session.id,
        "requested_url": args.url,
        "url": url,
        "title": title,
        "ready_state_complete": ready,
    }))
}

/// Clip rectangle for a full-page screenshot from `Page.getLayoutMetrics`.
fn full_page_clip(metrics: &Value) -> Option<Value> {
    let size = metrics
        .get("cssContentSize")
        .or_else(|| metrics.get("contentSize"))?;
    let width = size.get("width").and_then(Value::as_f64)?;
    let height = size.get("height").and_then(Value::as_f64)?;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    Some(json!({
        "x": 0.0,
        "y": 0.0,
        "width": width,
        "height": height,
        "scale": 1.0,
    }))
}

/// Capture a PNG of the attached page.
pub async fn screenshot(state: &ServerState, args: ScreenshotArgs) -> ToolResult<Value> {
    let handle = state.sessions.resolve(args.session_id.as_deref()).await?;
    let mut session = handle.lock().await;
    note_call(&mut session);

    let png = if args.full_page {
        let metrics = session
            .cdp
            .call("Page.getLayoutMetrics", json!({}))
            .await
            .map_err(|error| {
                UcMcpError::Browser(uc_browser::BrowserError::DevTools(error.to_string()))
            })?;
        let params = match full_page_clip(&metrics) {
            Some(clip) => json!({
                "format": "png",
                "captureBeyondViewport": true,
                "clip": clip,
            }),
            None => json!({ "format": "png" }),
        };
        let response = session
            .cdp
            .call("Page.captureScreenshot", params)
            .await
            .map_err(|error| {
                UcMcpError::Browser(uc_browser::BrowserError::DevTools(error.to_string()))
            })?;
        let data = response
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                UcMcpError::Browser(uc_browser::BrowserError::DevTools(
                    "Page.captureScreenshot returned no data".to_string(),
                ))
            })?;
        uc_browser::page::base64_decode(data).ok_or_else(|| {
            UcMcpError::Browser(uc_browser::BrowserError::DevTools(
                "screenshot payload is not valid base64".to_string(),
            ))
        })?
    } else {
        session
            .cdp
            .screenshot_png()
            .await
            .map_err(|error| UcMcpError::Browser(uc_browser::BrowserError::DevTools(error)))?
    };

    let encoded = uc_browser::page::base64_encode(&png);
    let mut payload = json!({
        "session_id": session.id,
        "bytes": png.len(),
        "mime_type": "image/png",
        "full_page": args.full_page,
        "url": session.cdp.current_url().await.unwrap_or_default(),
    });

    if let Some(path) = &args.output_path {
        if let Some(parent) = PathBuf::from(path).parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| crate::error::UcMcpError::io_at(parent, error))?;
            }
        }
        std::fs::write(path, &png).map_err(|error| crate::error::UcMcpError::io_at(path, error))?;
        payload["output_path"] = json!(path);
    } else {
        payload["image_base64"] = json!(encoded);
    }

    Ok(payload)
}

/// Close one session, or every session.
pub async fn close(state: &ServerState, args: BrowserCloseArgs) -> ToolResult<Value> {
    match args.session_id {
        Some(id) => {
            let handle = state
                .sessions
                .remove(&id)
                .await
                .ok_or_else(|| UcMcpError::UnknownSession(id.clone()))?;
            let mut session = handle.lock().await;
            let killed = session.browser.kill();
            Ok(json!({
                "closed": [id],
                "killed_processes": usize::from(killed),
                "remaining_sessions": state.sessions.len().await,
            }))
        }
        None => {
            let drained = state.sessions.drain().await;
            let mut closed = Vec::with_capacity(drained.len());
            let mut killed = 0usize;
            for handle in drained {
                let mut session = handle.lock().await;
                closed.push(session.id.clone());
                if session.browser.kill() {
                    killed += 1;
                }
            }
            Ok(json!({
                "closed": closed,
                "killed_processes": killed,
                "remaining_sessions": 0,
            }))
        }
    }
}

/// List live sessions.
pub async fn list_sessions(state: &ServerState, args: ListSessionsArgs) -> ToolResult<Value> {
    let summaries = state.sessions.summaries().await;
    let mut payload = json!({
        "count": summaries.len(),
        "max_sessions": state.sessions.max_sessions(),
        "sessions": summaries,
    });
    if args.include_config {
        let (chrome_binary, chrome_binary_error) = match resolve_chrome_binary(state) {
            Ok(path) => (Some(path.display().to_string()), None),
            Err(error) => (None, Some(error.to_string())),
        };
        payload["config"] = json!({
            "profile_root": state.config.profile_root.display().to_string(),
            "telemetry_db": state.config.telemetry_db.display().to_string(),
            "egress_proxy": state.egress_proxy().await.as_deref().map(crate::redact::redact_url),
            "settings_path": state.config.settings_path.as_ref().map(|path| path.display().to_string()),
            "chrome_binary": chrome_binary,
            "chrome_binary_error": chrome_binary_error,
            "tool_timeout_secs": state.config.tool_timeout.as_secs(),
        });
    }
    Ok(payload)
}

/// Borrow the session handle for a tool that needs it.
pub async fn resolve_session(
    state: &ServerState,
    session_id: Option<&str>,
) -> ToolResult<SessionHandle> {
    state.sessions.resolve(session_id).await
}

/// Count one served call on a session.
pub fn note_call(session: &mut BrowserSession) {
    session.calls = session.calls.saturating_add(1);
    flush_events(&mut session.cdp, &mut session.network);
}

/// Start a timer for a tool call.
pub fn start_timer() -> Instant {
    Instant::now()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_ids_are_unique_and_prefixed() {
        let mut rng = StdRng::seed_from_u64(7);
        let first = new_session_id(&mut rng);
        let second = new_session_id(&mut rng);
        assert!(first.starts_with("uc-"));
        assert_eq!(first.len(), 35);
        assert_ne!(first, second);
    }

    #[test]
    fn a_full_page_clip_uses_the_css_content_size() {
        let metrics = json!({
            "cssContentSize": { "width": 1280.0, "height": 2400.0 },
            "contentSize": { "width": 1280.0, "height": 2400.0 }
        });
        let clip = full_page_clip(&metrics).expect("clip");
        assert_eq!(clip["width"], 1280.0);
        assert_eq!(clip["height"], 2400.0);
        assert!(full_page_clip(&json!({})).is_none());
    }

    #[test]
    fn a_free_port_is_returned_unchanged() {
        let port = find_free_port(&HashSet::new());
        assert_eq!(choose_port(port), port);
    }

    #[test]
    fn zero_requests_an_automatic_port() {
        let chosen = choose_port(0);
        assert!(chosen >= 15_000);
    }
}
