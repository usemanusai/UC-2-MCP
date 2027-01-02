//! Challenge resolution switchboard.
//!
//! Five resolution paths, tried in the order the reference engine uses them:
//!
//! 1. **In-browser** — `uc-browser::cloudflare` patches `isTrusted`, clicks the
//!    widget, and verifies the interstitial cleared.
//! 2. **Local OCR** — `uc-captcha`'s CPU tier reads a text CAPTCHA image over a
//!    stdin/stdout command contract. No API call, no credits.
//! 3. **Solver extension** — one of the ten catalogue resolvers (eight Chrome
//!    Web Store packages plus the REA capture suite and the local inpainting
//!    slider solver) in the UC-2 catalogue, activated through the `Extensions`
//!    CDP domain.
//! 4. **Claude proxy bridge** — the local OCR bridge, health-checked before use.
//! 5. **Provider APIs** — CapSolver, 2Captcha, or AntiCaptcha through the
//!    `uc-captcha` dispatcher, which records per-service telemetry.

use std::collections::HashMap;
use std::time::Duration;

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use uc_browser::cloudflare::{
    detect_challenge, solve_cloudflare_challenge, SolveOutcome, SolverOptions,
};
use uc_browser::solver_switchboard::SolverSwitchboard;
use uc_captcha::dispatcher::{
    get_dispatcher, TYPE_AUTO, TYPE_HCAPTCHA, TYPE_IMG_SELECT, TYPE_RECAPTCHA, TYPE_TEXT,
};
use uc_captcha::proxy_bridge::{is_proxy_healthy_at, proxy_defaults};
use uc_core::ai::{provider_by_id, ByokConfig};
use uc_core::config::CaptchaService;
use uc_env::solvers::{CaptchaKind, SolverSecrets};

use crate::error::{ToolResult, UcMcpError};
use crate::state::ServerState;
use crate::tools::browser::note_call;
use crate::tools::solvers::{select_solver, storage_for};

/// Environment variable holding the provider API key.
pub const CAPTCHA_API_KEY_ENV: &str = "UC_CAPTCHA_API_KEY";

/// Environment variable selecting the provider.
pub const CAPTCHA_SERVICE_ENV: &str = "UC_CAPTCHA_SERVICE";

/// Default window an activated extension gets to clear a challenge that is
/// not an image grid (Turnstile, sliders, text families).
const DEFAULT_EXTENSION_TIMEOUT_SECS: u64 = 45;

/// Default window for reCAPTCHA and hCaptcha. Their image-grid solvers click
/// tiles round after round and can take minutes before the token appears.
const DEFAULT_IMAGE_GRID_EXTENSION_TIMEOUT_SECS: u64 = 240;

/// Challenge categories the switchboard resolves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChallengeKind {
    /// A widget-based verification such as reCAPTCHA or Turnstile.
    StandardVerification,
    /// A Cloudflare interstitial or interactive checkbox.
    InteractiveChallenge,
    /// A bare image with no widget; provider APIs only.
    CustomImage,
}

impl ChallengeKind {
    /// Parse the wire name.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "standard_verification" => Some(ChallengeKind::StandardVerification),
            "interactive_challenge" => Some(ChallengeKind::InteractiveChallenge),
            "custom_image" => Some(ChallengeKind::CustomImage),
            _ => None,
        }
    }

    /// Wire name used in results and logs.
    pub fn as_str(&self) -> &'static str {
        match self {
            ChallengeKind::StandardVerification => "standard_verification",
            ChallengeKind::InteractiveChallenge => "interactive_challenge",
            ChallengeKind::CustomImage => "custom_image",
        }
    }

    /// CAPTCHA family this challenge type implies when the caller is silent.
    fn default_captcha_kind(&self) -> CaptchaKind {
        match self {
            ChallengeKind::StandardVerification => CaptchaKind::Recaptcha,
            ChallengeKind::InteractiveChallenge => CaptchaKind::Turnstile,
            ChallengeKind::CustomImage => CaptchaKind::ImageText,
        }
    }
}

/// BYOK and site credentials for the extension resolvers.
#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct SolverSecretsArgs {
    /// BYOK provider id (`openai`, `anthropic`, `gemini`, ...).
    #[serde(default)]
    pub byok_provider: Option<String>,
    /// BYOK API key.
    #[serde(default)]
    pub byok_api_key: Option<String>,
    /// BYOK model override.
    #[serde(default)]
    pub byok_model: Option<String>,
    /// BYOK endpoint override.
    #[serde(default)]
    pub byok_base_url: Option<String>,
    /// Legacy Gemini key for the LLM solver.
    #[serde(default)]
    pub gemini_api_key: Option<String>,
}

impl SolverSecretsArgs {
    /// Merge these overrides onto the process environment.
    fn resolve(&self) -> SolverSecrets {
        let mut secrets = SolverSecrets::from_env();
        if let Some(key) = non_empty(&self.gemini_api_key) {
            secrets.gemini_api_key = Some(key);
        }
        if let Some(provider_id) = non_empty(&self.byok_provider) {
            if let Some(provider) = provider_by_id(&provider_id) {
                let api_key = non_empty(&self.byok_api_key).unwrap_or_default();
                let base_url = non_empty(&self.byok_base_url)
                    .unwrap_or_else(|| provider.default_base_url.to_string());
                let model = non_empty(&self.byok_model)
                    .unwrap_or_else(|| provider.default_model.to_string());
                secrets.byok = Some(ByokConfig {
                    provider,
                    api_key,
                    base_url,
                    model,
                    api_version: None,
                    account_id: None,
                    region: None,
                });
            }
        }
        secrets
    }
}

fn non_empty(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// Arguments for `mcp_uc_resolve_challenge`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ResolveChallengeArgs {
    /// Session holding the challenged page; defaults to the most recent session.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Challenge type.
    #[schemars(extend("enum" = [
        "standard_verification",
        "interactive_challenge",
        "custom_image"
    ]))]
    pub challenge_type: String,
    /// Public site key.
    #[serde(default)]
    pub site_key: Option<String>,
    /// Target page URL.
    #[serde(default)]
    pub page_url: Option<String>,
    /// Resolution path: `auto`, `in_browser`, `extension`, `ocr`, or `provider`.
    #[serde(default = "default_resolution")]
    pub resolution: String,
    /// CAPTCHA family, when it differs from the challenge type.
    #[serde(default)]
    pub captcha_kind: Option<String>,
    /// Pin one solver extension by slug.
    #[serde(default)]
    pub solver_slug: Option<String>,
    /// Unpacked solver directories to load into the running browser first.
    #[serde(default)]
    pub solver_dirs: Vec<String>,
    /// BYOK and site credentials for the extension resolvers.
    #[serde(default)]
    pub solver_secrets: Option<SolverSecretsArgs>,
    /// Seconds an activated extension gets to clear the challenge. Defaults to
    /// 240 for reCAPTCHA and hCaptcha image-grid solving, 45 for other families.
    #[serde(default)]
    pub extension_timeout_secs: Option<u64>,
    /// Provider override: `capsolver`, `2captcha`, `anticaptcha`, or `local`.
    #[serde(default)]
    pub provider: Option<String>,
    /// Provider API key; falls back to `UC_CAPTCHA_API_KEY`.
    #[serde(default)]
    pub api_key: Option<String>,
    /// Task type override understood by the provider.
    #[serde(default)]
    pub task_type: Option<String>,
    /// Extra provider parameters merged into the task payload.
    #[serde(default)]
    pub params: Option<Map<String, Value>>,
    /// Attempts the in-browser solver makes.
    #[serde(default = "default_attempts")]
    pub max_attempts: usize,
    /// Seconds to settle after a click before verifying.
    #[serde(default = "default_settle")]
    pub settle_delay_secs: u64,
    /// Consult the local Claude OCR bridge when the other paths fail.
    #[serde(default = "default_true")]
    pub use_claude_proxy: bool,
}

fn default_resolution() -> String {
    "auto".to_string()
}

fn default_extension_timeout(kind: CaptchaKind) -> u64 {
    match kind {
        CaptchaKind::Recaptcha | CaptchaKind::Hcaptcha => DEFAULT_IMAGE_GRID_EXTENSION_TIMEOUT_SECS,
        _ => DEFAULT_EXTENSION_TIMEOUT_SECS,
    }
}

fn default_attempts() -> usize {
    5
}

fn default_settle() -> u64 {
    5
}

fn default_true() -> bool {
    true
}

/// Resolution paths in the order `auto` tries them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resolution {
    Auto,
    InBrowser,
    Extension,
    Ocr,
    Provider,
}

impl Resolution {
    fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Resolution::Auto),
            "in_browser" | "browser" => Some(Resolution::InBrowser),
            "extension" | "solver" => Some(Resolution::Extension),
            "ocr" | "local_ocr" => Some(Resolution::Ocr),
            "provider" | "api" => Some(Resolution::Provider),
            _ => None,
        }
    }
}

/// Parse a provider name, rejecting unknown values instead of defaulting.
fn parse_service(raw: &str) -> Option<CaptchaService> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "capsolver" => Some(CaptchaService::Capsolver),
        "2captcha" | "twocaptcha" => Some(CaptchaService::Twocaptcha),
        "anticaptcha" | "anti-captcha" => Some(CaptchaService::Anticaptcha),
        "local" | "none" => Some(CaptchaService::Local),
        _ => None,
    }
}

/// Resolve the provider from the argument or the environment.
fn resolve_service(explicit: Option<&str>) -> Result<CaptchaService, String> {
    if let Some(value) = explicit {
        return parse_service(value).ok_or_else(|| {
            format!("provider must be capsolver, 2captcha, anticaptcha, or local (got '{value}')")
        });
    }
    match std::env::var(CAPTCHA_SERVICE_ENV) {
        Ok(value) if !value.trim().is_empty() => parse_service(&value).ok_or_else(|| {
            format!(
                "{CAPTCHA_SERVICE_ENV} must be capsolver, 2captcha, anticaptcha, or local (got '{value}')"
            )
        }),
        _ => Ok(CaptchaService::Capsolver),
    }
}

/// Resolve the provider API key.
fn resolve_api_key(explicit: Option<&str>) -> Option<String> {
    explicit
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            std::env::var(CAPTCHA_API_KEY_ENV)
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        })
}

/// Map the tool's challenge type onto a provider task type.
fn task_type_for(challenge_type: ChallengeKind, explicit: Option<&str>) -> &'static str {
    if let Some(explicit) = explicit {
        return match explicit.trim().to_ascii_lowercase().as_str() {
            "recaptcha" | "recaptcha_v2" => TYPE_RECAPTCHA,
            "hcaptcha" => TYPE_HCAPTCHA,
            "image_select" => TYPE_IMG_SELECT,
            "text" => TYPE_TEXT,
            _ => TYPE_AUTO,
        };
    }
    match challenge_type {
        ChallengeKind::StandardVerification => TYPE_RECAPTCHA,
        ChallengeKind::InteractiveChallenge => TYPE_HCAPTCHA,
        ChallengeKind::CustomImage => TYPE_IMG_SELECT,
    }
}

/// Host name of a URL, for solver host scoping.
fn host_of(url: &str) -> Option<String> {
    let without_scheme = url.split("://").nth(1).unwrap_or(url);
    let host = without_scheme.split('/').next()?.rsplit('@').next()?;
    let host = host.split(':').next()?;
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// Widget selectors and the response field each family writes its token into.
///
/// The image families have no page widget to probe, so they report neither and
/// keep the previous "nothing left to solve" behaviour.
fn widget_probe_script(kind: CaptchaKind) -> Option<String> {
    let (widget, field) = match kind {
        CaptchaKind::Recaptcha => (
            r#".g-recaptcha, iframe[src*="recaptcha/api2"], iframe[src*="recaptcha/enterprise"]"#,
            "g-recaptcha-response",
        ),
        CaptchaKind::Hcaptcha => (
            r#".h-captcha, iframe[src*="hcaptcha.com"]"#,
            "h-captcha-response",
        ),
        CaptchaKind::Turnstile => (
            r#".cf-turnstile, iframe[src*="challenges.cloudflare.com"]"#,
            "cf-turnstile-response",
        ),
        // Aliyun Captcha 2.0 marks its popup with window-show only while the
        // slider is on screen; the remaining selectors cover the slider
        // families that draw their widget in the page (GeeTest, nc, generic).
        CaptchaKind::Slider => (
            r##"#aliyunCaptcha-window-popup.window-show, .aliyun-captcha.window-show, .geetest_panel, .nc_wrapper, .slider-verify"##,
            "",
        ),
        _ => return None,
    };
    let widget = format!("{widget:?}");
    // The slider families issue no hidden token field: the widget leaving the
    // page is the only page-side signal that the answer was accepted.
    let token = if field.is_empty() {
        "false".to_string()
    } else {
        format!(
            "(() => {{ const f = document.querySelector('textarea[name=\"{field}\"], input[name=\"{field}\"]'); return !!(f && f.value); }})()"
        )
    };
    Some(format!(
        "(() => {{ const widget = document.querySelector({widget}); const token = {token}; return {{ widget: !!widget, token }}; }})()"
    ))
}

/// Whether the page holds a widget of `kind`.
async fn widget_present(session: &mut uc_browser::CdpSession, kind: CaptchaKind) -> bool {
    probe_widget(session, kind).await.0
}

/// Whether the page holds a token a widget of `kind` already issued.
async fn token_present(session: &mut uc_browser::CdpSession, kind: CaptchaKind) -> bool {
    probe_widget(session, kind).await.1
}

async fn probe_widget(session: &mut uc_browser::CdpSession, kind: CaptchaKind) -> (bool, bool) {
    let script = match widget_probe_script(kind) {
        Some(script) => script,
        None => return (false, false),
    };
    let value = match session.evaluate(&script, false).await {
        Ok(value) => value,
        Err(_) => return (false, false),
    };
    let widget = value
        .get("widget")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let token = value.get("token").and_then(Value::as_bool).unwrap_or(false);
    (widget, token)
}

/// Wire name for the in-browser solver's own verdict.
fn solver_label(outcome: SolveOutcome) -> &'static str {
    match outcome {
        SolveOutcome::NotDetected => "not_detected",
        SolveOutcome::Solved { .. } => "solved",
        SolveOutcome::Failed { .. } => "failed",
    }
}

/// Whether the in-browser path cleared the page, and what to report for it.
///
/// The solver's verdict is not the last word: a Turnstile widget can issue its
/// token after the click loop has given up, and the Cloudflare detector never
/// looks at reCAPTCHA or hCaptcha at all. The measured token and widget state
/// decide the outcome, and the solver's own verdict is reported beside it as
/// `solver_outcome` so a disagreement stays visible.
///
/// The image families have no widget to probe and no Cloudflare interstitial, so
/// this path cannot tell whether the page is clear and never claims it is.
fn in_browser_verdict(
    kind: CaptchaKind,
    outcome: SolveOutcome,
    widget: bool,
    token: bool,
) -> (bool, &'static str) {
    let solver = solver_label(outcome);
    if widget_probe_script(kind).is_none() {
        return (false, solver);
    }
    let clear = token || (!widget && outcome.is_clear());
    let label = if !clear {
        solver
    } else if token || solver == "solved" {
        "solved"
    } else {
        "not_detected"
    };
    (clear, label)
}

/// Note attached to an extension step for a family the page cannot verify.
fn unverifiable_family_note(kind: CaptchaKind) -> Option<&'static str> {
    widget_probe_script(kind).is_none().then_some(
        "this family has no widget or token to read back, so the extension's answer \
         cannot be verified from the page",
    )
}

/// Whether one poll of the page shows the challenge is clear.
///
/// A token is the proof. A widget that left the page only counts when it was on
/// the page to begin with: a page with no widget at all has no challenge to
/// clear, and reporting it cleared was a false positive.
fn poll_cleared(token: bool, widget: bool, ever_saw_widget: bool, cloudflare_clear: bool) -> bool {
    token || (ever_saw_widget && !widget && cloudflare_clear)
}

/// Poll until the challenge clears, the token appears, or `timeout` elapses.
///
/// `detect_challenge` only knows Cloudflare's interstitial and Turnstile, so a
/// reCAPTCHA or hCaptcha page reads as "no challenge" on the first poll and the
/// wait would end before the extension had a chance to run. The widget probe is
/// what keeps the loop honest for every family.
///
/// The image families have neither a widget nor a token to read back, so the
/// loop cannot tell whether the extension's answer was accepted and reports no
/// clear rather than claiming one it never measured.
async fn poll_for_clear(
    session: &mut crate::session::BrowserSession,
    kind: CaptchaKind,
    timeout: Duration,
) -> (bool, bool, bool, u32) {
    if widget_probe_script(kind).is_none() {
        return (false, false, false, 0);
    }
    let deadline = std::time::Instant::now() + timeout;
    let mut cleared = false;
    let mut polls = 0u32;
    let mut widget_seen = false;
    let mut token_seen = false;
    let mut ever_saw_widget = false;
    while std::time::Instant::now() < deadline {
        polls += 1;
        let widget = widget_present(&mut session.cdp, kind).await;
        let token = token_present(&mut session.cdp, kind).await;
        widget_seen = widget;
        token_seen = token;
        if widget {
            ever_saw_widget = true;
        }
        let cloudflare_clear = detect_challenge(&mut session.cdp).await.is_none();
        if poll_cleared(token, widget, ever_saw_widget, cloudflare_clear) {
            cleared = true;
            break;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    (cleared, widget_seen, token_seen, polls)
}

/// Status node the inpainting-slider extension publishes on the page.
const SLIDER_STATUS_SELECTOR: &str = "#uc-inpainting-slider-status";

/// Read the slider extension's published status, or None before it publishes.
async fn slider_status(session: &mut crate::session::BrowserSession) -> Option<Value> {
    let script = format!(
        "(() => {{ const el = document.querySelector({selector}); if (!el) return null; return Object.assign({{}}, el.dataset); }})()",
        selector = json_string(SLIDER_STATUS_SELECTOR)
    );
    session
        .cdp
        .evaluate(&script, false)
        .await
        .ok()
        .filter(Value::is_object)
}

/// JSON-quote a string for embedding in a probe script.
fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

/// Cooperate with the inpainting-slider extension on a slider challenge.
///
/// The extension locates the inpainted gap, publishes the target piece offset
/// and the slider handle geometry on its status node, and watches the verify
/// response. In external drag mode the pointer is driven from here through
/// Input.dispatchMouseEvent so Chrome marks every move trusted; the extension
/// then reports the verify code and refreshes an ambiguous instance. Each
/// attempt is driven once, and the loop ends on solved, failed, or the deadline.
async fn drive_slider_extension(
    session: &mut crate::session::BrowserSession,
    timeout: Duration,
) -> Value {
    let deadline = std::time::Instant::now() + timeout;
    let mut drags: Vec<Value> = Vec::new();
    let mut last_attempt: Option<String> = None;
    let mut state = "timeout".to_string();
    let mut verify_code: Option<String> = None;
    let mut last_error: Option<String> = None;
    let mut polls = 0u32;
    let mut saw_status = false;
    let mut navigation: Option<String> = None;
    let mut trace: Vec<Value> = Vec::new();
    let mut last_trace = String::new();
    let start_url = session.cdp.current_url().await.unwrap_or_default();
    while std::time::Instant::now() < deadline {
        polls += 1;
        // The verify passing moves the page on, and the extension's status node
        // goes with the old document (a fresh page publishes its own idle
        // status). A URL change is therefore the success signal, whether or not
        // a status node is present.
        let current_url = session.cdp.current_url().await.unwrap_or_default();
        if !start_url.is_empty() && !current_url.is_empty() && current_url != start_url {
            state = "solved".to_string();
            navigation = Some(current_url);
            break;
        }
        let Some(status) = slider_status(session).await else {
            tokio::time::sleep(Duration::from_millis(750)).await;
            continue;
        };
        let snapshot = format!(
            "{}#{} {}",
            status.get("state").and_then(Value::as_str).unwrap_or(""),
            status.get("attempt").and_then(Value::as_str).unwrap_or(""),
            status
                .get("verifyCode")
                .and_then(Value::as_str)
                .unwrap_or("")
        );
        if snapshot != last_trace && trace.len() < 60 {
            last_trace = snapshot.clone();
            trace.push(json!({
                "poll": polls,
                "state": status.get("state").cloned().unwrap_or(Value::Null),
                "attempt": status.get("attempt").cloned().unwrap_or(Value::Null),
                "verify_code": status.get("verifyCode").cloned().unwrap_or(Value::Null),
                "target": status.get("target").cloned().unwrap_or(Value::Null),
                "why": status.get("why").cloned().unwrap_or(Value::Null),
                "mode": status.get("mode").cloned().unwrap_or(Value::Null),
                "log": status.get("log").cloned().unwrap_or(Value::Null),
            }));
        }
        saw_status = true;
        let current = status
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let attempt = status
            .get("attempt")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let mode = status
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let code = status
            .get("verifyCode")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if !code.is_empty() {
            verify_code = Some(code);
        }
        if let Some(message) = status.get("error").and_then(Value::as_str) {
            if !message.is_empty() {
                last_error = Some(message.to_string());
            }
        }
        match current.as_str() {
            "solved" => {
                state = "solved".to_string();
                break;
            }
            "failed" => {
                state = "failed".to_string();
                break;
            }
            "ready" if mode == "external" && last_attempt.as_deref() != Some(attempt.as_str()) => {
                last_attempt = Some(attempt.clone());
                let target = status
                    .get("target")
                    .and_then(Value::as_str)
                    .and_then(|value| value.parse::<f64>().ok());
                let handle_x = status
                    .get("handleX")
                    .and_then(Value::as_str)
                    .and_then(|value| value.parse::<f64>().ok());
                let handle_y = status
                    .get("handleY")
                    .and_then(Value::as_str)
                    .and_then(|value| value.parse::<f64>().ok());
                let piece_selector = status
                    .get("pieceSelector")
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
                    .unwrap_or(uc_browser::slider::ALIYUN_PIECE_SELECTOR);
                match (target, handle_x, handle_y) {
                    (Some(target), Some(handle_x), Some(handle_y)) => {
                        let options = uc_browser::slider::DragOptions {
                            piece_selector: piece_selector.to_string(),
                            ..uc_browser::slider::DragOptions::default()
                        };
                        match uc_browser::slider::drag_piece(
                            &mut session.cdp,
                            (handle_x, handle_y),
                            target,
                            &options,
                        )
                        .await
                        {
                            Ok(report) => {
                                let mut entry = report.to_json();
                                entry["attempt"] = json!(attempt);
                                drags.push(entry);
                            }
                            Err(error) => last_error = Some(error.to_string()),
                        }
                    }
                    _ => {
                        last_error =
                            Some("slider status carried no target or handle geometry".to_string());
                    }
                }
            }
            _ => {}
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    json!({
        "state": state,
        "verify_code": verify_code,
        "drags": drags,
        "polls": polls,
        "published": saw_status,
        "navigation": navigation,
        "trace": trace,
        "error": last_error,
    })
}

/// Wait for a solver extension to clear the challenge.
///
/// Slider challenges have no token field to read: the inpainting-slider
/// extension reports its own state and the MCP session drives the trusted
/// pointer for it, so this path cooperates with the extension instead of
/// polling a widget that only leaves the page after the verify succeeds.
async fn await_extension_clear(
    session: &mut crate::session::BrowserSession,
    kind: CaptchaKind,
    timeout: Duration,
) -> (bool, bool, bool, u32, Option<Value>) {
    if kind != CaptchaKind::Slider {
        let (cleared, widget_seen, token_seen, polls) =
            poll_for_clear(session, kind, timeout).await;
        return (cleared, widget_seen, token_seen, polls, None);
    }
    let report = drive_slider_extension(session, timeout).await;
    let cleared = report.get("state").and_then(Value::as_str) == Some("solved");
    let widget_seen = widget_present(&mut session.cdp, kind).await;
    let polls = report.get("polls").and_then(Value::as_u64).unwrap_or(0) as u32;
    (cleared, widget_seen, false, polls, Some(report))
}

/// Activate a solver extension and wait for it to clear the challenge.
async fn resolve_via_extension(
    session: &mut crate::session::BrowserSession,
    kind: CaptchaKind,
    host: Option<&str>,
    pinned: Option<&str>,
    solver_dirs: &[String],
    secrets: &SolverSecrets,
    timeout: Duration,
) -> Value {
    let port = session.port();
    let mut switchboard = match SolverSwitchboard::connect(port).await {
        Ok(switchboard) => switchboard,
        Err(error) => {
            return json!({
                "path": "extension",
                "activated": false,
                "error": format!("could not reach the Extensions domain on port {port}: {error}"),
            })
        }
    };

    // Load any packages the caller handed us before looking for a match.
    let mut newly_loaded: Vec<Value> = Vec::new();
    for directory in solver_dirs {
        let trimmed = directory.trim();
        if trimmed.is_empty() {
            continue;
        }
        match switchboard.load_unpacked(trimmed, false).await {
            Ok(id) => newly_loaded.push(json!({"directory": trimmed, "id": id, "loaded": true})),
            Err(error) => newly_loaded.push(json!({
                "directory": trimmed,
                "loaded": false,
                "error": error.to_string(),
            })),
        }
    }

    let loaded = match switchboard.list().await {
        Ok(loaded) => loaded,
        Err(error) => {
            return json!({
                "path": "extension",
                "activated": false,
                "error": format!("Extensions.getExtensions failed: {error}"),
            })
        }
    };

    let loaded_solvers: Vec<Value> = loaded
        .iter()
        .filter_map(|extension| {
            extension.solver().map(|solver| {
                json!({
                    "slug": solver.slug,
                    "id": extension.id,
                    "name": extension.name,
                    "enabled": extension.enabled,
                    "handles_kind": solver.handles(kind, host),
                })
            })
        })
        .collect();

    let candidate = loaded
        .iter()
        .filter_map(|extension| extension.solver().map(|solver| (extension, solver)))
        .filter(|(_, solver)| solver.handles(kind, host))
        .filter(|(_, solver)| pinned.map(|slug| solver.slug == slug).unwrap_or(true))
        .min_by_key(|(_, solver)| solver.priority);

    let Some((extension, solver)) = candidate else {
        // An operator can hand us an unpacked extension the catalogue does not
        // know — hCaptcha has no catalogue entry at all. It is already loaded
        // above, so poll for the widget or token it produces instead of
        // refusing the family outright.
        let operator_loaded = newly_loaded
            .iter()
            .any(|entry| entry.get("loaded").and_then(Value::as_bool) == Some(true));
        if operator_loaded {
            let (cleared, widget_seen, token_seen, polls, slider) =
                await_extension_clear(session, kind, timeout).await;
            let mut step = json!({
                    "path": "extension",
                    "activated": true,
                    "captcha_kind": kind.as_str(),
                    "host": host,
                    "solver": null,
                    "operator_supplied": true,
                    "newly_loaded": newly_loaded,
                    "loaded_solvers": loaded_solvers,
                    "missing_secrets": [],
                    "storage_documents_written": 0,
                    "storage_error": null,
                    "cleared": cleared,
                    "widget_present": widget_seen,
                    "token_present": token_seen,
                    "polls": polls,
            "slider": slider,
                });
            if let Some(note) = unverifiable_family_note(kind) {
                step["note"] = json!(note);
            }
            return step;
        }
        let recommended = select_solver(kind, host, pinned).map(|solver| solver.slug);
        return json!({
            "path": "extension",
            "activated": false,
            "captcha_kind": kind.as_str(),
            "host": host,
            "newly_loaded": newly_loaded,
            "loaded_solvers": loaded_solvers,
            "recommended_slug": recommended,
            "error": match recommended {
                Some(slug) => format!(
                    "no loaded extension handles {}; install '{slug}' with mcp_uc_seed_session",
                    kind.as_str()
                ),
                None => format!(
                    "no extension in the UC-2 catalogue handles {}; pass the unpacked extension in solver_dirs, or use the provider path",
                    kind.as_str()
                ),
            },
        });
    };

    let missing = solver.missing_secrets(secrets);
    let mut documents_written = 0usize;
    let mut storage_error = None;
    if missing.is_empty() {
        let documents = storage_for(solver, secrets, host);
        for document in &documents {
            match switchboard
                .apply_storage(&extension.id, &extension.path, document)
                .await
            {
                Ok(()) => documents_written += 1,
                Err(error) => {
                    storage_error = Some(error.to_string());
                    break;
                }
            }
        }
    }

    // Give the extension time to act, then check whether the challenge cleared.
    let (cleared, widget_seen, token_seen, polls, slider) =
        await_extension_clear(session, kind, timeout).await;

    let mut step = json!({
        "path": "extension",
        "activated": true,
        "captcha_kind": kind.as_str(),
        "host": host,
        "solver": {
            "slug": solver.slug,
            "id": extension.id,
            "name": extension.name,
            "priority": solver.priority,
        },
        "newly_loaded": newly_loaded,
        "loaded_solvers": loaded_solvers,
        "missing_secrets": missing,
        "storage_documents_written": documents_written,
        "storage_error": storage_error,
        "cleared": cleared,
        "widget_present": widget_seen,
        "token_present": token_seen,
        "polls": polls,
        "slider": slider,
    });
    if let Some(note) = unverifiable_family_note(kind) {
        step["note"] = json!(note);
    }
    step
}

/// Tag the text-CAPTCHA image and its answer field so they can be addressed by
/// selector.
///
/// A text CAPTCHA has no vendor widget to probe, so the image and the input are
/// found by name: an `<img>` whose id, class, alt or src mentions "captcha", and
/// a text input whose id, name or placeholder does. Both get a temporary
/// `data-uc-*` attribute, which is what the caller then selects on.
const TEXT_CAPTCHA_PROBE: &str = r#"(() => {
  const hint = (el) => ((el.id || '') + ' ' + (el.className || '') + ' ' + (el.alt || '') + ' ' + (el.src || '')).toLowerCase();
  const fieldHint = (el) => ((el.id || '') + ' ' + (el.name || '') + ' ' + (el.placeholder || '')).toLowerCase();
  const image = Array.from(document.images).find((el) => hint(el).includes('captcha'));
  if (!image) return { image: null, input: null };
  image.setAttribute('data-uc-captcha-image', '1');
  const input = Array.from(document.querySelectorAll('input[type=text], input:not([type])'))
    .find((el) => fieldHint(el).includes('captcha'));
  if (input) input.setAttribute('data-uc-captcha-input', '1');
  return {
    image: 'img[data-uc-captcha-image]',
    input: input ? 'input[data-uc-captcha-input]' : null,
  };
})()"#;

/// Read a text CAPTCHA with the local CPU OCR tier and type the answer in.
///
/// This is the free path: `uc-captcha`'s OCR tier runs on the CPU over a
/// stdin/stdout command contract, so it costs no API call and no credits. It
/// only applies to the image-text families, and it reports the reading it got
/// rather than claiming the page accepted it — acceptance is the target's
/// business, and the caller can see the answer it was given.
async fn resolve_via_ocr(session: &mut uc_browser::CdpSession) -> Value {
    let tier = uc_captcha::LocalOcrTier::from_env();
    if !tier.enabled() {
        return json!({
            "path": "ocr",
            "enabled": false,
            "error": format!("local OCR tier is off; set {} to enable it", uc_captcha::ocr::ENV_ENABLED),
        });
    }

    let probe = session
        .evaluate(TEXT_CAPTCHA_PROBE, false)
        .await
        .unwrap_or(Value::Null);
    let image_selector = probe
        .get("image")
        .and_then(Value::as_str)
        .map(str::to_string);
    let Some(image_selector) = image_selector else {
        return json!({
            "path": "ocr",
            "enabled": true,
            "image_found": false,
            "error": "no <img> on the page looks like a CAPTCHA",
        });
    };

    let png = match uc_browser::page::element_png(session, &image_selector).await {
        Ok(png) => png,
        Err(error) => {
            return json!({
                "path": "ocr",
                "enabled": true,
                "image_found": true,
                "error": format!("could not capture the CAPTCHA image: {error}"),
            })
        }
    };

    let reading = match tier.read(&png) {
        Some(reading) => reading,
        None => {
            // "No reading" covers two very different causes: a genuine low
            // confidence, and an engine that is not installed at all. UC-2's
            // tier folds both into `None`, and the second one is silent —
            // rapidocr ships without onnxruntime, so a plain
            // `pip install rapidocr` produces a backend that cannot import.
            // Name both possibilities rather than leaving an operator to
            // rediscover which one they hit.
            return json!({
                "path": "ocr",
                "enabled": true,
                "image_found": true,
                "image_bytes": png.len(),
                "text": null,
                "error": "the OCR tier returned no reading",
                "hint": "either the reading fell below the confidence floor (lower UC_OCR_MIN_CONFIDENCE), \
                         or the OCR backend cannot start. rapidocr does not declare onnxruntime, so an \
                         image built from requirements-ocr.txt alone has no inference engine.",
            });
        }
    };

    // A text CAPTCHA has no token to read back, so nothing here can prove the
    // target accepted the answer. `score` is the OCR engine's own confidence,
    // and a high score on distorted text is not the same thing as being right —
    // so the step never claims more than "an answer was typed".
    let mut step = json!({
        "path": "ocr",
        "enabled": true,
        "image_found": true,
        "image_bytes": png.len(),
        "text": reading.text,
        "score": reading.score,
        "typed": false,
        "verified": false,
    });

    let outcome = type_and_submit(session, &reading.text).await;
    for key in ["typed", "input_selector", "submitted", "submit", "error"] {
        if let Some(value) = outcome.get(key) {
            step[key] = value.clone();
        }
    }

    step
}

/// Script that tags the submit control belonging to the CAPTCHA input's form.
fn submit_selector_script(input_selector: &str) -> String {
    let input_json = serde_json::to_string(input_selector).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        r#"(() => {{
          const input = document.querySelector({input_json});
          const form = input && (input.form || input.closest('form'));
          const scope = form || document;
          const candidates = Array.from(
            scope.querySelectorAll('button[type=submit], button:not([type]), input[type=submit]')
          ).filter((el) => el.offsetParent !== null && !el.disabled);
          if (!candidates.length) return null;
          const button = candidates[0];
          button.setAttribute('data-uc-captcha-submit', '1');
          return 'button[data-uc-captcha-submit], input[data-uc-captcha-submit]';
        }})()"#
    )
}

/// Tag a usable submit control and return a selector for it.
///
/// A visible button wins over a hidden one, and the CAPTCHA input's own form
/// wins over a stray `input[type=submit]` elsewhere on the page.
async fn submit_selector(
    session: &mut uc_browser::CdpSession,
    input_selector: &str,
) -> Option<String> {
    let script = submit_selector_script(input_selector);
    session
        .evaluate(&script, false)
        .await
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
}

/// Centre of an element's border box, in CSS pixels.
async fn element_center(
    session: &mut uc_browser::CdpSession,
    selector: &str,
) -> Option<(f64, f64)> {
    let script = format!(
        "(() => {{ \
           const el = document.querySelector({selector:?}); \
           if (!el) return null; \
           const r = el.getBoundingClientRect(); \
           if (r.width <= 0 || r.height <= 0) return null; \
           return {{ x: r.left + r.width / 2, y: r.top + r.height / 2 }}; \
         }})()",
    );
    let value = session.evaluate(&script, false).await.ok()?;
    let x = value.get("x").and_then(Value::as_f64)?;
    let y = value.get("y").and_then(Value::as_f64)?;
    Some((x, y))
}

/// Type a text answer into the CAPTCHA field and submit the form.
async fn type_and_submit(session: &mut uc_browser::CdpSession, text: &str) -> Value {
    let probe = session
        .evaluate(TEXT_CAPTCHA_PROBE, false)
        .await
        .unwrap_or(Value::Null);
    let input_selector = probe
        .get("input")
        .and_then(Value::as_str)
        .map(str::to_string);
    let mut step = json!({ "typed": false, "verified": false });
    if let Some(input_selector) = input_selector {
        match uc_browser::page::type_text(session, &input_selector, text).await {
            Ok(true) => {
                step["typed"] = json!(true);
                step["input_selector"] = json!(input_selector);
                // Click the form's submit button when it has one. Implicit
                // submission on Enter is unreliable: a form with more than one
                // field, or whose button is the only submitter, swallows it.
                // Fall back to Enter for a form with no button.
                match submit_selector(session, &input_selector).await {
                    Some(selector) => match element_center(session, &selector).await {
                        Some((x, y)) => {
                            let clicked = session.click_at(x, y).await.is_ok();
                            step["submitted"] = json!(clicked);
                            step["submit"] = json!({ "method": "click", "selector": selector });
                        }
                        None => {
                            step["submitted"] = json!(false);
                            step["submit"] = json!({ "method": "click", "error": "the submit button has no box" });
                        }
                    },
                    None => {
                        let pressed =
                            uc_browser::page::press_key(session, uc_browser::page::KEY_ENTER, 0)
                                .await
                                .is_ok();
                        step["submitted"] = json!(pressed);
                        step["submit"] = json!({ "method": "enter" });
                    }
                }
            }
            Ok(false) => {
                step["error"] = json!("the CAPTCHA input could not be focused");
            }
            Err(error) => {
                step["error"] = json!(format!("could not type the answer: {error}"));
            }
        }
    } else {
        step["error"] = json!("no text input on the page looks like the CAPTCHA answer field");
    }
    step
}

/// Pull the token out of a provider solution object.
fn solution_token(solution: &Value) -> Option<String> {
    const KEYS: [&str; 8] = [
        "gRecaptchaResponse",
        "g-recaptcha-response",
        "hcaptchaResponse",
        "h-captcha-response",
        "cf-turnstile-response",
        "token",
        "response",
        "value",
    ];
    for key in KEYS {
        if let Some(token) = solution.get(key).and_then(Value::as_str) {
            let token = token.trim();
            if !token.is_empty() {
                return Some(token.to_string());
            }
        }
    }
    solution
        .as_str()
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_string)
}

/// Write a provider token into the page's response fields.
async fn inject_solution_token(
    session: &mut uc_browser::CdpSession,
    kind: CaptchaKind,
    token: &str,
) -> Value {
    let token_json = serde_json::to_string(token).unwrap_or_else(|_| "\"\"".to_string());
    let kind_json = serde_json::to_string(kind.as_str()).unwrap_or_else(|_| "\"\"".to_string());
    let script = format!(
        r#"(() => {{
          const token = {token_json};
          const kind = {kind_json};
          const fields = [];
          const set = (el, name) => {{
            if (!el) return;
            el.value = token;
            el.setAttribute('value', token);
            el.dispatchEvent(new Event('input', {{ bubbles: true }}));
            el.dispatchEvent(new Event('change', {{ bubbles: true }}));
            fields.push(name);
          }};
          const recaptcha = document.querySelector('textarea[name="g-recaptcha-response"]') || document.getElementById('g-recaptcha-response');
          const hcaptcha = document.querySelector('textarea[name="h-captcha-response"]') || document.querySelector('[name="h-captcha-response"]');
          const turnstile = document.querySelector('input[name="cf-turnstile-response"]') || document.querySelector('textarea[name="cf-turnstile-response"]');
          if (kind === 'recaptcha') set(recaptcha, 'g-recaptcha-response');
          else if (kind === 'hcaptcha') set(hcaptcha, 'h-captcha-response');
          else if (kind === 'turnstile') set(turnstile, 'cf-turnstile-response');
          if (!fields.length) {{
            set(recaptcha, 'g-recaptcha-response');
            set(hcaptcha, 'h-captcha-response');
            set(turnstile, 'cf-turnstile-response');
          }}
          return {{ fields }};
        }})()"#
    );
    session
        .evaluate(&script, false)
        .await
        .unwrap_or(Value::Null)
}

/// Whether any known response field on the page holds a token.
async fn response_token_present(session: &mut uc_browser::CdpSession) -> bool {
    const SCRIPT: &str = r#"(() => {
      const selectors = [
        'textarea[name="g-recaptcha-response"]',
        '#g-recaptcha-response',
        'textarea[name="h-captcha-response"]',
        '[name="h-captcha-response"]',
        'input[name="cf-turnstile-response"]',
        'textarea[name="cf-turnstile-response"]'
      ];
      return selectors.some((selector) => {
        const el = document.querySelector(selector);
        return !!(el && el.value && el.value.length > 0);
      });
    })()"#;
    session
        .evaluate(SCRIPT, false)
        .await
        .ok()
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
}

/// Resolve a challenge on the attached page.
pub async fn resolve_challenge(
    state: &ServerState,
    args: ResolveChallengeArgs,
) -> ToolResult<Value> {
    let challenge_type = ChallengeKind::parse(&args.challenge_type).ok_or_else(|| {
        UcMcpError::InvalidArgument(format!(
            "challenge_type must be standard_verification, interactive_challenge, or custom_image (got '{}')",
            args.challenge_type
        ))
    })?;
    let challenge_type_name = challenge_type.as_str();

    let resolution = Resolution::parse(&args.resolution).ok_or_else(|| {
        UcMcpError::InvalidArgument(format!(
            "resolution must be auto, in_browser, extension, ocr, or provider (got '{}')",
            args.resolution
        ))
    })?;
    let service = resolve_service(args.provider.as_deref()).map_err(UcMcpError::InvalidArgument)?;

    let kind = match args.captcha_kind.as_deref() {
        Some(raw) => CaptchaKind::parse(raw).ok_or_else(|| {
            UcMcpError::InvalidArgument(format!(
                "captcha_kind must be one of {:?} (got '{raw}')",
                CaptchaKind::all()
                    .iter()
                    .map(|kind| kind.as_str())
                    .collect::<Vec<_>>()
            ))
        })?,
        None => challenge_type.default_captcha_kind(),
    };

    let handle = state.sessions.resolve(args.session_id.as_deref()).await?;
    let mut session = handle.lock().await;
    note_call(&mut session);

    let session_id = session.id.clone();
    // The launch URL is not the page the challenge is on: a session is
    // navigated after launch, so the current document is what names the host a
    // solver is scoped to. Falling back to the launch URL reported `about:blank`
    // and scoped every solver to the host `about`.
    let page_url = match args.page_url.clone() {
        Some(url) => Some(url),
        None => {
            let current = session.cdp.current_url().await.unwrap_or_default();
            Some(if current.is_empty() {
                session.target_url.clone()
            } else {
                current
            })
        }
    };
    let host = page_url.as_deref().and_then(host_of);
    let mut steps: Vec<Value> = Vec::new();

    let try_in_browser = matches!(resolution, Resolution::Auto | Resolution::InBrowser)
        && challenge_type != ChallengeKind::CustomImage;
    let try_extension = matches!(resolution, Resolution::Auto | Resolution::Extension);
    // The OCR tier reads an image, so it only applies to the text families. In
    // `auto` it runs before the extension because it is local and free.
    let try_ocr = matches!(resolution, Resolution::Auto | Resolution::Ocr)
        && matches!(kind, CaptchaKind::ImageText | CaptchaKind::NumericText);
    let try_provider = matches!(resolution, Resolution::Auto | Resolution::Provider);

    // Path 1: in-browser solving. A custom image challenge has no widget to
    // click, so it goes straight to the extension or provider.
    if try_in_browser {
        let detected = detect_challenge(&mut session.cdp).await;
        let options = SolverOptions {
            max_attempts: args.max_attempts.max(1),
            attempt_delay: Duration::from_secs(4),
            settle_delay: Duration::from_secs(args.settle_delay_secs),
        };
        let outcome = solve_cloudflare_challenge(&mut session.cdp, &options).await;
        let widget = widget_present(&mut session.cdp, kind).await;
        let token = token_present(&mut session.cdp, kind).await;
        let (clear, label) = in_browser_verdict(kind, outcome, widget, token);
        let mut step = json!({
            "path": "in_browser",
            "detected": detected.map(|kind| kind.label()),
            "outcome": label,
            "solver_outcome": solver_label(outcome),
            "attempts": match outcome {
                SolveOutcome::NotDetected => 0,
                SolveOutcome::Solved { attempts } | SolveOutcome::Failed { attempts } => attempts,
            },
            "widget_present": widget,
            "token_present": token,
        });
        // A managed challenge has no widget to click: it clears when Cloudflare's
        // own scoring accepts the browser, and the largest input to that score is
        // the egress IP. Say so instead of leaving "failed" to read as a solver
        // bug the operator should keep retrying.
        if !clear && detected.is_some() && !widget {
            step["hint"] = json!(
                "the interstitial persisted with no widget to click, which is a Cloudflare \
                 managed challenge: it clears on browser and egress reputation, not on a solve. \
                 Check the egress IP's ASN first (a datacenter range is scored as a bot), then \
                 retry with headless_mode=false and a residential proxy."
            );
        }
        // The Cloudflare solver only knows its own two challenges, so a
        // reCAPTCHA or hCaptcha widget is left for the extension path.
        if !clear && detected.is_none() && widget {
            step["hint"] = json!(
                "the Cloudflare solver does not handle this family: the widget is still on \
                 the page with no token, so the extension, OCR, or provider path has to clear it."
            );
        }
        steps.push(step);
        if clear {
            return Ok(json!({
                "session_id": session_id,
                "challenge_type": challenge_type_name,
                "captcha_kind": kind.as_str(),
                "resolved": true,
                "resolved_by": "in_browser",
                "page_url": page_url,
                "steps": steps,
            }));
        }
    }

    // Path 2: the local CPU OCR tier. Free and fast, so it runs before the
    // extension for the text families.
    if try_ocr {
        let step = resolve_via_ocr(&mut session.cdp).await;
        let typed = step.get("typed").and_then(Value::as_bool).unwrap_or(false);
        steps.push(step);
        if typed {
            // `verified` is false and stays false: the OCR tier read the image
            // and the answer is in the field, but only the target can say
            // whether it was right. Callers that need certainty should compare
            // the page after this call, not trust `resolved`.
            return Ok(json!({
                "session_id": session_id,
                "challenge_type": challenge_type_name,
                "captcha_kind": kind.as_str(),
                "resolved": true,
                "resolved_by": "ocr",
                "verified": false,
                "page_url": page_url,
                "steps": steps,
            }));
        }
    }

    // Path 3: a solver extension from the UC-2 catalogue.
    if try_extension {
        let secrets = args
            .solver_secrets
            .as_ref()
            .map(SolverSecretsArgs::resolve)
            .unwrap_or_else(SolverSecrets::from_env);
        let step = resolve_via_extension(
            &mut session,
            kind,
            host.as_deref(),
            args.solver_slug.as_deref(),
            &args.solver_dirs,
            &secrets,
            Duration::from_secs(
                args.extension_timeout_secs
                    .unwrap_or_else(|| default_extension_timeout(kind))
                    .max(1),
            ),
        )
        .await;
        let cleared = step
            .get("cleared")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        steps.push(step);
        if cleared {
            return Ok(json!({
                "session_id": session_id,
                "challenge_type": challenge_type_name,
                "captcha_kind": kind.as_str(),
                "resolved": true,
                "resolved_by": "extension",
                "page_url": page_url,
                "steps": steps,
            }));
        }
    }

    // Path 4: the local Claude OCR bridge, health-checked only.
    if args.use_claude_proxy {
        let client = reqwest::Client::new();
        let defaults = proxy_defaults();
        let healthy =
            is_proxy_healthy_at(&client, &defaults.base_url, Duration::from_secs(3)).await;
        steps.push(json!({
            "path": "claude_proxy_bridge",
            "base_url": defaults.base_url,
            "model": defaults.model,
            "healthy": healthy,
            "note": "health probe only; the bridge is used by the solver and discovery clients, not as a CAPTCHA solver",
        }));
    }

    // Path 5: a provider API.
    let api_key = resolve_api_key(args.api_key.as_deref());
    let task_type = task_type_for(challenge_type, args.task_type.as_deref());

    if !try_provider {
        return Ok(json!({
            "session_id": session_id,
            "challenge_type": challenge_type_name,
            "captcha_kind": kind.as_str(),
            "resolved": false,
            "resolved_by": null,
            "page_url": page_url,
            "task_type": task_type,
            "steps": steps,
        }));
    }

    if service == CaptchaService::Local {
        steps.push(json!({
            "path": "provider_api",
            "service": "local",
            "skipped": true,
            "note": "the local provider has no API client; use resolution=ocr for local OCR or choose capsolver, 2captcha, or anticaptcha",
        }));
        return Ok(json!({
            "session_id": session_id,
            "challenge_type": challenge_type_name,
            "captcha_kind": kind.as_str(),
            "resolved": false,
            "resolved_by": null,
            "page_url": page_url,
            "task_type": task_type,
            "steps": steps,
        }));
    }

    let Some(api_key) = api_key else {
        steps.push(json!({
            "path": "provider_api",
            "service": service_name(service),
            "error": format!("no API key; set {CAPTCHA_API_KEY_ENV} or pass api_key"),
        }));
        return Ok(json!({
            "session_id": session_id,
            "challenge_type": challenge_type_name,
            "captcha_kind": kind.as_str(),
            "resolved": false,
            "resolved_by": null,
            "page_url": page_url,
            "task_type": task_type,
            "steps": steps,
        }));
    };

    let dispatcher = get_dispatcher(service_name(service), &api_key, None, false, false);
    let mut params: Map<String, Value> = args.params.clone().unwrap_or_default();
    if let Some(site_key) = &args.site_key {
        params.insert("sitekey".to_string(), json!(site_key));
    }
    if let Some(url) = &page_url {
        params.insert("websiteURL".to_string(), json!(url));
    }
    if !params.contains_key("type") {
        params.insert("type".to_string(), json!(task_type));
    }

    let solution = dispatcher.solve(task_type, params).await;
    let mut resolved = false;
    let mut step = json!({
        "path": "provider_api",
        "service": service_name(service),
        "task_type": task_type,
        "resolved": false,
    });
    if let Some(solution) = &solution {
        let keys: Vec<String> = solution
            .as_object()
            .map(|object| object.keys().cloned().collect())
            .unwrap_or_default();
        step["solution_keys"] = json!(keys);
        if let Some(token) = solution_token(solution) {
            let injected = inject_solution_token(&mut session.cdp, kind, &token).await;
            let token_present = response_token_present(&mut session.cdp).await;
            step["injected"] = injected;
            step["token_present"] = json!(token_present);
            step["cleared"] = json!(token_present);
            step["verified"] = json!(token_present);
            resolved = token_present;
        } else if let Some(text) = solution
            .get("text")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            let outcome = type_and_submit(&mut session.cdp, text).await;
            step["text"] = json!(text);
            for key in ["typed", "input_selector", "submitted", "submit", "error"] {
                if let Some(value) = outcome.get(key) {
                    step[key] = value.clone();
                }
            }
            step["verified"] = json!(false);
            resolved = outcome
                .get("typed")
                .and_then(Value::as_bool)
                .unwrap_or(false);
        } else {
            step["error"] = json!("provider returned a solution with no token or text");
        }
    } else {
        step["error"] = json!("provider returned no solution");
    }
    step["resolved"] = json!(resolved);
    steps.push(step);

    Ok(json!({
        "session_id": session_id,
        "challenge_type": challenge_type_name,
        "captcha_kind": kind.as_str(),
        "resolved": resolved,
        "resolved_by": if resolved { Some("provider_api") } else { None },
        "page_url": page_url,
        "task_type": task_type,
        "steps": steps,
    }))
}

/// Provider name used by the dispatcher and its telemetry.
fn service_name(service: CaptchaService) -> &'static str {
    match service {
        CaptchaService::Capsolver => "capsolver",
        CaptchaService::Twocaptcha => "2captcha",
        CaptchaService::Anticaptcha => "anticaptcha",
        CaptchaService::Local => "local",
    }
}

/// Expose the provider catalogue for diagnostics.
pub fn provider_catalogue() -> Value {
    let mut services = HashMap::new();
    for service in [
        CaptchaService::Capsolver,
        CaptchaService::Twocaptcha,
        CaptchaService::Anticaptcha,
        CaptchaService::Local,
    ] {
        services.insert(
            service_name(service).to_string(),
            json!({
                "base_url": uc_captcha::dispatcher::provider_base_url(service),
                "requires_api_key": !matches!(service, CaptchaService::Local),
            }),
        );
    }
    json!({
        "services": services,
        "task_types": {
            "recaptcha": TYPE_RECAPTCHA,
            "hcaptcha": TYPE_HCAPTCHA,
            "image_select": TYPE_IMG_SELECT,
            "text": TYPE_TEXT,
            "auto": TYPE_AUTO,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_names_are_validated_instead_of_defaulting() {
        assert_eq!(parse_service("capsolver"), Some(CaptchaService::Capsolver));
        assert_eq!(parse_service("2captcha"), Some(CaptchaService::Twocaptcha));
        assert_eq!(
            parse_service("twocaptcha"),
            Some(CaptchaService::Twocaptcha)
        );
        assert_eq!(
            parse_service("anticaptcha"),
            Some(CaptchaService::Anticaptcha)
        );
        assert_eq!(parse_service("local"), Some(CaptchaService::Local));
        assert_eq!(parse_service("none"), Some(CaptchaService::Local));
        assert_eq!(parse_service("bogus"), None);
        assert!(resolve_service(Some("bogus")).is_err());
    }

    #[test]
    fn the_submit_selector_is_scoped_to_the_captcha_inputs_form() {
        let script = submit_selector_script("input[data-uc-captcha-input]");
        assert!(script.contains("input.form"));
        assert!(script.contains("closest('form')"));
        assert!(script.contains("input[data-uc-captcha-input]"));
    }

    #[test]
    fn provider_solution_tokens_are_extracted_from_known_fields() {
        assert_eq!(
            solution_token(&json!({"gRecaptchaResponse": "token-a"})).as_deref(),
            Some("token-a")
        );
        assert_eq!(
            solution_token(&json!({"hcaptchaResponse": "token-b"})).as_deref(),
            Some("token-b")
        );
        assert_eq!(
            solution_token(&json!({"cf-turnstile-response": "token-c"})).as_deref(),
            Some("token-c")
        );
        assert_eq!(solution_token(&json!({"text": "KGH2S"})), None);
    }

    #[test]
    fn the_twocaptcha_service_name_matches_the_dispatcher() {
        assert_eq!(service_name(CaptchaService::Twocaptcha), "2captcha");
        assert_eq!(service_name(CaptchaService::Capsolver), "capsolver");
    }

    #[test]
    fn challenge_types_map_onto_provider_tasks() {
        assert_eq!(
            task_type_for(ChallengeKind::StandardVerification, None),
            TYPE_RECAPTCHA
        );
        assert_eq!(
            task_type_for(ChallengeKind::InteractiveChallenge, None),
            TYPE_HCAPTCHA
        );
        assert_eq!(
            task_type_for(ChallengeKind::CustomImage, None),
            TYPE_IMG_SELECT
        );
    }

    #[test]
    fn each_widget_family_probes_its_own_selector_and_token_field() {
        let recaptcha = widget_probe_script(CaptchaKind::Recaptcha).expect("recaptcha probe");
        assert!(recaptcha.contains("g-recaptcha"));
        assert!(recaptcha.contains("g-recaptcha-response"));

        let hcaptcha = widget_probe_script(CaptchaKind::Hcaptcha).expect("hcaptcha probe");
        assert!(hcaptcha.contains("h-captcha"));
        assert!(hcaptcha.contains("h-captcha-response"));

        let turnstile = widget_probe_script(CaptchaKind::Turnstile).expect("turnstile probe");
        assert!(turnstile.contains("cf-turnstile"));
        assert!(turnstile.contains("cf-turnstile-response"));

        // The token probe must be a single valid selector list: the earlier
        // form kept the comma inside the first attribute selector, so
        // querySelector threw and token_present was always false.
        for (kind, field) in [
            (CaptchaKind::Recaptcha, "g-recaptcha-response"),
            (CaptchaKind::Hcaptcha, "h-captcha-response"),
            (CaptchaKind::Turnstile, "cf-turnstile-response"),
        ] {
            let script = widget_probe_script(kind).expect("probe");
            let expected = format!("textarea[name=\"{field}\"], input[name=\"{field}\"]");
            assert!(script.contains(&expected), "{}: {script}", kind.as_str());
            assert!(
                !script.contains(&format!("name=\"{field}\",")),
                "{} keeps the malformed selector: {script}",
                kind.as_str()
            );
        }
    }

    #[test]
    fn image_grid_families_get_a_longer_extension_window() {
        assert_eq!(
            default_extension_timeout(CaptchaKind::Recaptcha),
            DEFAULT_IMAGE_GRID_EXTENSION_TIMEOUT_SECS
        );
        assert_eq!(
            default_extension_timeout(CaptchaKind::Hcaptcha),
            DEFAULT_IMAGE_GRID_EXTENSION_TIMEOUT_SECS
        );
        for kind in [
            CaptchaKind::Turnstile,
            CaptchaKind::Slider,
            CaptchaKind::ImageText,
            CaptchaKind::NumericText,
        ] {
            assert_eq!(
                default_extension_timeout(kind),
                DEFAULT_EXTENSION_TIMEOUT_SECS,
                "{}",
                kind.as_str()
            );
        }
    }

    #[test]
    fn a_page_without_a_widget_is_not_reported_as_cleared() {
        // No widget was ever seen and no token appeared: nothing was cleared.
        assert!(!poll_cleared(false, false, false, true));
        // The widget is still on the page without a token.
        assert!(!poll_cleared(false, true, true, true));
        // A widget that was seen and has since left the page, with no
        // Cloudflare interstitial left behind, is a clear.
        assert!(poll_cleared(false, false, true, true));
        // A persisting Cloudflare interstitial is not clear even if the widget
        // left.
        assert!(!poll_cleared(false, false, true, false));
        // A token is proof on its own.
        assert!(poll_cleared(true, true, true, false));
    }

    #[test]
    fn image_families_have_no_widget_to_probe() {
        assert!(widget_probe_script(CaptchaKind::ImageText).is_none());
        assert!(widget_probe_script(CaptchaKind::ImageGrid).is_none());
        assert!(widget_probe_script(CaptchaKind::NumericText).is_none());
    }

    #[test]
    fn the_slider_probe_watches_the_widget_and_reads_no_token() {
        let slider = widget_probe_script(CaptchaKind::Slider).expect("slider probe");
        assert!(slider.contains("aliyunCaptcha-window-popup"));
        assert!(slider.contains("window-show"));
        assert!(slider.contains("const token = false"));
    }

    #[test]
    fn a_token_that_arrives_after_the_solver_gave_up_is_reported_as_solved() {
        // The Turnstile widget issued its token after the click loop gave up:
        // the page is solved even though the solver's own verdict was `failed`.
        let (clear, label) = in_browser_verdict(
            CaptchaKind::Turnstile,
            SolveOutcome::Failed { attempts: 2 },
            true,
            true,
        );
        assert!(clear);
        assert_eq!(label, "solved");
        assert_eq!(solver_label(SolveOutcome::Failed { attempts: 2 }), "failed");
    }

    #[test]
    fn a_widget_with_no_token_is_not_reported_as_clear() {
        for kind in [
            CaptchaKind::Recaptcha,
            CaptchaKind::Hcaptcha,
            CaptchaKind::Turnstile,
        ] {
            let (clear, label) = in_browser_verdict(kind, SolveOutcome::NotDetected, true, false);
            assert!(!clear, "{}", kind.as_str());
            assert_eq!(label, "not_detected", "{}", kind.as_str());
        }
    }

    #[test]
    fn a_widget_that_already_holds_a_token_is_clear_for_every_family() {
        for kind in [
            CaptchaKind::Recaptcha,
            CaptchaKind::Hcaptcha,
            CaptchaKind::Turnstile,
        ] {
            let (clear, label) = in_browser_verdict(kind, SolveOutcome::NotDetected, true, true);
            assert!(clear, "{}", kind.as_str());
            assert_eq!(label, "solved", "{}", kind.as_str());
        }
    }

    #[test]
    fn a_cleared_interstitial_is_solved_and_a_persisting_one_failed() {
        let (clear, label) = in_browser_verdict(
            CaptchaKind::Turnstile,
            SolveOutcome::Solved { attempts: 1 },
            false,
            false,
        );
        assert!(clear);
        assert_eq!(label, "solved");

        let (clear, label) = in_browser_verdict(
            CaptchaKind::Turnstile,
            SolveOutcome::Failed { attempts: 5 },
            false,
            false,
        );
        assert!(!clear);
        assert_eq!(label, "failed");
    }

    #[test]
    fn image_families_never_claim_a_clear_from_the_in_browser_path() {
        for kind in [
            CaptchaKind::ImageText,
            CaptchaKind::ImageGrid,
            CaptchaKind::NumericText,
        ] {
            let (clear, label) = in_browser_verdict(kind, SolveOutcome::NotDetected, false, false);
            assert!(!clear, "{}", kind.as_str());
            assert_eq!(label, "not_detected", "{}", kind.as_str());
            assert!(
                unverifiable_family_note(kind).is_some(),
                "{}",
                kind.as_str()
            );
        }
        assert!(unverifiable_family_note(CaptchaKind::Turnstile).is_none());
        assert!(unverifiable_family_note(CaptchaKind::Slider).is_none());
    }

    #[test]
    fn an_explicit_task_type_wins() {
        assert_eq!(
            task_type_for(ChallengeKind::CustomImage, Some("text")),
            TYPE_TEXT
        );
        assert_eq!(
            task_type_for(ChallengeKind::CustomImage, Some("unknown")),
            TYPE_AUTO
        );
    }

    #[test]
    fn challenge_wire_names_match_the_schema() {
        assert_eq!(
            ChallengeKind::StandardVerification.as_str(),
            "standard_verification"
        );
        assert_eq!(
            ChallengeKind::InteractiveChallenge.as_str(),
            "interactive_challenge"
        );
        assert_eq!(ChallengeKind::CustomImage.as_str(), "custom_image");
    }

    #[test]
    fn challenge_types_parse_from_the_wire_name() {
        assert_eq!(
            ChallengeKind::parse("standard_verification"),
            Some(ChallengeKind::StandardVerification)
        );
        assert_eq!(
            ChallengeKind::parse(" CUSTOM_IMAGE "),
            Some(ChallengeKind::CustomImage)
        );
        assert_eq!(ChallengeKind::parse("turnstile"), None);
    }

    #[test]
    fn challenge_types_imply_a_captcha_family() {
        assert_eq!(
            ChallengeKind::StandardVerification.default_captcha_kind(),
            CaptchaKind::Recaptcha
        );
        assert_eq!(
            ChallengeKind::InteractiveChallenge.default_captcha_kind(),
            CaptchaKind::Turnstile
        );
        assert_eq!(
            ChallengeKind::CustomImage.default_captcha_kind(),
            CaptchaKind::ImageText
        );
    }

    #[test]
    fn resolution_paths_parse() {
        assert_eq!(Resolution::parse("auto"), Some(Resolution::Auto));
        assert_eq!(Resolution::parse("EXTENSION"), Some(Resolution::Extension));
        assert_eq!(Resolution::parse("ocr"), Some(Resolution::Ocr));
        assert_eq!(Resolution::parse("local_ocr"), Some(Resolution::Ocr));
        assert_eq!(Resolution::parse("provider"), Some(Resolution::Provider));
        assert_eq!(Resolution::parse("telepathy"), None);
    }

    #[test]
    fn text_captcha_probe_tags_image_and_input() {
        assert!(TEXT_CAPTCHA_PROBE.contains("data-uc-captcha-image"));
        assert!(TEXT_CAPTCHA_PROBE.contains("data-uc-captcha-input"));
        assert!(TEXT_CAPTCHA_PROBE.contains("document.images"));
    }

    #[test]
    fn hosts_are_extracted_from_urls() {
        assert_eq!(
            host_of("https://login.example.edu/signin?x=1"),
            Some("login.example.edu".to_string())
        );
        assert_eq!(
            host_of("http://user:pass@example.com:8080/path"),
            Some("example.com".to_string())
        );
        assert_eq!(host_of("about:blank"), Some("about".to_string()));
    }

    #[test]
    fn the_catalogue_lists_every_provider() {
        let catalogue = provider_catalogue();
        assert!(catalogue["services"]["capsolver"]["base_url"].is_string());
        assert_eq!(catalogue["services"]["local"]["requires_api_key"], false);
    }

    #[test]
    fn byok_overrides_build_a_provider_config() {
        let args = SolverSecretsArgs {
            byok_provider: Some("openai".to_string()),
            byok_api_key: Some("sk-test".to_string()),
            byok_model: Some("gpt-test".to_string()),
            ..SolverSecretsArgs::default()
        };
        let secrets = args.resolve();
        let byok = secrets.byok.expect("byok config");
        assert_eq!(byok.provider.id, "openai");
        assert_eq!(byok.api_key, "sk-test");
        assert_eq!(byok.model, "gpt-test");
    }

    #[test]
    fn an_unknown_byok_provider_is_ignored() {
        // `resolve` starts from the environment, so the assertion is that the
        // bogus override never becomes the active provider.
        let args = SolverSecretsArgs {
            byok_provider: Some("not-a-provider".to_string()),
            byok_api_key: Some("sk-test".to_string()),
            ..SolverSecretsArgs::default()
        };
        if let Some(byok) = args.resolve().byok {
            assert_ne!(byok.provider.id, "not-a-provider");
        }
    }
}
