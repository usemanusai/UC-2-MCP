//! Forge workspace: session state, path layout and argument validation.
//!
//! One forge session exists per `(slug)` under the configured forge root:
//!
//! ```text
//! <forge_root>/<slug>/
//!   session.json            the session: family, metadata, counters, state
//!   evidence/               live REA capture (page evidence, HAR/API/OpenAPI, screenshots)
//!   ocr/readings.jsonl      local OCR judge readings (one JSON record per image)
//!   knowledge/samples.jsonl RL corpus samples
//!   knowledge/visuals.json  visual-signature clusters
//!   knowledge/policies.json policy candidates, status and replay metrics
//!   knowledge/replay.json   offline replay evaluation results
//!   trials.jsonl            live canary trial ledger
//!   extension/              the extension the discovering AI writes
//!   dist/<slug>-<version>.zip
//!   record.json             uc-solver-registry record written at registration
//!   registration.json       registration and rollback history
//! ```

use std::path::{Path, PathBuf};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use uc_captcha::puzzle::{self, kind};

use crate::error::{ToolResult, UcMcpError};

/// Session file name inside the workspace.
pub const SESSION_FILE: &str = "session.json";
/// Evidence directory.
pub const EVIDENCE_DIR: &str = "evidence";
/// Screenshots directory inside the evidence directory.
pub const SCREENSHOTS_DIR: &str = "screenshots";
/// Network artifacts directory inside the evidence directory.
pub const NETWORK_DIR: &str = "network";
/// OCR directory.
pub const OCR_DIR: &str = "ocr";
/// OCR readings file.
pub const READINGS_FILE: &str = "readings.jsonl";
/// Knowledge directory.
pub const KNOWLEDGE_DIR: &str = "knowledge";
/// Samples file.
pub const SAMPLES_FILE: &str = "samples.jsonl";
/// Visual map file.
pub const VISUALS_FILE: &str = "visuals.json";
/// Policies file.
pub const POLICIES_FILE: &str = "policies.json";
/// Replay results file.
pub const REPLAY_FILE: &str = "replay.json";
/// Trial ledger file.
pub const TRIALS_FILE: &str = "trials.jsonl";
/// Extension directory the discovering AI writes.
pub const EXTENSION_DIR: &str = "extension";
/// Packaged archives directory.
pub const DIST_DIR: &str = "dist";
/// Registry record file.
pub const RECORD_FILE: &str = "record.json";
/// Registration history file.
pub const REGISTRATION_FILE: &str = "registration.json";
/// Session schema version.
pub const SESSION_SCHEMA_VERSION: u32 = 1;

/// The CAPTCHA family a forge session is bound to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FamilySpec {
    /// The raw `captcha_kind` the caller gave.
    pub source: String,
    /// The family key stored on the session: a canonical uc-captcha kind when
    /// the name maps to one, otherwise the normalized new-family name.
    pub family: String,
    /// The canonical uc-captcha kind, when the family is a known one.
    pub canonical_kind: Option<String>,
    /// The solver capability a catalogue record must claim for this family,
    /// when the known kind maps to one.
    pub required_capability: Option<String>,
    /// Whether the family is one of the known uc-captcha kinds.
    pub known: bool,
}

/// Resolve a caller-supplied `captcha_kind` into a family specification.
///
/// Known uc-captcha kinds and aliases map to their canonical kind. Anything
/// else is a new, never-seen-before family: it is accepted verbatim (lower
/// cased, spaces and dashes folded to underscores) so the forge stays
/// future-proof for CAPTCHAs no catalogue record names yet.
pub fn resolve_family(raw: &str) -> ToolResult<FamilySpec> {
    let source = raw.trim().to_string();
    if source.is_empty() {
        return Err(UcMcpError::InvalidArgument(
            "captcha_kind is required: a uc-captcha kind such as image_grid, image_text, slider, recaptcha_v2, hcaptcha or turnstile, `auto`, or the name of a new family".to_string(),
        ));
    }
    let key = source
        .to_ascii_lowercase()
        .replace([' ', '-', '/', '.'], "_");
    if key.len() > 64 {
        return Err(UcMcpError::InvalidArgument(format!(
            "captcha_kind '{source}' is {} characters; keep the family name to 64 or fewer",
            key.len()
        )));
    }
    let canonical = puzzle::puzzle_kind(&key);
    let is_auto = key == kind::AUTO;
    if canonical == kind::AUTO && !is_auto {
        let new_family = Regex::new(r"^[a-z0-9_]+$").expect("static regex");
        if !new_family.is_match(&key) || key.len() < 2 {
            return Err(UcMcpError::InvalidArgument(format!(
                "new family name '{source}' must contain letters, digits or underscores (2-64 characters)"
            )));
        }
        return Ok(FamilySpec {
            source,
            family: key,
            canonical_kind: None,
            required_capability: None,
            known: false,
        });
    }
    Ok(FamilySpec {
        source,
        family: canonical.to_string(),
        canonical_kind: Some(canonical.to_string()),
        required_capability: puzzle::required_capability(canonical).map(str::to_string),
        known: true,
    })
}

/// State of one forge session.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForgeSession {
    /// Session schema version.
    pub schema_version: u32,
    /// Kebab-case extension slug.
    pub slug: String,
    /// Family key (canonical kind or new-family name).
    pub family: String,
    /// The raw `captcha_kind` given at trigger.
    pub family_source: String,
    /// Canonical kind when the family is a known one.
    pub canonical_kind: Option<String>,
    /// Whether the family is a known uc-captcha kind.
    pub family_known: bool,
    /// Extension display name.
    pub name: String,
    /// Extension version.
    pub version: String,
    /// One-line extension description.
    pub description: String,
    /// Host suffixes the extension is scoped to (empty means every host).
    #[serde(default)]
    pub host_patterns: Vec<String>,
    /// Solver capabilities the extension claims.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Operator secret fields the extension needs.
    #[serde(default)]
    pub secret_fields: Vec<String>,
    /// Rotation priority chosen at trigger or registration.
    #[serde(default)]
    pub priority: Option<u16>,
    /// Session status: `triggered`, `registered` or `rolled_back`.
    pub status: String,
    /// SHA-256 of the SKILL.md text the trigger served.
    pub skill_sha256: String,
    /// Created timestamp (RFC 3339).
    pub created_at: String,
    /// Updated timestamp (RFC 3339).
    pub updated_at: String,
    /// Last evidence summary.
    #[serde(default)]
    pub evidence: Option<Value>,
    /// OCR runs recorded.
    #[serde(default)]
    pub ocr_runs: u64,
    /// Samples recorded.
    #[serde(default)]
    pub samples: u64,
    /// Trials recorded.
    #[serde(default)]
    pub trials: u64,
    /// Policies created.
    #[serde(default)]
    pub policies: u64,
    /// Promoted policy id.
    #[serde(default)]
    pub promoted_policy: Option<String>,
    /// Last validation report.
    #[serde(default)]
    pub validation: Option<Value>,
    /// Last package info.
    #[serde(default)]
    pub package: Option<Value>,
    /// Last registration info.
    #[serde(default)]
    pub registration: Option<Value>,
    /// Registration history: `register` and `rollback` events.
    #[serde(default)]
    pub events: Vec<Value>,
}

impl ForgeSession {
    /// The JSON form returned to the caller.
    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

/// Paths of one forge workspace.
#[derive(Debug, Clone)]
pub struct ForgeWorkspace {
    root: PathBuf,
}

impl ForgeWorkspace {
    /// Open the workspace rooted at `root` (the directory is created on
    /// demand).
    pub fn open(root: PathBuf) -> Self {
        ForgeWorkspace { root }
    }

    /// Workspace root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `session.json`.
    pub fn session_path(&self) -> PathBuf {
        self.root.join(SESSION_FILE)
    }

    /// `evidence/`.
    pub fn evidence_dir(&self) -> PathBuf {
        self.root.join(EVIDENCE_DIR)
    }

    /// `evidence/screenshots/`.
    pub fn screenshots_dir(&self) -> PathBuf {
        self.evidence_dir().join(SCREENSHOTS_DIR)
    }

    /// `evidence/network/`.
    pub fn network_dir(&self) -> PathBuf {
        self.evidence_dir().join(NETWORK_DIR)
    }

    /// `ocr/`.
    pub fn ocr_dir(&self) -> PathBuf {
        self.root.join(OCR_DIR)
    }

    /// `ocr/readings.jsonl`.
    pub fn readings_path(&self) -> PathBuf {
        self.ocr_dir().join(READINGS_FILE)
    }

    /// `knowledge/`.
    pub fn knowledge_dir(&self) -> PathBuf {
        self.root.join(KNOWLEDGE_DIR)
    }

    /// `knowledge/samples.jsonl`.
    pub fn samples_path(&self) -> PathBuf {
        self.knowledge_dir().join(SAMPLES_FILE)
    }

    /// `knowledge/visuals.json`.
    pub fn visuals_path(&self) -> PathBuf {
        self.knowledge_dir().join(VISUALS_FILE)
    }

    /// `knowledge/policies.json`.
    pub fn policies_path(&self) -> PathBuf {
        self.knowledge_dir().join(POLICIES_FILE)
    }

    /// `knowledge/replay.json`.
    pub fn replay_path(&self) -> PathBuf {
        self.knowledge_dir().join(REPLAY_FILE)
    }

    /// `trials.jsonl`.
    pub fn trials_path(&self) -> PathBuf {
        self.root.join(TRIALS_FILE)
    }

    /// `extension/`.
    pub fn extension_dir(&self) -> PathBuf {
        self.root.join(EXTENSION_DIR)
    }

    /// `dist/`.
    pub fn dist_dir(&self) -> PathBuf {
        self.root.join(DIST_DIR)
    }

    /// `record.json`.
    pub fn record_path(&self) -> PathBuf {
        self.root.join(RECORD_FILE)
    }

    /// `registration.json`.
    pub fn registration_path(&self) -> PathBuf {
        self.root.join(REGISTRATION_FILE)
    }

    /// Whether a session exists in this workspace.
    pub fn has_session(&self) -> bool {
        self.session_path().is_file()
    }

    /// Create every directory the workspace uses.
    pub fn create_dirs(&self) -> ToolResult<()> {
        for directory in [
            self.root.clone(),
            self.evidence_dir(),
            self.screenshots_dir(),
            self.network_dir(),
            self.ocr_dir(),
            self.knowledge_dir(),
            self.extension_dir(),
            self.dist_dir(),
        ] {
            std::fs::create_dir_all(&directory)
                .map_err(|error| UcMcpError::io_at(&directory, error))?;
        }
        Ok(())
    }

    /// Load `session.json`.
    pub fn load_session(&self) -> ToolResult<ForgeSession> {
        let path = self.session_path();
        if !path.is_file() {
            return Err(UcMcpError::InvalidArgument(format!(
                "no forge session at {}; call mcp_uc_autonomous_captcha_extension_forge with action \"trigger\" first",
                self.root.display()
            )));
        }
        let raw =
            std::fs::read_to_string(&path).map_err(|error| UcMcpError::io_at(&path, error))?;
        let mut session: ForgeSession = serde_json::from_str(&raw)?;
        if session.schema_version == 0 {
            session.schema_version = SESSION_SCHEMA_VERSION;
        }
        Ok(session)
    }

    /// Persist `session.json` atomically.
    pub fn save_session(&self, session: &ForgeSession) -> ToolResult<()> {
        let path = self.session_path();
        std::fs::create_dir_all(&self.root)
            .map_err(|error| UcMcpError::io_at(&self.root, error))?;
        let body = format!("{}\n", serde_json::to_string_pretty(session)?);
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, body.as_bytes())
            .map_err(|error| UcMcpError::io_at(&temporary, error))?;
        std::fs::rename(&temporary, &path).map_err(|error| UcMcpError::io_at(&path, error))
    }

    /// Resolve a caller-supplied path: absolute paths stay as they are,
    /// relative paths resolve against the workspace root.
    pub fn resolve_path(&self, raw: &str) -> PathBuf {
        let path = PathBuf::from(raw.trim());
        if path.is_absolute() {
            path
        } else {
            self.root.join(path)
        }
    }

    /// Render a path relative to the workspace root when it sits inside it.
    pub fn relative(&self, path: &Path) -> String {
        path.strip_prefix(&self.root)
            .map(|relative| relative.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| path.display().to_string())
    }

    /// Read a JSONL file into a list of JSON values, ignoring blank lines.
    pub fn read_jsonl(&self, path: &Path) -> ToolResult<Vec<Value>> {
        if !path.is_file() {
            return Ok(Vec::new());
        }
        let raw = std::fs::read_to_string(path).map_err(|error| UcMcpError::io_at(path, error))?;
        let mut records = Vec::new();
        for (index, line) in raw.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let value: Value = serde_json::from_str(line).map_err(|error| {
                UcMcpError::InvalidArgument(format!(
                    "{}:{} is not valid JSON: {error}",
                    path.display(),
                    index + 1
                ))
            })?;
            records.push(value);
        }
        Ok(records)
    }

    /// Append one JSON value as a line to a JSONL file.
    pub fn append_jsonl(&self, path: &Path, value: &Value) -> ToolResult<()> {
        use std::io::Write as _;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| UcMcpError::io_at(parent, error))?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|error| UcMcpError::io_at(path, error))?;
        let line = serde_json::to_string(value)?;
        writeln!(file, "{line}").map_err(|error| UcMcpError::io_at(path, error))
    }
}

/// Validate a kebab-case slug (the registry's own pattern).
pub fn validate_slug(slug: &str) -> ToolResult<()> {
    let pattern = Regex::new(r"^[a-z0-9]+(?:-[a-z0-9]+)*$").expect("static regex");
    if !pattern.is_match(slug) || slug.len() < 2 || slug.len() > 64 {
        return Err(UcMcpError::InvalidArgument(format!(
            "slug '{slug}' must be kebab-case (lowercase letters, digits, single dashes), 2-64 characters"
        )));
    }
    Ok(())
}

/// Validate an extension version against the registry's version pattern.
pub fn validate_version(version: &str) -> ToolResult<()> {
    let pattern = Regex::new(r"^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$").expect("static regex");
    if !pattern.is_match(version) || version.len() > 40 {
        return Err(UcMcpError::InvalidArgument(format!(
            "version '{version}' must be three dot-separated integers such as 1.0.0 (an optional -prerelease or +build suffix is allowed)"
        )));
    }
    Ok(())
}

/// Validate host patterns: bare host suffixes (an optional leading `*.` is
/// accepted), never URLs, ports or paths.
pub fn validate_host_patterns(patterns: &[String]) -> ToolResult<()> {
    let pattern = Regex::new(
        r"^(?:\*\.)?[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)*$",
    )
    .expect("static regex");
    for raw in patterns {
        let host = raw.trim().to_ascii_lowercase();
        if host.is_empty() || host.len() > 253 || !pattern.is_match(&host) {
            return Err(UcMcpError::InvalidArgument(format!(
                "host pattern '{raw}' must be a bare host suffix such as example.com (no scheme, port or path)"
            )));
        }
    }
    Ok(())
}

/// Validate a capability list against the catalogue vocabulary.
pub fn validate_capabilities(capabilities: &[String]) -> ToolResult<()> {
    for raw in capabilities {
        if uc_env::solvers::SolverCapability::parse(raw).is_none() {
            return Err(UcMcpError::InvalidArgument(format!(
                "unknown capability '{raw}'; known capabilities: {}",
                capability_vocabulary().join(", ")
            )));
        }
    }
    Ok(())
}

/// Validate a secret-field list against the catalogue vocabulary.
pub fn validate_secret_fields(fields: &[String]) -> ToolResult<()> {
    for raw in fields {
        if uc_env::solvers::SolverSecretField::parse(raw).is_none() {
            return Err(UcMcpError::InvalidArgument(format!(
                "unknown secret field '{raw}'; known fields: {}",
                secret_field_vocabulary().join(", ")
            )));
        }
    }
    Ok(())
}

/// The capability vocabulary a record can claim.
pub fn capability_vocabulary() -> Vec<&'static str> {
    vec![
        "recaptcha",
        "hcaptcha",
        "turnstile",
        "image_text",
        "image_grid",
        "numeric_text",
        "slider",
        "detection",
        "site_autofill",
        "capture",
    ]
}

/// The secret-field vocabulary a record can declare.
pub fn secret_field_vocabulary() -> Vec<&'static str> {
    vec![
        "gemini_api_key",
        "cloud_vision_api_key",
        "custom_model",
        "byok_provider",
        "byok_api_key",
        "byok_model",
        "byok_base_url",
    ]
}

/// Title-case a slug for a default display name.
pub fn title_from_slug(slug: &str) -> String {
    slug.split('-')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Current time as an RFC 3339 UTC string.
pub fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// The workspace paths reported by `trigger` and `status`.
pub fn workspace_json(workspace: &ForgeWorkspace) -> Value {
    json!({
        "dir": workspace.root().display().to_string(),
        "session_path": workspace.session_path().display().to_string(),
        "extension_dir": workspace.extension_dir().display().to_string(),
        "evidence_dir": workspace.evidence_dir().display().to_string(),
        "screenshots_dir": workspace.screenshots_dir().display().to_string(),
        "network_dir": workspace.network_dir().display().to_string(),
        "ocr_dir": workspace.ocr_dir().display().to_string(),
        "readings_path": workspace.readings_path().display().to_string(),
        "knowledge_dir": workspace.knowledge_dir().display().to_string(),
        "samples_path": workspace.samples_path().display().to_string(),
        "visuals_path": workspace.visuals_path().display().to_string(),
        "policies_path": workspace.policies_path().display().to_string(),
        "replay_path": workspace.replay_path().display().to_string(),
        "trials_path": workspace.trials_path().display().to_string(),
        "dist_dir": workspace.dist_dir().display().to_string(),
        "record_path": workspace.record_path().display().to_string(),
        "registration_path": workspace.registration_path().display().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_families_resolve_to_canonical_kinds_and_capabilities() {
        let grid = resolve_family("image-grid").unwrap();
        assert_eq!(grid.family, "image_grid");
        assert_eq!(grid.canonical_kind.as_deref(), Some("image_grid"));
        assert_eq!(grid.required_capability.as_deref(), Some("image_grid"));
        assert!(grid.known);

        let recaptcha = resolve_family("recaptcha_v2").unwrap();
        assert_eq!(recaptcha.family, "recaptcha_v2");
        assert_eq!(recaptcha.required_capability.as_deref(), Some("recaptcha"));

        let auto = resolve_family("auto").unwrap();
        assert_eq!(auto.family, "auto");
        assert_eq!(auto.canonical_kind.as_deref(), Some("auto"));
        assert!(auto.required_capability.is_none());

        let slider = resolve_family("Slider").unwrap();
        assert_eq!(slider.family, "slider");
        assert_eq!(slider.required_capability.as_deref(), Some("slider"));
    }

    #[test]
    fn unseen_families_are_accepted_as_new_family_names() {
        let unseen = resolve_family("Quantum Puzzle V2").unwrap();
        assert_eq!(unseen.family, "quantum_puzzle_v2");
        assert!(unseen.canonical_kind.is_none());
        assert!(!unseen.known);
        assert!(unseen.required_capability.is_none());

        let weird = resolve_family("   ").unwrap_err();
        assert!(weird.to_string().contains("captcha_kind is required"));
        let bad = resolve_family("family/with/slashes!").unwrap_err();
        assert!(bad.to_string().contains("letters, digits or underscores"));
    }

    #[test]
    fn slug_version_host_and_vocabulary_validation() {
        assert!(validate_slug("acme-widget-2").is_ok());
        assert!(validate_slug("Acme").is_err());
        assert!(validate_slug("a").is_err());
        assert!(validate_slug("bad--slug").is_err());
        assert!(validate_version("1.0.0").is_ok());
        assert!(validate_version("1.2.3-beta.1").is_ok());
        assert!(validate_version("1.0").is_err());
        assert!(validate_version("v1.0.0").is_err());
        assert!(
            validate_host_patterns(&["example.com".into(), "*.login.example.com".into()]).is_ok()
        );
        assert!(validate_host_patterns(&["https://example.com".into()]).is_err());
        assert!(validate_host_patterns(&["example.com:443".into()]).is_err());
        assert!(validate_capabilities(&["image_grid".into(), "detection".into()]).is_ok());
        assert!(validate_capabilities(&["telepathy".into()]).is_err());
        assert!(validate_secret_fields(&["byok_api_key".into()]).is_ok());
        assert!(validate_secret_fields(&["password".into()]).is_err());
    }

    #[test]
    fn the_workspace_layout_round_trips_a_session() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("acme"));
        assert!(!workspace.has_session());
        workspace.create_dirs().unwrap();
        assert!(workspace.screenshots_dir().is_dir());
        assert!(workspace.knowledge_dir().is_dir());
        assert!(workspace.extension_dir().is_dir());
        let at = now_rfc3339();
        let session = ForgeSession {
            schema_version: SESSION_SCHEMA_VERSION,
            slug: "acme".into(),
            family: "image_grid".into(),
            family_source: "image_grid".into(),
            canonical_kind: Some("image_grid".into()),
            family_known: true,
            name: "Acme".into(),
            version: "1.0.0".into(),
            description: "test".into(),
            host_patterns: vec![],
            capabilities: vec!["image_grid".into()],
            secret_fields: vec![],
            priority: None,
            status: "triggered".into(),
            skill_sha256: "0".repeat(64),
            created_at: at.clone(),
            updated_at: at,
            evidence: None,
            ocr_runs: 0,
            samples: 0,
            trials: 0,
            policies: 0,
            promoted_policy: None,
            validation: None,
            package: None,
            registration: None,
            events: Vec::new(),
        };
        workspace.save_session(&session).unwrap();
        let loaded = workspace.load_session().unwrap();
        assert_eq!(loaded.slug, "acme");
        assert_eq!(loaded.family, "image_grid");

        workspace
            .append_jsonl(&workspace.samples_path(), &json!({"id": "sample-0001"}))
            .unwrap();
        workspace
            .append_jsonl(&workspace.samples_path(), &json!({"id": "sample-0002"}))
            .unwrap();
        let records = workspace.read_jsonl(&workspace.samples_path()).unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[1]["id"], "sample-0002");
        assert!(workspace
            .read_jsonl(&workspace.trials_path())
            .unwrap()
            .is_empty());
    }

    #[test]
    fn paths_resolve_inside_the_workspace_and_relative_paths_stay_relative() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("ws"));
        let relative = workspace.resolve_path("evidence/screenshots/a.png");
        assert_eq!(
            relative,
            workspace.root().join("evidence/screenshots/a.png")
        );
        assert_eq!(workspace.relative(&relative), "evidence/screenshots/a.png");
        let absolute = workspace.resolve_path("/tmp/absolute.png");
        assert_eq!(absolute, PathBuf::from("/tmp/absolute.png"));
    }
}
