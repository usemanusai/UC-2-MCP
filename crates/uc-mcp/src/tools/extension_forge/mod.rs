//! `mcp_uc_autonomous_captcha_extension_forge` — the
//! `autonomous-captcha-extension-forge` capability as an MCP tool.
//!
//! When a CAPTCHA family no catalogue record covers turns up, this tool
//! develops a complete Manifest V3 Chrome extension solver for it: the
//! manifest, the solver engine, the content script, the background service
//! worker, the popup, the icons and the README are generated from the family's
//! plan, written to disk, zipped with a pinned sha256, and described by a
//! registry record that is validated against the same rules the
//! uc-solver-registry CI enforces. The extension covers the token-click
//! families, image grids, text/numeric images, sliders, point/click-order
//! puzzles, rotation puzzles and audio challenges, and uses the operator's
//! BYOK vision provider for any recognition step; the key is never written by
//! the forge, only entered in the extension popup.

mod templates;

use std::collections::BTreeSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use uc_captcha::puzzle::{self, ALL_KINDS};
use uc_env::registry::{
    validate_index, RegistryExtension, RegistryIndex, RegistryKind, RegistrySource,
    REGISTRY_SCHEMA_VERSION,
};
use uc_env::solvers::{sha256_hex, solvers, SolverCapability, SolverSecretField};

use crate::error::{ToolResult, UcMcpError};
use crate::state::ServerState;

/// Name of the tool as registered on the MCP server.
pub const TOOL_NAME: &str = "mcp_uc_autonomous_captcha_extension_forge";

/// Provider presets: stable API base URLs and wire protocol. Model ids are
/// never baked in — the operator names the model their provider serves today.
const PROVIDERS: &[(&str, &str, &str)] = &[
    ("openai", "https://api.openai.com/v1", "openai"),
    ("openrouter", "https://openrouter.ai/api/v1", "openai"),
    ("groq", "https://api.groq.com/openai/v1", "openai"),
    ("together", "https://api.together.xyz/v1", "openai"),
    ("deepseek", "https://api.deepseek.com/v1", "openai"),
    ("xai", "https://api.x.ai/v1", "openai"),
    ("mistral", "https://api.mistral.ai/v1", "openai"),
    ("anthropic", "https://api.anthropic.com/v1", "anthropic"),
    (
        "gemini",
        "https://generativelanguage.googleapis.com/v1beta",
        "gemini",
    ),
];

/// Asset origins the challenge frames load from when the extension is scoped
/// to named hosts.
const CHALLENGE_ASSET_ORIGINS: &[&str] = &[
    "https://www.gstatic.com/*",
    "https://www.google.com/*",
    "https://*.hcaptcha.com/*",
    "https://challenges.cloudflare.com/*",
];

fn default_true() -> bool {
    true
}

/// Per-role CSS selector overrides for the forged extension.
#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct SelectorOverrides {
    /// Selectors for the token/response field the widget writes to.
    #[serde(default)]
    pub token_field: Option<Vec<String>>,
    /// Selectors for the widget container.
    #[serde(default)]
    pub widget: Option<Vec<String>>,
    /// Selectors for the checkbox/anchor that opens a challenge.
    #[serde(default)]
    pub checkbox: Option<Vec<String>>,
    /// Selectors for the image-grid tiles, in row-major DOM order.
    #[serde(default)]
    pub tile: Option<Vec<String>>,
    /// Selectors for the instruction/prompt element.
    #[serde(default)]
    pub prompt: Option<Vec<String>>,
    /// Selectors for the challenge image.
    #[serde(default)]
    pub image: Option<Vec<String>>,
    /// Selectors for the text answer input.
    #[serde(default)]
    pub input: Option<Vec<String>>,
    /// Selectors for the submit control.
    #[serde(default)]
    pub submit: Option<Vec<String>>,
    /// Selectors for the verify button of a multi-round widget.
    #[serde(default)]
    pub verify: Option<Vec<String>>,
    /// Selectors for the refresh control.
    #[serde(default)]
    pub refresh: Option<Vec<String>>,
    /// Selectors for the slider handle.
    #[serde(default)]
    pub slider_handle: Option<Vec<String>>,
    /// Selectors for the slider track or puzzle image.
    #[serde(default)]
    pub slider_track: Option<Vec<String>>,
    /// Selectors for the rotation handle.
    #[serde(default)]
    pub rotate_handle: Option<Vec<String>>,
    /// Selectors for the audio element of an audio challenge.
    #[serde(default)]
    pub audio: Option<Vec<String>>,
}

impl SelectorOverrides {
    fn entries(&self) -> Vec<(&'static str, Option<&Vec<String>>)> {
        vec![
            ("token_field", self.token_field.as_ref()),
            ("widget", self.widget.as_ref()),
            ("checkbox", self.checkbox.as_ref()),
            ("tile", self.tile.as_ref()),
            ("prompt", self.prompt.as_ref()),
            ("image", self.image.as_ref()),
            ("input", self.input.as_ref()),
            ("submit", self.submit.as_ref()),
            ("verify", self.verify.as_ref()),
            ("refresh", self.refresh.as_ref()),
            ("slider_handle", self.slider_handle.as_ref()),
            ("slider_track", self.slider_track.as_ref()),
            ("rotate_handle", self.rotate_handle.as_ref()),
            ("audio", self.audio.as_ref()),
        ]
    }
}

/// Arguments for `mcp_uc_autonomous_captcha_extension_forge`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ForgeCaptchaExtensionArgs {
    /// CAPTCHA family the extension must cover: a canonical uc-captcha puzzle
    /// kind or alias (recaptcha_v2, recaptcha_v3, hcaptcha, turnstile,
    /// image_grid, image_point, slider, rotate, image_text, numeric, math) or
    /// `auto` for the general extension that covers every routed family.
    pub captcha_kind: String,
    /// Kebab-case extension slug: directory name, record slug, zip name.
    pub slug: String,
    /// Display name; defaults to the slug in title case.
    #[serde(default)]
    pub name: Option<String>,
    /// Extension version (1-4 dot-separated integers, default `1.0.0`).
    #[serde(default)]
    pub version: Option<String>,
    /// One-line manifest description; defaults from the family.
    #[serde(default)]
    pub description: Option<String>,
    /// Host suffixes the extension runs on (`example.com`, bare suffixes only);
    /// empty means every host.
    #[serde(default)]
    pub host_patterns: Vec<String>,
    /// Rotation priority; defaults to the next free even slot after the
    /// built-in and installed catalogue records.
    #[serde(default)]
    pub priority: Option<u16>,
    /// Directory for the unpacked extension; defaults to
    /// `<profile_root>/forged-extensions/<slug>`.
    #[serde(default)]
    pub output_dir: Option<String>,
    /// Zip the extension under `dist/<slug>-<version>.zip` and pin its sha256
    /// in the result and the record notes (default true).
    #[serde(default = "default_true")]
    pub package: bool,
    /// Registry record secret fields (`byok_provider`, `byok_api_key`, ...);
    /// defaults to the BYOK fields for recognition families and none for
    /// click-only families.
    #[serde(default)]
    pub secret_fields: Vec<String>,
    /// Solve automatically when a challenge appears (default true).
    #[serde(default = "default_true")]
    pub auto_solve: bool,
    /// Maximum solve rounds/attempts (default 10).
    #[serde(default)]
    pub max_rounds: Option<u32>,
    /// Default vision provider preset baked into the popup settings.
    #[serde(default)]
    pub vision_provider: Option<String>,
    /// Default vision model id; empty means the operator sets it in the popup.
    #[serde(default)]
    pub vision_model: Option<String>,
    /// Default vision base URL; empty uses the provider preset.
    #[serde(default)]
    pub vision_base_url: Option<String>,
    /// CSS selector overrides by role, for a widget whose DOM differs from the
    /// family defaults.
    #[serde(default)]
    pub selectors: Option<SelectorOverrides>,
    /// Path of a uc-solver-registry `index.json` to merge the forged record
    /// into (validated before and after the merge).
    #[serde(default)]
    pub registry_index: Option<String>,
}

/// What the forge decided the extension must cover.
struct FamilyPlan {
    kind: &'static str,
    capabilities: Vec<String>,
    needs_vision: bool,
    summary: String,
    selectors: Map<String, Value>,
}

fn normalize_kind(raw: &str) -> String {
    raw.trim().to_ascii_lowercase().replace(['-', ' '], "_")
}

fn parse_family(raw: &str) -> ToolResult<&'static str> {
    let normalized = normalize_kind(raw);
    if normalized.is_empty() {
        return Err(UcMcpError::InvalidArgument(
            "captcha_kind is required (e.g. image_grid, recaptcha_v2, slider or auto)".into(),
        ));
    }
    let kind = puzzle::puzzle_kind(&normalized);
    if kind == puzzle::kind::AUTO {
        const AUTO_ALIASES: &[&str] = &["auto", "any", "anything", "unknown", "generic", "captcha"];
        if AUTO_ALIASES.contains(&normalized.as_str()) {
            return Ok(puzzle::kind::AUTO);
        }
        return Err(UcMcpError::InvalidArgument(format!(
            "unknown captcha_kind '{raw}'; supported kinds: image_text, math, numeric, image_grid, image_point, slider, rotate, recaptcha_v2, recaptcha_v3, hcaptcha, turnstile, auto"
        )));
    }
    if !ALL_KINDS.contains(&kind) {
        return Err(UcMcpError::InvalidArgument(format!(
            "unknown captcha_kind '{raw}'; the router does not know it"
        )));
    }
    match puzzle::required_capability(kind) {
        Some(_) => Ok(kind),
        None => Err(UcMcpError::Unsupported(format!(
            "uc-captcha's extension route does not plan a solver extension for '{kind}' (route plan: {}); supported kinds: image_text, math, numeric, image_grid, image_point, slider, rotate, recaptcha_v2, recaptcha_v3, hcaptcha, turnstile, auto",
            puzzle::route_plan(kind)
                .iter()
                .map(|route| route.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

fn capability_token(capability: &str) -> ToolResult<String> {
    match SolverCapability::parse(capability) {
        Some(parsed) => Ok(serde_json::to_value(parsed)
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
            .unwrap_or_else(|| capability.to_string())),
        None => Err(UcMcpError::InvalidArgument(format!(
            "unknown capability '{capability}'"
        ))),
    }
}

/// Default CSS selectors by role. The engine consults every list in order and
/// takes the first visible match, so a family-specific selector is placed
/// before the generic fallbacks.
fn default_selectors(kind: &str) -> Map<String, Value> {
    let mut selectors = Map::new();
    let token_field: Vec<&str> = match kind {
        puzzle::kind::RECAPTCHA_V2 | puzzle::kind::RECAPTCHA_V3 => vec![
            "textarea[name=\"g-recaptcha-response\"]",
            "#g-recaptcha-response",
            "textarea[name=\"h-captcha-response\"]",
            "input[name=\"cf-turnstile-response\"]",
        ],
        puzzle::kind::HCAPTCHA => vec![
            "textarea[name=\"h-captcha-response\"]",
            "#h-captcha-response",
            "textarea[name=\"g-recaptcha-response\"]",
            "input[name=\"cf-turnstile-response\"]",
        ],
        puzzle::kind::TURNSTILE => vec![
            "input[name=\"cf-turnstile-response\"]",
            "textarea[name=\"cf-turnstile-response\"]",
            "textarea[name=\"g-recaptcha-response\"]",
            "textarea[name=\"h-captcha-response\"]",
        ],
        _ => vec![
            "textarea[name=\"g-recaptcha-response\"]",
            "#g-recaptcha-response",
            "textarea[name=\"h-captcha-response\"]",
            "#h-captcha-response",
            "input[name=\"cf-turnstile-response\"]",
            "textarea[name=\"cf-turnstile-response\"]",
            "textarea[name*=\"captcha-response\"]",
            "input[name*=\"captcha-response\"]",
        ],
    };
    selectors.insert("token_field".into(), json!(token_field));

    let checkbox: Vec<&str> = match kind {
        puzzle::kind::RECAPTCHA_V2 | puzzle::kind::RECAPTCHA_V3 => vec![
            "#recaptcha-anchor",
            ".recaptcha-checkbox",
            "div[role=\"checkbox\"]",
        ],
        puzzle::kind::HCAPTCHA => vec!["#checkbox", "div[role=\"checkbox\"]", ".checkbox"],
        puzzle::kind::TURNSTILE => vec![
            "input[type=\"checkbox\"]",
            ".ctp-checkbox-label",
            "#challenge-stage",
        ],
        _ => vec![
            "#recaptcha-anchor",
            ".recaptcha-checkbox",
            "#checkbox",
            "div[role=\"checkbox\"]",
            "input[type=\"checkbox\"]",
        ],
    };
    selectors.insert("checkbox".into(), json!(checkbox));

    let tile: Vec<&str> = match kind {
        puzzle::kind::RECAPTCHA_V2 | puzzle::kind::RECAPTCHA_V3 => vec![
            "td.rc-imageselect-tile",
            "div.rc-imageselect-tile",
            "table.rc-imageselect-table td",
        ],
        puzzle::kind::HCAPTCHA => vec![
            ".task-image",
            "div[role=\"checkbox\"].task",
            ".challenge-image",
        ],
        _ => vec![
            "td.rc-imageselect-tile",
            "div.rc-imageselect-tile",
            "table.rc-imageselect-table td",
            ".task-image",
            "div[role=\"checkbox\"].task",
        ],
    };
    selectors.insert("tile".into(), json!(tile));

    let prompt: Vec<&str> = match kind {
        puzzle::kind::RECAPTCHA_V2 | puzzle::kind::RECAPTCHA_V3 => vec![
            ".rc-imageselect-desc-wrapper strong",
            ".rc-imageselect-desc-wrapper",
            ".rc-imageselect-desc",
            "h2.prompt-text",
        ],
        puzzle::kind::HCAPTCHA => vec!["h2.prompt-text", ".prompt-text", ".challenge-prompt"],
        _ => vec![
            ".rc-imageselect-desc-wrapper strong",
            ".rc-imageselect-desc",
            "h2.prompt-text",
            ".prompt-text",
            ".challenge-prompt",
        ],
    };
    selectors.insert("prompt".into(), json!(prompt));

    selectors.insert(
        "image".into(),
        json!([
            "img#captcha-img",
            "img.captcha-image",
            ".captcha img",
            "img[id*=\"captcha\" i]",
            "img[src*=\"captcha\" i]",
            "img[alt*=\"captcha\" i]",
            "canvas.captcha"
        ]),
    );
    selectors.insert(
        "input".into(),
        json!([
            "input[name=\"captcha\"]",
            "#captcha",
            "input[name=\"answer\"]",
            "input[name=\"captcha_code\"]",
            "input[id*=\"captcha\" i]",
            "input[placeholder*=\"captcha\" i]",
            "input[aria-label*=\"captcha\" i]"
        ]),
    );
    selectors.insert(
        "submit".into(),
        json!([
            "#recaptcha-verify-button",
            ".button-submit",
            "button[type=\"submit\"]",
            "input[type=\"submit\"]",
            "button[id*=\"verify\" i]",
            "button[class*=\"verify\" i]"
        ]),
    );
    selectors.insert(
        "verify".into(),
        json!([
            "#recaptcha-verify-button",
            ".button-submit",
            "button[id*=\"verify\" i]",
            "button[class*=\"verify\" i]",
            "button[type=\"submit\"]"
        ]),
    );
    selectors.insert(
        "refresh".into(),
        json!([
            "#recaptcha-reload-button",
            ".reload-button",
            "[class*=\"refresh\" i]"
        ]),
    );
    selectors.insert(
        "slider_handle".into(),
        json!([
            ".slider-handle",
            ".geetest_slider_button",
            ".nc_iconfont.btn_slide",
            "[class*=\"slider\"] [class*=\"handle\" i]",
            "[class*=\"slide\"] [class*=\"button\" i]"
        ]),
    );
    selectors.insert(
        "slider_track".into(),
        json!([
            ".slider-track",
            ".geetest_slider",
            "[class*=\"slider-track\" i]",
            "[class*=\"slide\"] [class*=\"track\" i]",
            "[class*=\"puzzle\"]"
        ]),
    );
    selectors.insert(
        "rotate_handle".into(),
        json!([
            ".rotate-handle",
            "[class*=\"rotate\"] [class*=\"handle\" i]",
            ".nc_iconfont.btn_slide"
        ]),
    );
    selectors.insert("audio".into(), json!(["audio", ".audio-captcha audio"]));
    selectors.insert(
        "widget".into(),
        json!([
            "iframe[src*=\"recaptcha\"]",
            "iframe[src*=\"hcaptcha\"]",
            "iframe[src*=\"challenges.cloudflare.com\"]",
            "[data-sitekey]",
            ".g-recaptcha",
            ".h-captcha",
            ".cf-turnstile",
            "[class*=\"captcha\"]",
            "[id*=\"captcha\" i]"
        ]),
    );
    selectors
}

fn plan_for(kind: &'static str) -> ToolResult<FamilyPlan> {
    let selectors = default_selectors(kind);
    let capability = puzzle::required_capability(kind).map(str::to_string);
    let mut capabilities = Vec::new();
    let (needs_vision, summary) = match kind {
        puzzle::kind::AUTO => {
            for token in [
                "image_text",
                "numeric_text",
                "image_grid",
                "slider",
                "recaptcha",
                "hcaptcha",
                "turnstile",
            ] {
                capabilities.push(capability_token(token)?);
            }
            (
                true,
                "a general-purpose solver covering text and numeric images, image grids, point/click-order puzzles, sliders, rotation puzzles and the reCAPTCHA/hCaptcha/Turnstile token widgets".to_string(),
            )
        }
        _ => {
            let token = capability.unwrap_or_default();
            capabilities.push(capability_token(&token)?);
            (
                kind != puzzle::kind::TURNSTILE,
                format!("a dedicated solver for `{kind}` ({token})"),
            )
        }
    };
    capabilities.push(capability_token("detection")?);
    Ok(FamilyPlan {
        kind,
        capabilities,
        needs_vision,
        summary,
        selectors,
    })
}

fn validate_slug(slug: &str) -> ToolResult<()> {
    let valid = !slug.is_empty()
        && slug.len() <= 64
        && slug
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_lowercase())
        && slug
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
        && !slug.ends_with('-')
        && !slug.contains("--");
    if valid {
        Ok(())
    } else {
        Err(UcMcpError::InvalidArgument(format!(
            "slug '{slug}' must be kebab-case: lowercase letters, digits and single hyphens, starting with a letter, at most 64 characters"
        )))
    }
}

fn validate_version(version: &str) -> ToolResult<()> {
    let parts: Vec<&str> = version.split('.').collect();
    let valid = (1..=4).contains(&parts.len())
        && parts.iter().all(|part| {
            !part.is_empty()
                && part.len() <= 5
                && part.chars().all(|ch| ch.is_ascii_digit())
                && part.parse::<u32>().is_ok_and(|value| value <= 65535)
        })
        && parts[0].parse::<u32>().is_ok_and(|major| major > 0);
    if valid {
        Ok(())
    } else {
        Err(UcMcpError::InvalidArgument(format!(
            "version '{version}' must be 1-4 dot-separated integers (0-65535) with a non-zero first part, as Chrome manifests require"
        )))
    }
}

fn validate_host_patterns(patterns: &[String]) -> ToolResult<()> {
    for pattern in patterns {
        let trimmed = pattern.trim();
        let valid = !trimmed.is_empty()
            && trimmed.len() <= 253
            && !trimmed.contains(':')
            && !trimmed.contains('/')
            && !trimmed.contains(' ')
            && !trimmed.starts_with('.')
            && !trimmed.ends_with('.')
            && trimmed
                .chars()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '.' || ch == '-');
        if !valid {
            return Err(UcMcpError::InvalidArgument(format!(
                "host pattern '{pattern}' must be a bare host suffix such as example.com (no scheme, port, path or wildcard)"
            )));
        }
    }
    Ok(())
}

fn title_from_slug(slug: &str) -> String {
    slug.split('-')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn provider_preset(provider: &str) -> Option<(&'static str, &'static str)> {
    PROVIDERS
        .iter()
        .find(|(key, _, _)| *key == provider)
        .map(|(_, base_url, protocol)| (*base_url, *protocol))
}

fn provider_origin(base_url: &str) -> Option<String> {
    let without_scheme = base_url.split_once("://")?.1;
    let host = without_scheme.split('/').next()?;
    if host.is_empty() {
        return None;
    }
    Some(format!("https://{host}/*"))
}

fn match_patterns(host_patterns: &[String]) -> Vec<String> {
    if host_patterns.is_empty() {
        return vec!["http://*/*".into(), "https://*/*".into()];
    }
    let mut patterns = Vec::new();
    for host in host_patterns {
        patterns.push(format!("*://{host}/*"));
        patterns.push(format!("*://*.{host}/*"));
    }
    patterns
}

fn host_permissions(host_patterns: &[String], base_url: &str) -> Vec<String> {
    if host_patterns.is_empty() {
        return vec!["<all_urls>".into()];
    }
    let mut origins: BTreeSet<String> = match_patterns(host_patterns).into_iter().collect();
    if let Some(origin) = provider_origin(base_url) {
        origins.insert(origin);
    }
    for origin in CHALLENGE_ASSET_ORIGINS {
        origins.insert((*origin).to_string());
    }
    origins.into_iter().collect()
}

fn next_priority(existing: &BTreeSet<u16>) -> u16 {
    let max = existing.iter().max().copied().unwrap_or(0);
    let mut candidate = ((max + 4) / 2) * 2;
    if candidate == 0 {
        candidate = 2;
    }
    while existing.contains(&candidate) {
        candidate += 2;
    }
    candidate
}

/// Apply selector overrides onto the family defaults, rejecting blank entries.
fn merge_selectors(
    mut base: Map<String, Value>,
    overrides: Option<&SelectorOverrides>,
) -> ToolResult<Map<String, Value>> {
    let Some(overrides) = overrides else {
        return Ok(base);
    };
    for (role, list) in overrides.entries() {
        let Some(list) = list else { continue };
        let cleaned: Vec<String> = list
            .iter()
            .map(|selector| selector.trim().to_string())
            .filter(|selector| !selector.is_empty())
            .collect();
        if cleaned.is_empty() {
            return Err(UcMcpError::InvalidArgument(format!(
                "selector override for '{role}' is empty"
            )));
        }
        base.insert(role.to_string(), json!(cleaned));
    }
    Ok(base)
}

fn manifest_document(
    name: &str,
    version: &str,
    description: &str,
    host_patterns: &[String],
    base_url: &str,
) -> Value {
    let matches = match_patterns(host_patterns);
    let description: String = description.chars().take(132).collect();
    json!({
        "manifest_version": 3,
        "name": name,
        "version": version,
        "description": description,
        "permissions": ["storage"],
        "host_permissions": host_permissions(host_patterns, base_url),
        "background": { "service_worker": "src/background.js" },
        "action": {
            "default_popup": "src/popup.html",
            "default_title": name
        },
        "icons": {
            "16": "icons/icon16.png",
            "48": "icons/icon48.png",
            "128": "icons/icon128.png"
        },
        "content_scripts": [{
            "matches": matches,
            "js": ["src/solver.js", "src/content.js"],
            "run_at": "document_idle",
            "all_frames": true
        }]
    })
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for byte in bytes {
        a = (a + u32::from(*byte)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + data.len());
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(kind);
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc_input[..4]);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
    out
}

/// A real RGBA PNG icon: dark rounded tile with an emerald frame and a 2x2
/// puzzle grid in the middle, so the extension has valid icons at every size.
fn icon_png(size: u32) -> Vec<u8> {
    let emerald = [16u8, 185, 129, 255];
    let slate = [51u8, 65, 85, 255];
    let dark = [15u8, 23, 42, 255];
    let light = [52u8, 211, 153, 255];
    let mut raw = Vec::with_capacity(((size * size * 4) + size) as usize);
    let border = (size as f32 / 12.0).max(1.0);
    let radius = size as f32 * 0.18;
    let cell = size as f32 * 0.18;
    let gap = size as f32 * 0.05;
    let origin = size as f32 * 0.5 - cell - gap / 2.0;
    for y in 0..size {
        raw.push(0);
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let inside_radius = |px: f32, py: f32, left: f32, top: f32, right: f32, bottom: f32| {
                if px < left || px > right || py < top || py > bottom {
                    return false;
                }
                let dx = (left + radius - px).max(px - (right - radius)).max(0.0);
                let dy = (top + radius - py).max(py - (bottom - radius)).max(0.0);
                dx * dx + dy * dy <= radius * radius
            };
            let inside_outer = inside_radius(fx, fy, 0.0, 0.0, size as f32, size as f32);
            if !inside_outer {
                raw.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let mut color = dark;
            let inside_frame = inside_radius(
                fx,
                fy,
                border,
                border,
                size as f32 - border,
                size as f32 - border,
            );
            if !inside_frame {
                color = emerald;
            } else {
                let gx = (fx - origin) / (cell + gap);
                let gy = (fy - origin) / (cell + gap);
                if gx >= 0.0 && gy >= 0.0 && gx < 2.0 && gy < 2.0 {
                    let cx = gx.floor();
                    let cy = gy.floor();
                    let local_x = fx - origin - cx * (cell + gap);
                    let local_y = fy - origin - cy * (cell + gap);
                    if local_x <= cell && local_y <= cell {
                        let filled = (cx as i32 + cy as i32) % 2 == 1;
                        color = if filled { emerald } else { slate };
                        if filled {
                            let check = (local_x / cell + local_y / cell) > 1.35;
                            if check {
                                color = light;
                            }
                        }
                    }
                }
            }
            raw.extend_from_slice(&color);
        }
    }
    let mut zlib = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65535).peekable();
    let mut has_chunks = false;
    while let Some(chunk) = chunks.next() {
        has_chunks = true;
        let last = chunks.peek().is_none();
        zlib.push(if last { 1 } else { 0 });
        let len = chunk.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(chunk);
    }
    if !has_chunks {
        zlib.extend_from_slice(&[1, 0, 0, 0xFF, 0xFF]);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::new();
    png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    png.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    png.extend_from_slice(&png_chunk(b"IDAT", &zlib));
    png.extend_from_slice(&png_chunk(b"IEND", &[]));
    png
}

fn fill_template(template: &str, replacements: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (key, value) in replacements {
        out = out.replace(key, value);
    }
    out
}

fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn extension_readme(
    name: &str,
    slug: &str,
    version: &str,
    plan: &FamilyPlan,
    host_patterns: &[String],
) -> String {
    let scope = if host_patterns.is_empty() {
        "every host (`<all_urls>`)".to_string()
    } else {
        host_patterns
            .iter()
            .map(|host| format!("`{host}`"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let capabilities = plan.capabilities.join(", ");
    let vision = if plan.needs_vision {
        "Recognition steps call the BYOK vision provider configured in the popup (provider preset, base URL, model, API key). The key is stored in `chrome.storage.local` only and is never written by the forge."
    } else {
        "The token widget needs only a click; no provider key is required."
    };
    format!(
        r#"# {name}

Manifest V3 Chrome extension solver forged for the `{kind}` CAPTCHA family.

- Slug: `{slug}`
- Version: `{version}`
- Family: `{kind}` — {summary}
- Capabilities: `{capabilities}`
- Host scope: {scope}

## Layout

```
manifest.json          Manifest V3 manifest
src/solver.js          shared solver engine (detect, click, grid, text, slider, points, rotate, audio)
src/content.js         content script (every frame): detects the challenge and drives the engine
src/background.js      service worker: settings, BYOK vision/transcription bridge, solve statistics
src/popup.html|css|js  operator popup: enable, auto-solve, provider, model, API key, Solve now / Detect
icons/icon{{16,48,128}}.png
README.md              this file
```

## How it solves

1. `src/solver.js` loads in every frame (`all_frames: true`). Each frame detects what
   it can see locally: the token field, image-grid tiles, the prompt, the checkbox or
   anchor, the text input and image, the slider or rotate handle, the audio element.
2. The checkbox/anchor frame clicks the widget; the challenge frame that appears
   reads the tiles (or image, track, audio) and asks the operator's vision provider
   for the answer, clicking the tiles or typing the reading with human-paced pointer
   and keyboard events, then verifies and waits for the token.
3. `src/background.js` holds the settings and solve statistics and performs the
   provider HTTP calls (OpenAI-compatible chat/completions and audio/transcriptions,
   Anthropic messages, Gemini generateContent), so page CSP and CORS never block a
   recognition request.
4. The popup shows attempts/solved/failed counters, edits the provider settings and
   can run Solve now / Detect on the active tab.

{vision}

## Load it

In Chrome: `chrome://extensions` → Developer mode → Load unpacked → this folder.
In UC-2-MCP: pass the folder in `mcp_uc_browser_launch`'s `extension_dirs`, or
register it in the solver registry (`record.json` next to this README) and let
`mcp_uc_seed_session` install it.

## Register it

`record.json` is a uc-solver-registry schema-v1 record validated with the same
rules as the registry CI. Copy it to `registry/extensions/{slug}.json` in
usemanusai/uc-solver-registry, run `npm run build`, and open the pull request;
`mcp_uc_list_solvers` then reports the extension as a catalogue record.

## Selectors

The family defaults live in the injected `FORGE_DEFAULTS.selectors`. Override any
role (token_field, checkbox, tile, prompt, image, input, submit, verify, refresh,
slider_handle, slider_track, rotate_handle, audio, widget) by forging again with
`selectors` or by editing `src/background.js`.
"#,
        name = name,
        slug = slug,
        version = version,
        kind = plan.kind,
        summary = plan.summary,
        capabilities = capabilities,
        scope = scope,
        vision = vision,
    )
}

fn write_tree(dir: &Path, files: &[(String, Vec<u8>)]) -> ToolResult<()> {
    for (relative, bytes) in files {
        let path = dir.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| UcMcpError::IoAt {
                path: parent.display().to_string(),
                source: error,
            })?;
        }
        std::fs::write(&path, bytes).map_err(|error| UcMcpError::IoAt {
            path: path.display().to_string(),
            source: error,
        })?;
    }
    Ok(())
}

fn zip_extension(
    extension_dir: &Path,
    archive: &Path,
    entries: &[(String, Vec<u8>)],
) -> ToolResult<()> {
    if let Some(parent) = archive.parent() {
        std::fs::create_dir_all(parent).map_err(|error| UcMcpError::IoAt {
            path: parent.display().to_string(),
            source: error,
        })?;
    }
    let file = std::fs::File::create(archive).map_err(|error| UcMcpError::IoAt {
        path: archive.display().to_string(),
        source: error,
    })?;
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (relative, bytes) in entries {
        writer
            .start_file(relative.clone(), options)
            .map_err(|error| UcMcpError::Unsupported(format!("zip entry {relative}: {error}")))?;
        writer.write_all(bytes).map_err(|error| UcMcpError::IoAt {
            path: archive.display().to_string(),
            source: error,
        })?;
    }
    writer
        .finish()
        .map_err(|error| UcMcpError::Unsupported(format!("zip finish: {error}")))?;
    let _ = extension_dir;
    Ok(())
}

/// Develop a complete Chrome extension solver for an uncovered CAPTCHA family.
pub async fn forge_captcha_extension(
    state: &ServerState,
    args: ForgeCaptchaExtensionArgs,
) -> ToolResult<Value> {
    let slug = args.slug.trim().to_string();
    validate_slug(&slug)?;
    if solvers().iter().any(|solver| solver.slug == slug) {
        return Err(UcMcpError::InvalidArgument(format!(
            "slug '{slug}' is already a built-in catalogue record; pick a new slug for the forged extension"
        )));
    }
    let kind = parse_family(&args.captcha_kind)?;
    let mut plan = plan_for(kind)?;
    plan.selectors = merge_selectors(plan.selectors, args.selectors.as_ref())?;

    let version = args.version.clone().unwrap_or_else(|| "1.0.0".to_string());
    validate_version(&version)?;
    validate_host_patterns(&args.host_patterns)?;
    let name = args
        .name
        .clone()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| format!("{} Solver", title_from_slug(&slug)));
    let description = args
        .description
        .clone()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| format!("UC-2 forged solver ({}) — {}", plan.kind, plan.summary));

    let provider = args
        .vision_provider
        .clone()
        .unwrap_or_else(|| "openai".to_string())
        .trim()
        .to_ascii_lowercase();
    let preset = provider_preset(&provider);
    let base_url = args
        .vision_base_url
        .clone()
        .or_else(|| preset.map(|(url, _)| url.to_string()))
        .unwrap_or_default();
    let model = args.vision_model.clone().unwrap_or_default();
    let max_rounds = args.max_rounds.unwrap_or(10).clamp(1, 50);
    let secret_fields: Vec<String> = if args.secret_fields.is_empty() {
        if plan.needs_vision {
            vec![
                "byok_provider".to_string(),
                "byok_api_key".to_string(),
                "byok_model".to_string(),
            ]
        } else {
            Vec::new()
        }
    } else {
        args.secret_fields.clone()
    };
    for field in &secret_fields {
        if SolverSecretField::parse(field).is_none() {
            return Err(UcMcpError::InvalidArgument(format!(
                "unknown secret field '{field}'; known fields: gemini_api_key, cloud_vision_api_key, custom_model, byok_provider, byok_api_key, byok_model, byok_base_url"
            )));
        }
    }

    let mut used_priorities: BTreeSet<u16> =
        solvers().iter().map(|solver| solver.priority).collect();
    for solver in uc_env::registry::catalogue() {
        used_priorities.insert(solver.priority);
    }
    let mut registry_index: Option<(String, RegistryIndex)> = None;
    if let Some(index_path) = args.registry_index.clone() {
        let index = uc_env::registry::load(&index_path).map_err(|error| {
            UcMcpError::InvalidArgument(format!("registry index {index_path}: {error}"))
        })?;
        for record in &index.extensions {
            used_priorities.insert(record.priority);
            if record.slug == slug {
                return Err(UcMcpError::InvalidArgument(format!(
                    "slug '{slug}' is already in the registry index {index_path}"
                )));
            }
        }
        registry_index = Some((index_path, index));
    }
    let priority = match args.priority {
        Some(priority) => {
            if used_priorities.contains(&priority) {
                return Err(UcMcpError::InvalidArgument(format!(
                    "priority {priority} is already used by another catalogue record; rotation order must be unambiguous"
                )));
            }
            priority
        }
        None => next_priority(&used_priorities),
    };

    let extension_dir = match args.output_dir.clone() {
        Some(dir) => PathBuf::from(dir),
        None => state
            .config
            .profile_root
            .join("forged-extensions")
            .join(&slug),
    };
    if extension_dir.exists() {
        let is_empty = std::fs::read_dir(&extension_dir)
            .map(|mut entries| entries.next().is_none())
            .unwrap_or(false);
        let ours = extension_dir.join("forge.json").is_file();
        if !is_empty && !ours {
            return Err(UcMcpError::InvalidArgument(format!(
                "output directory {} already exists and was not created by the forge; choose an empty directory",
                extension_dir.display()
            )));
        }
    }
    std::fs::create_dir_all(&extension_dir).map_err(|error| UcMcpError::IoAt {
        path: extension_dir.display().to_string(),
        source: error,
    })?;

    let manifest = manifest_document(
        &name,
        &version,
        &description,
        &args.host_patterns,
        &base_url,
    );
    let defaults = json!({
        "slug": slug,
        "name": name,
        "version": version,
        "family": plan.kind,
        "capabilities": plan.capabilities,
        "enabled": true,
        "autoSolve": args.auto_solve,
        "maxRounds": max_rounds,
        "provider": provider,
        "baseUrl": base_url,
        "model": model,
        "apiKey": "",
        "audioModel": "",
        "selectors": Value::Object(plan.selectors.clone()),
    });
    let background =
        templates::BACKGROUND_JS.replace("{{DEFAULTS}}", &serde_json::to_string_pretty(&defaults)?);
    let popup_html = fill_template(
        templates::POPUP_HTML,
        &[
            ("{{TITLE}}", &html_escape(&name)),
            ("{{SUBTITLE}}", &html_escape("UC-2 forged solver")),
            ("{{FAMILY}}", &html_escape(plan.kind)),
            ("{{VERSION}}", &html_escape(&version)),
        ],
    );
    let readme = extension_readme(&name, &slug, &version, &plan, &args.host_patterns);
    let manifest_bytes = format!("{}\n", serde_json::to_string_pretty(&manifest)?).into_bytes();

    let mut files: Vec<(String, Vec<u8>)> = vec![
        ("manifest.json".into(), manifest_bytes),
        (
            "src/solver.js".into(),
            templates::SOLVER_JS.as_bytes().to_vec(),
        ),
        (
            "src/content.js".into(),
            templates::CONTENT_JS.as_bytes().to_vec(),
        ),
        ("src/background.js".into(), background.into_bytes()),
        ("src/popup.html".into(), popup_html.into_bytes()),
        (
            "src/popup.css".into(),
            templates::POPUP_CSS.as_bytes().to_vec(),
        ),
        (
            "src/popup.js".into(),
            templates::POPUP_JS.as_bytes().to_vec(),
        ),
        ("icons/icon16.png".into(), icon_png(16)),
        ("icons/icon48.png".into(), icon_png(48)),
        ("icons/icon128.png".into(), icon_png(128)),
        ("README.md".into(), readme.into_bytes()),
    ];

    let generated_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let forge_marker = json!({
        "tool": TOOL_NAME,
        "slug": slug,
        "family": plan.kind,
        "version": version,
        "generated_at": generated_at,
        "files": files.iter().map(|(relative, _)| relative.clone()).collect::<Vec<_>>(),
    });
    files.push((
        "forge.json".into(),
        format!("{}\n", serde_json::to_string_pretty(&forge_marker)?).into_bytes(),
    ));

    write_tree(&extension_dir, &files)?;

    let mut package_info = Value::Null;
    let mut package_note = String::new();
    if args.package {
        let archive_relative = format!("dist/{slug}-{version}.zip");
        let archive_path = extension_dir.join(&archive_relative);
        let packaged: Vec<(String, Vec<u8>)> = files
            .iter()
            .filter(|(relative, _)| {
                relative != "forge.json"
                    && relative != "record.json"
                    && !relative.starts_with("dist/")
            })
            .cloned()
            .collect();
        zip_extension(&extension_dir, &archive_path, &packaged)?;
        let bytes = std::fs::read(&archive_path).map_err(|error| UcMcpError::IoAt {
            path: archive_path.display().to_string(),
            source: error,
        })?;
        let digest = sha256_hex(&bytes);
        package_note = format!(
            " Archive {archive_relative} ({size} bytes) sha256 {digest}.",
            size = bytes.len()
        );
        package_info = json!({
            "path": archive_path.display().to_string(),
            "relative_path": archive_relative,
            "format": "zip",
            "sha256": digest,
            "size_bytes": bytes.len(),
        });
    }

    let record = RegistryExtension {
        slug: slug.clone(),
        name: name.clone(),
        version: version.clone(),
        kind: RegistryKind::Solver,
        source: RegistrySource::Local {
            path: extension_dir.display().to_string(),
        },
        capabilities: plan.capabilities.clone(),
        priority,
        host_patterns: args.host_patterns.clone(),
        secret_fields: secret_fields.clone(),
        bundle_patches: Vec::new(),
        notes: format!(
            "Forged by {TOOL_NAME} for the `{}` family: {}.{package_note}",
            plan.kind, plan.summary
        ),
        maintainer: Some("usemanusai".to_string()),
        min_uc_version: Some("2.0.0".to_string()),
    };
    let validation_index = RegistryIndex {
        schema_version: REGISTRY_SCHEMA_VERSION,
        generated_at: generated_at.clone(),
        count: 1,
        extensions: vec![record.clone()],
    };
    validate_index(&validation_index).map_err(|error| {
        UcMcpError::Unsupported(format!(
            "generated record failed registry validation: {error}"
        ))
    })?;

    let record_json = format!("{}\n", serde_json::to_string_pretty(&record)?);
    std::fs::write(extension_dir.join("record.json"), record_json.as_bytes()).map_err(|error| {
        UcMcpError::IoAt {
            path: extension_dir.join("record.json").display().to_string(),
            source: error,
        }
    })?;

    let mut registry_note = Value::Null;
    if let Some((index_path, mut index)) = registry_index {
        index.extensions.push(record.clone());
        index.count = index.extensions.len();
        index.generated_at = generated_at.clone();
        validate_index(&index).map_err(|error| {
            UcMcpError::Unsupported(format!(
                "merged registry index {index_path} failed validation: {error}"
            ))
        })?;
        let merged = format!("{}\n", serde_json::to_string_pretty(&index)?);
        std::fs::write(&index_path, merged.as_bytes()).map_err(|error| UcMcpError::IoAt {
            path: index_path.clone(),
            source: error,
        })?;
        registry_note = json!({
            "index": index_path,
            "count": index.count,
            "merged": true,
        });
    }

    let mut file_list: Vec<String> = files.iter().map(|(relative, _)| relative.clone()).collect();
    file_list.push("record.json".into());
    if args.package {
        file_list.push(format!("dist/{slug}-{version}.zip"));
    }

    Ok(json!({
        "forged": true,
        "slug": slug,
        "name": name,
        "version": version,
        "captcha_kind": plan.kind,
        "capabilities": plan.capabilities,
        "priority": priority,
        "host_patterns": args.host_patterns,
        "secret_fields": secret_fields,
        "needs_vision": plan.needs_vision,
        "extension_dir": extension_dir.display().to_string(),
        "files": file_list,
        "manifest": manifest,
        "package": package_info,
        "record": record,
        "record_path": extension_dir.join("record.json").display().to_string(),
        "registry": registry_note,
        "validation": { "ok": true, "problems": [] },
        "next_steps": [
            format!("Load {} in Chrome (chrome://extensions -> Load unpacked) or pass it in mcp_uc_browser_launch's extension_dirs.", extension_dir.display()),
            "Open the extension popup and set the provider model and API key when the family needs recognition (the key stays in chrome.storage.local).",
            format!("Register record.json as registry/extensions/{slug}.json in usemanusai/uc-solver-registry, run `npm run build`, and open the pull request; mcp_uc_list_solvers then exposes the record."),
            format!("Or forge with registry_index set to a local registry index.json to merge the record immediately (priority {priority}).")
        ]
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn state_in(dir: &Path) -> std::sync::Arc<ServerState> {
        ServerState::new(crate::config::ServerConfig {
            settings_path: None,
            egress_proxy: None,
            telemetry_db: dir.join("telemetry.sqlite"),
            profile_root: dir.join("profiles"),
            chrome_binary: None,
            max_sessions: 2,
            tool_timeout: std::time::Duration::from_secs(30),
        })
        .await
        .expect("state")
    }

    fn args(kind: &str, slug: &str, output: &Path) -> ForgeCaptchaExtensionArgs {
        ForgeCaptchaExtensionArgs {
            captcha_kind: kind.to_string(),
            slug: slug.to_string(),
            name: None,
            version: None,
            description: None,
            host_patterns: Vec::new(),
            priority: None,
            output_dir: Some(output.display().to_string()),
            package: true,
            secret_fields: Vec::new(),
            auto_solve: true,
            max_rounds: None,
            vision_provider: None,
            vision_model: None,
            vision_base_url: None,
            selectors: None,
            registry_index: None,
        }
    }

    #[test]
    fn icon_png_is_a_real_png() {
        let png = icon_png(48);
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        assert_eq!(&png[12..16], b"IHDR");
        let width = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
        let height = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
        assert_eq!((width, height), (48, 48));
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
    }

    #[tokio::test]
    async fn forging_an_image_grid_extension_writes_a_complete_valid_tree() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path()).await;
        let output = dir.path().join("ext");
        let result = forge_captcha_extension(&state, args("image_grid", "acme-grid", &output))
            .await
            .expect("forge");
        assert_eq!(result["forged"], true);
        assert_eq!(result["captcha_kind"], "image_grid");
        assert_eq!(result["capabilities"], json!(["image_grid", "detection"]));
        assert_eq!(
            result["secret_fields"],
            json!(["byok_provider", "byok_api_key", "byok_model"])
        );

        for relative in [
            "manifest.json",
            "src/solver.js",
            "src/content.js",
            "src/background.js",
            "src/popup.html",
            "src/popup.css",
            "src/popup.js",
            "icons/icon16.png",
            "icons/icon48.png",
            "icons/icon128.png",
            "README.md",
            "forge.json",
            "record.json",
        ] {
            assert!(output.join(relative).is_file(), "missing {relative}");
        }
        let manifest: Value =
            serde_json::from_str(&std::fs::read_to_string(output.join("manifest.json")).unwrap())
                .unwrap();
        assert_eq!(manifest["manifest_version"], 3);
        assert_eq!(
            manifest["background"]["service_worker"],
            "src/background.js"
        );
        assert_eq!(manifest["content_scripts"][0]["all_frames"], true);
        assert_eq!(
            manifest["content_scripts"][0]["js"],
            json!(["src/solver.js", "src/content.js"])
        );
        assert_eq!(manifest["host_permissions"], json!(["<all_urls>"]));
        assert_eq!(manifest["icons"]["128"], "icons/icon128.png");

        let background = std::fs::read_to_string(output.join("src/background.js")).unwrap();
        assert!(background.contains("\"family\": \"image_grid\""));
        assert!(background.contains("\"tiles\"") || background.contains("tile"));
        assert!(!background.contains("{{DEFAULTS}}"));

        let zip_path = output.join("dist/acme-grid-1.0.0.zip");
        assert!(zip_path.is_file(), "zip missing");
        let package = &result["package"];
        assert_eq!(package["format"], "zip");
        let bytes = std::fs::read(&zip_path).unwrap();
        assert_eq!(package["sha256"], sha256_hex(&bytes));
        assert_eq!(package["size_bytes"], bytes.len());
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
        assert!(archive.by_name("manifest.json").is_ok());
        assert!(archive.by_name("src/solver.js").is_ok());
        assert!(
            archive.by_name("record.json").is_err(),
            "record must not be packaged"
        );
        assert!(
            archive.by_name("forge.json").is_err(),
            "forge marker must not be packaged"
        );

        let record: RegistryExtension =
            serde_json::from_str(&result["record"].to_string()).unwrap();
        let index = RegistryIndex {
            schema_version: REGISTRY_SCHEMA_VERSION,
            generated_at: "2027-01-01T00:00:00Z".into(),
            count: 1,
            extensions: vec![record.clone()],
        };
        validate_index(&index).expect("record validates");
        assert_eq!(record.kind, RegistryKind::Solver);
        assert_eq!(
            record.priority, 44,
            "first free slot after the built-in catalogue"
        );
    }

    #[tokio::test]
    async fn a_turnstile_extension_needs_no_vision_provider() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path()).await;
        let output = dir.path().join("ext");
        let result = forge_captcha_extension(&state, args("turnstile", "acme-turnstile", &output))
            .await
            .expect("forge");
        assert_eq!(result["captcha_kind"], "turnstile");
        assert_eq!(result["capabilities"], json!(["turnstile", "detection"]));
        assert_eq!(result["secret_fields"], json!([]));
        assert_eq!(result["needs_vision"], false);
    }

    #[tokio::test]
    async fn the_auto_extension_claims_every_routed_family() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path()).await;
        let output = dir.path().join("ext");
        let result = forge_captcha_extension(&state, args("auto", "acme-universal", &output))
            .await
            .expect("forge");
        assert_eq!(result["captcha_kind"], "auto");
        let capabilities = result["capabilities"].as_array().unwrap();
        for expected in [
            "image_text",
            "numeric_text",
            "image_grid",
            "slider",
            "recaptcha",
            "hcaptcha",
            "turnstile",
            "detection",
        ] {
            assert!(
                capabilities.iter().any(|value| value == expected),
                "missing {expected}"
            );
        }
        let record: RegistryExtension = serde_json::from_value(result["record"].clone()).unwrap();
        let index = RegistryIndex {
            schema_version: REGISTRY_SCHEMA_VERSION,
            generated_at: "2027-01-01T00:00:00Z".into(),
            count: 1,
            extensions: vec![record],
        };
        validate_index(&index).expect("auto record validates");
    }

    #[tokio::test]
    async fn host_patterns_scope_the_manifest_and_record() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path()).await;
        let output = dir.path().join("ext");
        let mut request = args("recaptcha_v2", "acme-recaptcha", &output);
        request.host_patterns = vec!["example.com".into()];
        let result = forge_captcha_extension(&state, request)
            .await
            .expect("forge");
        let manifest = &result["manifest"];
        assert_eq!(
            manifest["content_scripts"][0]["matches"],
            json!(["*://example.com/*", "*://*.example.com/*"])
        );
        let permissions = manifest["host_permissions"].as_array().unwrap();
        assert!(permissions.iter().any(|value| value == "*://example.com/*"));
        assert!(permissions
            .iter()
            .any(|value| value == "https://api.openai.com/*"));
        assert!(permissions
            .iter()
            .any(|value| value == "https://www.gstatic.com/*"));
        assert_eq!(result["record"]["host_patterns"], json!(["example.com"]));
    }

    #[tokio::test]
    async fn selector_overrides_replace_the_family_default() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path()).await;
        let output = dir.path().join("ext");
        let mut request = args("image_text", "acme-text", &output);
        request.selectors = Some(SelectorOverrides {
            input: Some(vec!["#my-answer".into()]),
            ..Default::default()
        });
        forge_captcha_extension(&state, request)
            .await
            .expect("forge");
        let background = std::fs::read_to_string(output.join("src/background.js")).unwrap();
        assert!(background.contains("#my-answer"));
    }

    #[tokio::test]
    async fn invalid_arguments_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path()).await;
        let output = dir.path().join("ext");
        for (kind, slug) in [
            ("banana", "ok-slug"),
            ("audio", "ok-slug"),
            ("image_grid", "Bad_Slug"),
            ("image_grid", "raptor-recaptcha"),
        ] {
            let outcome = forge_captcha_extension(&state, args(kind, slug, &output)).await;
            assert!(outcome.is_err(), "{kind}/{slug} should be rejected");
        }
        let mut bad_host = args("image_grid", "ok-slug", &output);
        bad_host.host_patterns = vec!["https://example.com/path".into()];
        assert!(forge_captcha_extension(&state, bad_host).await.is_err());
        let mut bad_priority = args("image_grid", "ok-slug", &output);
        bad_priority.priority = Some(10);
        assert!(forge_captcha_extension(&state, bad_priority).await.is_err());
    }

    #[tokio::test]
    async fn the_record_merges_into_a_registry_index_and_validates() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path()).await;
        let output = dir.path().join("ext");
        let index_path = dir.path().join("index.json");
        let seed = RegistryIndex {
            schema_version: REGISTRY_SCHEMA_VERSION,
            generated_at: "2027-01-01T00:00:00Z".into(),
            count: 1,
            extensions: vec![RegistryExtension {
                slug: "seed".into(),
                name: "Seed".into(),
                version: "1.0.0".into(),
                kind: RegistryKind::Solver,
                source: RegistrySource::Local {
                    path: "/opt/seed".into(),
                },
                capabilities: vec!["detection".into()],
                priority: 50,
                host_patterns: Vec::new(),
                secret_fields: Vec::new(),
                bundle_patches: Vec::new(),
                notes: "seed".into(),
                maintainer: None,
                min_uc_version: None,
            }],
        };
        std::fs::write(&index_path, serde_json::to_string_pretty(&seed).unwrap()).unwrap();
        let mut request = args("slider", "acme-slider", &output);
        request.registry_index = Some(index_path.display().to_string());
        let result = forge_captcha_extension(&state, request)
            .await
            .expect("forge");
        assert_eq!(result["registry"]["merged"], true);
        assert_eq!(result["registry"]["count"], 2);
        let merged: RegistryIndex =
            serde_json::from_str(&std::fs::read_to_string(&index_path).unwrap()).unwrap();
        assert_eq!(merged.count, 2);
        assert_eq!(merged.extensions[1].slug, "acme-slider");
        assert_eq!(
            merged.extensions[1].priority, 54,
            "after the seed priority 50"
        );
        validate_index(&merged).expect("merged index validates");
    }

    #[tokio::test]
    async fn a_foreign_output_directory_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path()).await;
        let output = dir.path().join("ext");
        std::fs::create_dir_all(&output).unwrap();
        std::fs::write(output.join("precious.txt"), "keep me").unwrap();
        let outcome =
            forge_captcha_extension(&state, args("image_grid", "acme-grid", &output)).await;
        assert!(outcome.is_err());
        assert_eq!(
            std::fs::read_to_string(output.join("precious.txt")).unwrap(),
            "keep me"
        );
    }

    #[tokio::test]
    async fn re_forging_the_same_directory_is_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path()).await;
        let output = dir.path().join("ext");
        forge_captcha_extension(&state, args("image_grid", "acme-grid", &output))
            .await
            .expect("first forge");
        let mut second = args("image_text", "acme-grid", &output);
        second.version = Some("1.1.0".into());
        let result = forge_captcha_extension(&state, second)
            .await
            .expect("second forge");
        assert_eq!(result["captcha_kind"], "text_image");
        assert!(output.join("dist/acme-grid-1.1.0.zip").is_file());
    }
}
