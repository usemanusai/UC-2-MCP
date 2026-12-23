//! Challenge resolution switchboard.
//!
//! Five resolution paths, tried in the order the reference engine uses them:
//!
//! 1. **In-browser** — `uc-browser::cloudflare` patches `isTrusted`, clicks the
//!    widget, and verifies the interstitial cleared.
//! 2. **Local OCR** — `uc-captcha`'s CPU tier reads a text CAPTCHA image over a
//!    stdin/stdout command contract. No API call, no credits.
//! 3. **Solver extension** — one of the eight Chrome Web Store resolvers in the
//!    UC-2 catalogue, activated through the `Extensions` CDP domain.
//! 4. **Claude proxy bridge** — the local OCR bridge, health-checked before use.
//! 5. **Provider APIs** — CapSolver, 2Captcha, or AntiCaptcha through the
//!    `uc-captcha` dispatcher, which records per-service telemetry.

use std::collections::HashMap;
use std::time::Duration;

use rand::Rng;

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use uc_browser::cloudflare::{
    detect_challenge, solve_cloudflare_challenge, SolveOutcome, SolverOptions,
};
use uc_browser::interaction::move_mouse_stealth;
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

/// Default window an activated extension gets to clear the challenge.
const DEFAULT_EXTENSION_TIMEOUT_SECS: u64 = 45;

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
    /// AIMS roll number for the site autofill extension.
    #[serde(default)]
    pub aims_username: Option<String>,
    /// AIMS password for the site autofill extension.
    #[serde(default)]
    pub aims_password: Option<String>,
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
        if let Some(value) = non_empty(&self.aims_username) {
            secrets.aims_username = Some(value);
        }
        if let Some(value) = non_empty(&self.aims_password) {
            secrets.aims_password = Some(value);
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
    /// Seconds an activated extension gets to clear the challenge.
    #[serde(default = "default_extension_timeout")]
    pub extension_timeout_secs: u64,
    /// Provider override: `capsolver`, `twocaptcha`, `anticaptcha`, or `local`.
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

fn default_extension_timeout() -> u64 {
    DEFAULT_EXTENSION_TIMEOUT_SECS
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

/// Resolve the provider from the argument or the environment.
fn resolve_service(explicit: Option<&str>) -> CaptchaService {
    match explicit {
        Some(value) => CaptchaService::parse(value),
        None => match std::env::var(CAPTCHA_SERVICE_ENV) {
            Ok(value) => CaptchaService::parse(&value),
            Err(_) => CaptchaService::Capsolver,
        },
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
        _ => return None,
    };
    let widget = format!("{widget:?}");
    Some(format!(
        "(() => {{ \
           const widget = document.querySelector({widget}); \
           const field = document.querySelector('textarea[name=\"{field}\"], input[name=\"{field}\"]'); \
           return {{ widget: !!widget, token: !!(field && field.value) }}; \
         }})()",
    ))
}

/// Whether the page holds a widget of `kind`.
async fn widget_present(session: &mut uc_browser::CdpSession, kind: CaptchaKind) -> bool {
    probe_widget(session, kind).await.0
}

/// The Turnstile widget's viewport rectangle, read from the accessibility tree.
///
/// A managed challenge renders its widget inside a closed shadow root, so the
/// page's own DOM cannot see the iframe. The accessibility tree still lists it
/// as an `Iframe` node carrying a `backendDOMNodeId`, and `DOM.getBoxModel`
/// resolves that id to the widget's rectangle. The DOM agent is switched off
/// again before returning so it does not stay attached to the page.
async fn turnstile_rect_via_ax(
    session: &mut uc_browser::CdpSession,
) -> Option<(f64, f64, f64, f64)> {
    let tree = session
        .call("Accessibility.getFullAXTree", json!({}))
        .await
        .ok()?;
    let nodes = tree.get("nodes").and_then(Value::as_array)?;
    let mut best: Option<(f64, f64, f64, f64, f64)> = None;
    for node in nodes {
        let role = node
            .pointer("/role/value")
            .and_then(Value::as_str)
            .unwrap_or("");
        if role != "Iframe" {
            continue;
        }
        let name = node
            .pointer("/name/value")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        if !name.contains("cloudflare") && !name.contains("challenge") {
            continue;
        }
        let Some(backend) = node.get("backendDOMNodeId").and_then(Value::as_i64) else {
            continue;
        };
        let Ok(model) = session
            .call("DOM.getBoxModel", json!({"backendNodeId": backend}))
            .await
        else {
            continue;
        };
        let Some((left, right, top, bottom)) = quad_bounds(&model) else {
            continue;
        };
        let area = (right - left) * (bottom - top);
        if best
            .map(|(largest, _, _, _, _)| area > largest)
            .unwrap_or(true)
        {
            best = Some((area, left, right, top, bottom));
        }
    }
    if best.is_some() {
        let _ = session.call("DOM.disable", json!({})).await;
    }
    best.map(|(_, left, right, top, bottom)| (left, right, top, bottom))
}

/// Bounding box of a `DOM.getBoxModel` content quad.
fn quad_bounds(model: &Value) -> Option<(f64, f64, f64, f64)> {
    let quad = model.pointer("/model/content")?.as_array()?;
    let xs: Vec<f64> = quad.iter().step_by(2).filter_map(Value::as_f64).collect();
    let ys: Vec<f64> = quad
        .iter()
        .skip(1)
        .step_by(2)
        .filter_map(Value::as_f64)
        .collect();
    if xs.len() < 4 || ys.len() < 4 {
        return None;
    }
    let left = xs.iter().cloned().fold(f64::INFINITY, f64::min);
    let right = xs.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let top = ys.iter().cloned().fold(f64::INFINITY, f64::min);
    let bottom = ys.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    if right <= left || bottom <= top {
        return None;
    }
    Some((left, right, top, bottom))
}

/// Click the Turnstile checkbox through CDP geometry.
///
/// The widget loads lazily, so this waits for the iframe before clicking, then
/// moves the cursor along the same human-like path as
/// `mcp_uc_interact_human`: the widget ignores a bare press/release.
async fn click_turnstile_via_cdp(
    session: &mut crate::session::BrowserSession,
) -> Result<Value, String> {
    let started = std::time::Instant::now();
    let mut rect = None;
    for attempt in 0..10 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        if let Some(found) = turnstile_rect_via_ax(&mut session.cdp).await {
            rect = Some(found);
            break;
        }
    }
    let (left, right, top, bottom) = rect.ok_or_else(|| "no turnstile iframe".to_string())?;
    let width = right - left;
    let height = bottom - top;
    // The checkbox sits at the left edge of the widget, vertically centred.
    let x = left + (width * 0.06).clamp(6.0, 20.0);
    let y = top + height / 2.0;
    let viewport = session
        .cdp
        .evaluate(
            "({ width: window.innerWidth, height: window.innerHeight })",
            false,
        )
        .await
        .ok()
        .and_then(|value| {
            Some((
                value.get("width").and_then(Value::as_f64)?,
                value.get("height").and_then(Value::as_f64)?,
            ))
        })
        .unwrap_or((1280.0, 800.0));
    let start = (
        session.rng.random_range(0.0..viewport.0.max(1.0)),
        session.rng.random_range(0.0..viewport.1.max(1.0)),
    );
    let element_at = session
        .cdp
        .evaluate(
            &format!(
                "(() => {{ const el = document.elementFromPoint({x}, {y}); \
                   return el ? {{ tag: el.tagName, id: el.id, cls: String(el.className).slice(0, 80) }} : null; }})()"
            ),
            false,
        )
        .await
        .ok();
    let crate::session::BrowserSession { cdp, rng, .. } = &mut *session;
    let outcome = move_mouse_stealth(cdp, start, (x, y), (24.0, 24.0), false, rng)
        .await
        .map_err(|error| format!("move: {error}"))?;
    cdp.click_at(x, y)
        .await
        .map_err(|error| format!("click: {error}"))?;
    Ok(json!({
        "x": x,
        "y": y,
        "elapsed_ms": started.elapsed().as_millis(),
        "start": {"x": start.0, "y": start.1},
        "path_points": outcome.points,
        "element_at": element_at,
    }))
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

/// Poll until the challenge clears, the token appears, or `timeout` elapses.
///
/// `detect_challenge` only knows Cloudflare's interstitial and Turnstile, so a
/// reCAPTCHA or hCaptcha page reads as "no challenge" on the first poll and the
/// wait would end before the extension had a chance to run. The widget probe is
/// what keeps the loop honest for every family.
async fn poll_for_clear(
    session: &mut crate::session::BrowserSession,
    kind: CaptchaKind,
    timeout: Duration,
) -> (bool, bool, bool, u32) {
    let deadline = std::time::Instant::now() + timeout;
    let mut cleared = false;
    let mut polls = 0u32;
    let mut widget_seen = false;
    let mut token_seen = false;
    while std::time::Instant::now() < deadline {
        polls += 1;
        let widget = widget_present(&mut session.cdp, kind).await;
        let token = token_present(&mut session.cdp, kind).await;
        widget_seen = widget;
        token_seen = token;
        let cloudflare_clear = detect_challenge(&mut session.cdp).await.is_none();
        if token || (!widget && cloudflare_clear) {
            cleared = true;
            break;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    (cleared, widget_seen, token_seen, polls)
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
            let (cleared, widget_seen, token_seen, polls) =
                poll_for_clear(session, kind, timeout).await;
            return json!({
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
            });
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
    let (cleared, widget_seen, token_seen, polls) = poll_for_clear(session, kind, timeout).await;

    json!({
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
    })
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
    let input_selector = probe
        .get("input")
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

    if let Some(input_selector) = input_selector {
        match uc_browser::page::type_text(session, &input_selector, &reading.text).await {
            Ok(true) => {
                step["typed"] = json!(true);
                step["input_selector"] = json!(input_selector);
                // Click the form's submit button when it has one. Implicit
                // submission on Enter is unreliable: a form with more than one
                // field, or whose button is the only submitter, swallows it.
                // Fall back to Enter for a form with no button.
                match submit_selector(session).await {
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

/// Tag a usable submit control and return a selector for it.
///
/// A visible button wins over a hidden one, and a form's own submitter wins over
/// a stray `input[type=submit]` elsewhere on the page.
async fn submit_selector(session: &mut uc_browser::CdpSession) -> Option<String> {
    const SCRIPT: &str = r#"(() => {
      const candidates = Array.from(
        document.querySelectorAll('button[type=submit], button:not([type]), input[type=submit]')
      ).filter((el) => el.offsetParent !== null && !el.disabled);
      if (!candidates.length) return null;
      const button = candidates[0];
      button.setAttribute('data-uc-captcha-submit', '1');
      return 'button[data-uc-captcha-submit], input[data-uc-captcha-submit]';
    })()"#;
    session
        .evaluate(SCRIPT, false)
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
    let page_url = args
        .page_url
        .clone()
        .or_else(|| Some(session.target_url.clone()));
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
        let mut shadow_clicks: Vec<Value> = Vec::new();
        let mut clear = false;
        let mut clicked = false;
        // A managed challenge renders its Turnstile widget inside a closed shadow
        // root, where the page's DOM cannot see it. Reach the widget through CDP
        // geometry and click the checkbox before the in-browser solver runs: the
        // solver cannot find the widget, and its `isTrusted` override breaks the
        // verification the click starts.
        if detected.is_some() {
            for _ in 0..2 {
                match click_turnstile_via_cdp(&mut session).await {
                    Ok(info) => {
                        shadow_clicks.push(info);
                        clicked = true;
                    }
                    Err(error) => {
                        shadow_clicks.push(json!({"error": error}));
                        break;
                    }
                }
                let deadline = std::time::Instant::now()
                    + Duration::from_secs(args.settle_delay_secs.max(15));
                while std::time::Instant::now() < deadline {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    if detect_challenge(&mut session.cdp).await.is_none()
                        || token_present(&mut session.cdp, kind).await
                    {
                        clear = true;
                        break;
                    }
                }
                if clear {
                    break;
                }
            }
        }
        let outcome = if clear {
            SolveOutcome::Solved { attempts: 1 }
        } else if clicked {
            SolveOutcome::Failed { attempts: 1 }
        } else {
            solve_cloudflare_challenge(&mut session.cdp, &options).await
        };
        // `is_clear` counts `NotDetected` as clear, which is right for a
        // Cloudflare interstitial (no challenge left on the page) but wrong for
        // a reCAPTCHA or hCaptcha widget: the Cloudflare detector never looks
        // for those, so the answer would claim a solve that never happened.
        let widget = widget_present(&mut session.cdp, kind).await;
        let token = token_present(&mut session.cdp, kind).await;
        if !clear {
            clear = match outcome {
                SolveOutcome::NotDetected => !widget,
                _ => outcome.is_clear() || token,
            };
        }
        let mut step = json!({
            "path": "in_browser",
            "detected": detected.map(|kind| kind.label()),
            "outcome": if clear {
                "solved"
            } else {
                match outcome {
                    SolveOutcome::NotDetected => "not_detected",
                    SolveOutcome::Solved { .. } => "solved",
                    SolveOutcome::Failed { .. } => "failed",
                }
            },
            "attempts": match outcome {
                SolveOutcome::NotDetected => 0,
                SolveOutcome::Solved { attempts } | SolveOutcome::Failed { attempts } => attempts,
            },
            "widget_present": widget,
            "token_present": token,
            "shadow_clicks": shadow_clicks,
        });
        // A managed challenge has no widget to click: it clears when Cloudflare's
        // own scoring accepts the browser, and the largest input to that score is
        // the egress IP. Say so instead of leaving "failed" to read as a solver
        // bug the operator should keep retrying.
        if !clear && detected.is_some() && !widget && !clicked {
            step["hint"] = json!(
                "the interstitial persisted with no widget to click, which is a Cloudflare \
                 managed challenge: it clears on browser and egress reputation, not on a solve. \
                 Check the egress IP's ASN first (a datacenter range is scored as a bot), then \
                 retry with headless_mode=false and a residential proxy."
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
            Duration::from_secs(args.extension_timeout_secs.max(1)),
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
        }));
    }

    // Path 5: a provider API.
    let service = resolve_service(args.provider.as_deref());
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
    let resolved = solution.is_some();
    steps.push(json!({
        "path": "provider_api",
        "service": service_name(service),
        "task_type": task_type,
        "resolved": resolved,
    }));

    Ok(json!({
        "session_id": session_id,
        "challenge_type": challenge_type_name,
        "captcha_kind": kind.as_str(),
        "resolved": resolved,
        "resolved_by": if resolved { Some("provider_api") } else { None },
        "page_url": page_url,
        "task_type": task_type,
        "solution": solution,
        "steps": steps,
    }))
}

/// Provider name used by the dispatcher and its telemetry.
fn service_name(service: CaptchaService) -> &'static str {
    match service {
        CaptchaService::Capsolver => "capsolver",
        CaptchaService::Twocaptcha => "twocaptcha",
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
    }

    #[test]
    fn image_families_have_no_widget_to_probe() {
        assert!(widget_probe_script(CaptchaKind::ImageText).is_none());
        assert!(widget_probe_script(CaptchaKind::ImageGrid).is_none());
        assert!(widget_probe_script(CaptchaKind::Slider).is_none());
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
            host_of("https://aims.iith.ac.in/login?x=1"),
            Some("aims.iith.ac.in".to_string())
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
