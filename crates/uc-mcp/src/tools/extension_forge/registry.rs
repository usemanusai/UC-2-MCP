//! Registration into the uc-solver-registry catalogue.
//!
//! An extension enters the Google Chrome Extensions catalogue
//! (`usemanusai/uc-solver-registry`) only after the gates pass:
//!
//! 1. [`validate_extension`] reports no problems;
//! 2. a policy is promoted in `knowledge/policies.json`;
//! 3. the promoted policy's live trial gate is proven (at least 10 trials for
//!    the current version at 80% or better);
//! 4. the record passes the registry's own validation rules
//!    ([`uc_env::registry::validate_index`]) against the target catalogue.
//!
//! Two targets are supported:
//!
//! * `registry_dir` — a `uc-solver-registry` checkout. The forge writes
//!   `registry/extensions/<slug>.json`, rebuilds `registry/index.json` from
//!   every record (sorted by priority then slug, canonical JSON with sorted
//!   keys, two-space indent and a trailing newline) and refreshes the README
//!   records table between the `<!-- records:start -->` / `<!-- records:end -->`
//!   markers exactly like `npm run build` does.
//! * `registry_index` — a local `index.json` to merge the record into.
//!
//! `rollback` reverses a registration: the record is removed from the target,
//! the index and README are rebuilt, and the workspace keeps its extension,
//! package, knowledge and trial ledger so the family can be re-registered
//! after more training.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use uc_env::registry::{
    validate_index, ArtifactFormat, RegistryExtension, RegistryIndex, RegistryKind, RegistrySource,
    REGISTRY_SCHEMA_VERSION,
};
use uc_env::solvers::solvers;

use crate::error::{ToolResult, UcMcpError};

use super::package::ensure_package;
use super::policy::PolicyStore;
use super::trials::{load_trials, trial_gate};
use super::validate::validate_extension;
use super::workspace::{
    now_rfc3339, validate_capabilities, validate_host_patterns, validate_secret_fields,
    validate_slug, validate_version, ForgeSession, ForgeWorkspace,
};
use super::TOOL_NAME;

/// Start marker of the README records block.
pub const RECORDS_START: &str = "<!-- records:start -->";
/// End marker of the README records block.
pub const RECORDS_END: &str = "<!-- records:end -->";
/// Registry schema maximum for `notes`, in characters.
pub const MAX_NOTES_CHARS: usize = 600;
/// Registry schema maximum for `name`, in characters.
pub const MAX_NAME_CHARS: usize = 160;
/// Registry schema maximum for a local source path, in characters.
pub const MAX_LOCAL_PATH_CHARS: usize = 400;
/// Registry schema maximum for `priority`.
pub const MAX_PRIORITY: u16 = 1000;
/// Oldest UC-2 release that understands forge records.
pub const MIN_UC_VERSION: &str = "2.0.0";
/// Record maintainer written by the forge.
pub const MAINTAINER: &str = "usemanusai";

const SOURCE_ORDER: [&str; 3] = ["store", "artifact", "local"];
const NUMBER_WORDS: [&str; 13] = [
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    "eleven", "twelve",
];

/// Where a registration writes the catalogue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryTarget {
    /// A local `index.json` to merge the record into.
    Index {
        /// Path of the index file.
        path: PathBuf,
    },
    /// A `uc-solver-registry` checkout.
    Repo {
        /// Repository root.
        dir: PathBuf,
    },
}

impl RegistryTarget {
    /// Resolve the target from the caller's arguments.
    pub fn resolve(index: Option<&str>, dir: Option<&str>) -> ToolResult<Self> {
        let index = index.map(str::trim).filter(|value| !value.is_empty());
        let dir = dir.map(str::trim).filter(|value| !value.is_empty());
        match (index, dir) {
            (Some(_), Some(_)) => Err(UcMcpError::InvalidArgument(
                "pass either registry_index or registry_dir, not both".to_string(),
            )),
            (Some(raw), None) => {
                if raw.starts_with("https://") || raw.starts_with("http://") {
                    return Err(UcMcpError::InvalidArgument(format!(
                        "registry_index '{raw}' is a URL; registration writes the catalogue on disk, so pass registry_dir (a uc-solver-registry checkout) or a local registry_index path"
                    )));
                }
                Ok(RegistryTarget::Index {
                    path: PathBuf::from(raw),
                })
            }
            (None, Some(raw)) => {
                let dir = PathBuf::from(raw);
                let extensions = dir.join("registry").join("extensions");
                if !extensions.is_dir() {
                    return Err(UcMcpError::InvalidArgument(format!(
                        "registry_dir {} is not a uc-solver-registry checkout: {} is missing",
                        dir.display(),
                        extensions.display()
                    )));
                }
                Ok(RegistryTarget::Repo { dir })
            }
            (None, None) => Err(UcMcpError::InvalidArgument(
                "registration writes the Google Chrome Extensions catalogue: pass registry_dir (a uc-solver-registry checkout; the forge writes registry/extensions/<slug>.json, rebuilds registry/index.json and refreshes the README records table) or registry_index (a local index.json to merge the record into)".to_string(),
            )),
        }
    }

    /// Resolve the target recorded by an earlier registration, used by
    /// `rollback` when the caller does not repeat the arguments.
    pub fn from_session_registration(session: &ForgeSession) -> Option<Self> {
        let target = session.registration.as_ref()?.get("target")?;
        match target.get("kind")?.as_str()? {
            "repo" => Some(RegistryTarget::Repo {
                dir: PathBuf::from(target.get("dir")?.as_str()?),
            }),
            "index" => Some(RegistryTarget::Index {
                path: PathBuf::from(target.get("path")?.as_str()?),
            }),
            _ => None,
        }
    }

    /// Human label for messages.
    pub fn label(&self) -> String {
        match self {
            RegistryTarget::Index { path } => format!("registry index {}", path.display()),
            RegistryTarget::Repo { dir } => {
                format!("uc-solver-registry checkout {}", dir.display())
            }
        }
    }

    /// JSON form stored on the session.
    pub fn to_json(&self) -> Value {
        match self {
            RegistryTarget::Index { path } => {
                json!({"kind": "index", "path": path.display().to_string()})
            }
            RegistryTarget::Repo { dir } => {
                json!({"kind": "repo", "dir": dir.display().to_string()})
            }
        }
    }

    /// Load the records currently in the target catalogue.
    fn load_records(&self) -> ToolResult<Vec<RegistryExtension>> {
        match self {
            RegistryTarget::Index { path } => {
                if !path.exists() {
                    return Ok(Vec::new());
                }
                let index = load_index_file(path)?;
                Ok(index.extensions)
            }
            RegistryTarget::Repo { dir } => load_repo_records(dir),
        }
    }
}

/// Caller input for `register`.
#[derive(Debug, Clone, Default)]
pub struct RegisterInput {
    /// Local `index.json` to merge into.
    pub registry_index: Option<String>,
    /// `uc-solver-registry` checkout to write into.
    pub registry_dir: Option<String>,
    /// Hosted https URL of the packaged zip; when set the record uses an
    /// `artifact` source pinned to the package digest, otherwise a `local`
    /// source pointing at the extension directory.
    pub artifact_url: Option<String>,
    /// Operator-facing notes (1-600 characters); a generated summary is used
    /// when omitted.
    pub notes: Option<String>,
    /// Explicit rotation priority; defaults to the session priority or the
    /// next free even slot after the catalogue.
    pub priority: Option<u16>,
    /// Why the extension is being registered (recorded in the history).
    pub reason: Option<String>,
}

fn load_index_file(path: &Path) -> ToolResult<RegistryIndex> {
    let raw = std::fs::read_to_string(path).map_err(|error| UcMcpError::io_at(path, error))?;
    uc_env::registry::parse_index(&raw)
        .map_err(|error| UcMcpError::InvalidArgument(format!("{}: {error}", path.display())))
}

fn load_repo_records(dir: &Path) -> ToolResult<Vec<RegistryExtension>> {
    let extensions = dir.join("registry").join("extensions");
    let entries =
        std::fs::read_dir(&extensions).map_err(|error| UcMcpError::io_at(&extensions, error))?;
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|value| value.to_str()) == Some("json"))
        .collect();
    paths.sort();
    let mut records = Vec::new();
    for path in paths {
        let raw =
            std::fs::read_to_string(&path).map_err(|error| UcMcpError::io_at(&path, error))?;
        let record: RegistryExtension = serde_json::from_str(&raw)
            .map_err(|error| UcMcpError::InvalidArgument(format!("{}: {error}", path.display())))?;
        records.push(record);
    }
    Ok(records)
}

fn write_atomic(path: &Path, content: &str) -> ToolResult<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| UcMcpError::io_at(parent, error))?;
    }
    let mut temporary = path.as_os_str().to_os_string();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, content.as_bytes())
        .map_err(|error| UcMcpError::io_at(&temporary, error))?;
    std::fs::rename(&temporary, path).map_err(|error| UcMcpError::io_at(path, error))
}

/// Stable JSON: sorted keys, two-space indent, trailing newline — the exact
/// shape `canonicalJson` in `scripts/lib.mjs` produces for `index.json`.
pub fn canonical_json(value: &Value) -> String {
    fn sort(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                let mut sorted = Map::new();
                for key in keys {
                    sorted.insert(key.clone(), sort(&map[key]));
                }
                Value::Object(sorted)
            }
            Value::Array(items) => Value::Array(items.iter().map(sort).collect()),
            other => other.clone(),
        }
    }
    format!(
        "{}\n",
        serde_json::to_string_pretty(&sort(value)).unwrap_or_else(|_| "{}".to_string())
    )
}

/// Compose an index from records: sorted by priority, then slug.
pub fn compose_index(records: &[RegistryExtension], generated_at: &str) -> RegistryIndex {
    let mut extensions = records.to_vec();
    extensions.sort_by(|left, right| {
        left.priority
            .cmp(&right.priority)
            .then_with(|| left.slug.cmp(&right.slug))
    });
    RegistryIndex {
        schema_version: REGISTRY_SCHEMA_VERSION,
        generated_at: generated_at.to_string(),
        count: extensions.len(),
        extensions,
    }
}

/// Next free even rotation slot after the highest used priority.
pub fn next_priority(existing: &BTreeSet<u16>) -> u16 {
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

fn word_for(value: usize) -> String {
    if value < NUMBER_WORDS.len() {
        NUMBER_WORDS[value].to_string()
    } else {
        value.to_string()
    }
}

fn format_number_en(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn cell(value: &str) -> String {
    let escaped = value.replace('|', "\\|");
    let mut out = String::new();
    let mut pending_space = false;
    for ch in escaped.chars() {
        if ch.is_whitespace() {
            pending_space = true;
        } else {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.push(ch);
        }
    }
    out
}

fn code_list(values: &[String]) -> String {
    if values.is_empty() {
        "none".to_string()
    } else {
        values
            .iter()
            .map(|value| format!("`{value}`"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn format_token(format: ArtifactFormat) -> &'static str {
    match format {
        ArtifactFormat::Crx => "crx",
        ArtifactFormat::Zip => "zip",
    }
}

fn kind_token(kind: RegistryKind) -> &'static str {
    match kind {
        RegistryKind::Solver => "solver",
        RegistryKind::Capture => "capture",
    }
}

fn source_type(record: &RegistryExtension) -> &'static str {
    match &record.source {
        RegistrySource::Store { .. } => "store",
        RegistrySource::Artifact { .. } => "artifact",
        RegistrySource::Local { .. } => "local",
    }
}

fn name_cell(record: &RegistryExtension) -> String {
    let name = cell(&record.name);
    let url = match &record.source {
        RegistrySource::Store { id, url } => Some(
            url.clone()
                .unwrap_or_else(|| format!("https://chromewebstore.google.com/detail/{id}")),
        ),
        RegistrySource::Artifact { url, .. } => Some(url.clone()),
        RegistrySource::Local { .. } => None,
    };
    match url {
        Some(url) => format!("[{name}]({url})"),
        None => name,
    }
}

fn source_cell(record: &RegistryExtension) -> String {
    match &record.source {
        RegistrySource::Store { id, .. } => format!("store `{id}`"),
        RegistrySource::Artifact {
            sha256,
            format,
            size_bytes,
            ..
        } => {
            let size = size_bytes
                .map(|bytes| format!(" ({} bytes)", format_number_en(bytes)))
                .unwrap_or_default();
            format!(
                "artifact `{}` sha256 `{sha256}`{size}",
                format_token(*format)
            )
        }
        RegistrySource::Local { path } => format!("local `{path}`"),
    }
}

fn summary_line(extensions: &[RegistryExtension]) -> String {
    let total = extensions.len();
    let parts: Vec<String> = SOURCE_ORDER
        .iter()
        .filter_map(|kind| {
            let count = extensions
                .iter()
                .filter(|record| source_type(record) == *kind)
                .count();
            if count == 0 {
                None
            } else {
                Some(format!("{} `{kind}`", word_for(count)))
            }
        })
        .collect();
    let total_word = word_for(total);
    let mut chars = total_word.chars();
    let capitalised = match chars.next() {
        Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
        None => total_word,
    };
    format!(
        "{capitalised} record{}: {}. Generated from `registry/index.json` by `npm run build`; do not edit by hand.",
        if total == 1 { "" } else { "s" },
        parts.join(", ")
    )
}

/// The README records table for the composed index (the block between the
/// markers), matching `renderRecordsBlock` in `scripts/records-table.mjs`.
pub fn render_records_block(extensions: &[RegistryExtension]) -> String {
    let mut rows = vec![
        "| Slug | Name | Version | Kind | Priority | Capabilities | Host scope | Needs | Source |"
            .to_string(),
        "| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |".to_string(),
    ];
    for record in extensions {
        let hosts = if record.host_patterns.is_empty() {
            "any host".to_string()
        } else {
            code_list(&record.host_patterns)
        };
        rows.push(format!(
            "| `{}` | {} | `{}` | {} | {} | {} | {} | {} | {} |",
            record.slug,
            name_cell(record),
            record.version,
            kind_token(record.kind),
            record.priority,
            code_list(&record.capabilities),
            hosts,
            code_list(&record.secret_fields),
            cell(&source_cell(record)),
        ));
    }
    format!("{}\n\n{}", summary_line(extensions), rows.join("\n"))
}

/// Replace the README's records block with the one rendered from `extensions`.
pub fn splice_records_block(readme: &str, extensions: &[RegistryExtension]) -> ToolResult<String> {
    let Some(start) = readme.find(RECORDS_START) else {
        return Err(UcMcpError::InvalidArgument(format!(
            "README.md is missing {RECORDS_START}"
        )));
    };
    let Some(end) = readme.find(RECORDS_END) else {
        return Err(UcMcpError::InvalidArgument(format!(
            "README.md is missing {RECORDS_END}"
        )));
    };
    if end < start {
        return Err(UcMcpError::InvalidArgument(format!(
            "README.md has {RECORDS_END} before {RECORDS_START}"
        )));
    }
    let before = &readme[..start];
    let after = &readme[end + RECORDS_END.len()..];
    Ok(format!(
        "{before}{RECORDS_START}\n{}\n{RECORDS_END}{after}",
        render_records_block(extensions)
    ))
}

/// Problems that make the README's records table stale; empty when current.
pub fn records_problems(readme: &str, extensions: &[RegistryExtension]) -> Vec<String> {
    let Some(start) = readme.find(RECORDS_START) else {
        return vec![format!(
            "README.md is missing {RECORDS_START} / {RECORDS_END}"
        )];
    };
    let Some(end) = readme.find(RECORDS_END) else {
        return vec![format!(
            "README.md is missing {RECORDS_START} / {RECORDS_END}"
        )];
    };
    if end < start {
        return vec![format!(
            "README.md is missing {RECORDS_START} / {RECORDS_END}"
        )];
    }
    let current = readme[start + RECORDS_START.len()..end].trim();
    let expected = render_records_block(extensions);
    if current != expected.trim() {
        return vec![
            "README.md records table is out of date; run `npm run build` and commit the result"
                .to_string(),
        ];
    }
    Vec::new()
}

fn default_notes(session: &ForgeSession, package: &Value, gate: &Value) -> String {
    let trials = gate["trials"].as_u64().unwrap_or(0);
    let rate = gate["success_rate"].as_f64().unwrap_or(0.0) * 100.0;
    let digest = package["sha256"].as_str().unwrap_or("");
    let family = if session.family == session.family_source {
        session.family.clone()
    } else {
        format!("{} ({})", session.family, session.family_source)
    };
    format!(
        "Forged for the `{family}` CAPTCHA family by the discovering AI through {TOOL_NAME}: live REA capture, local OCR judge readings and the RL knowledge base drove the design; admitted after {trials} live trials at {rate:.1}% success. Package sha256 {digest}."
    )
}

/// Build the registry record for the session.
pub fn build_record(
    workspace: &ForgeWorkspace,
    session: &ForgeSession,
    package: &Value,
    priority: u16,
    notes: &str,
    artifact_url: Option<&str>,
) -> ToolResult<RegistryExtension> {
    validate_slug(&session.slug)?;
    validate_version(&session.version)?;
    validate_host_patterns(&session.host_patterns)?;
    validate_capabilities(&session.capabilities)?;
    validate_secret_fields(&session.secret_fields)?;
    if session.name.trim().is_empty() || session.name.chars().count() > MAX_NAME_CHARS {
        return Err(UcMcpError::InvalidArgument(format!(
            "name must be 1-{MAX_NAME_CHARS} characters"
        )));
    }
    let notes = notes.trim();
    if notes.is_empty() || notes.chars().count() > MAX_NOTES_CHARS {
        return Err(UcMcpError::InvalidArgument(format!(
            "notes must be 1-{MAX_NOTES_CHARS} characters (got {})",
            notes.chars().count()
        )));
    }
    if session.capabilities.is_empty() {
        return Err(UcMcpError::InvalidArgument(
            "the record must claim at least one capability; set capabilities when triggering or updating the session"
                .to_string(),
        ));
    }
    if session
        .capabilities
        .iter()
        .any(|capability| capability == "capture")
    {
        return Err(UcMcpError::InvalidArgument(
            "a solver record cannot claim `capture`".to_string(),
        ));
    }
    if priority > MAX_PRIORITY {
        return Err(UcMcpError::InvalidArgument(format!(
            "priority {priority} is outside the catalogue range 0-{MAX_PRIORITY}"
        )));
    }
    let host_patterns: Vec<String> = session
        .host_patterns
        .iter()
        .map(|host| host.trim().to_ascii_lowercase())
        .collect();
    let source = match artifact_url.map(str::trim).filter(|url| !url.is_empty()) {
        Some(url) => {
            if !url.starts_with("https://") {
                return Err(UcMcpError::InvalidArgument(format!(
                    "artifact_url '{url}' must be an https:// URL: the registry CI downloads the package and checks the digest"
                )));
            }
            let sha256 = package
                .get("sha256")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if sha256.len() != 64 {
                return Err(UcMcpError::Unsupported(
                    "the session has no pinned package digest; package the extension first"
                        .to_string(),
                ));
            }
            RegistrySource::Artifact {
                url: url.to_string(),
                sha256,
                format: ArtifactFormat::Zip,
                size_bytes: package.get("size_bytes").and_then(Value::as_u64),
            }
        }
        None => {
            let path = workspace.extension_dir().display().to_string();
            if path.chars().count() > MAX_LOCAL_PATH_CHARS {
                return Err(UcMcpError::InvalidArgument(format!(
                    "the extension directory path is {} characters, over the registry's {MAX_LOCAL_PATH_CHARS}-character local path limit; pass artifact_url with a hosted package instead",
                    path.chars().count()
                )));
            }
            RegistrySource::Local { path }
        }
    };
    let record = RegistryExtension {
        slug: session.slug.clone(),
        name: session.name.clone(),
        version: session.version.clone(),
        kind: RegistryKind::Solver,
        source,
        capabilities: session.capabilities.clone(),
        priority,
        host_patterns,
        secret_fields: session.secret_fields.clone(),
        bundle_patches: Vec::new(),
        notes: notes.to_string(),
        maintainer: Some(MAINTAINER.to_string()),
        min_uc_version: Some(MIN_UC_VERSION.to_string()),
    };
    let single = RegistryIndex {
        schema_version: REGISTRY_SCHEMA_VERSION,
        generated_at: now_rfc3339(),
        count: 1,
        extensions: vec![record.clone()],
    };
    validate_index(&single).map_err(|error| {
        UcMcpError::Unsupported(format!("the record failed registry validation: {error}"))
    })?;
    Ok(record)
}

fn persist_registration_file(
    workspace: &ForgeWorkspace,
    session: &ForgeSession,
    at: &str,
) -> ToolResult<()> {
    let history = json!({
        "schema_version": 1,
        "slug": session.slug,
        "updated_at": at,
        "events": session.events,
    });
    write_atomic(
        &workspace.registration_path(),
        &format!("{}\n", serde_json::to_string_pretty(&history)?),
    )
}

/// Register the validated, trial-proven extension into the catalogue.
pub fn register_extension(
    workspace: &ForgeWorkspace,
    session: &mut ForgeSession,
    input: &RegisterInput,
) -> ToolResult<Value> {
    let at = now_rfc3339();

    // Gate 1: the extension validates.
    let report = validate_extension(workspace, session);
    if !report.valid() {
        return Err(UcMcpError::InvalidArgument(format!(
            "cannot register: the extension does not validate: {}",
            report.problems.join("; ")
        )));
    }

    // Gate 2: a policy is promoted.
    let store = PolicyStore::load(&workspace.policies_path())?;
    let Some(policy_id) = store.promoted.clone() else {
        return Err(UcMcpError::InvalidArgument(
            "cannot register: no policy is promoted yet; record real samples with action \"sample\", replay policies with action \"evaluate\" and prove the promoted policy with live trials (action \"trial\") first"
                .to_string(),
        ));
    };
    let promoted_policy = store.find(&policy_id).ok_or_else(|| {
        UcMcpError::Unsupported(format!(
            "policies.json names promoted policy '{policy_id}' but the record is missing"
        ))
    })?;
    if promoted_policy.status != "promoted" {
        return Err(UcMcpError::InvalidArgument(format!(
            "cannot register: policy '{policy_id}' is {}, not promoted",
            promoted_policy.status
        )));
    }

    // Gate 3: the promoted policy's live trials are proven (~8/10).
    let trials = load_trials(workspace)?;
    let gate = trial_gate(&trials, &session.version, Some(&policy_id));
    if gate["gate"]["proven"].as_bool() != Some(true) {
        return Err(UcMcpError::InvalidArgument(format!(
            "cannot register: the live trial gate has not passed for version {} under policy {policy_id}: {}",
            session.version,
            gate["gate"]["reason"].as_str().unwrap_or("not proven")
        )));
    }

    // Gate 4: the record fits the target catalogue.
    let target = RegistryTarget::resolve(
        input.registry_index.as_deref(),
        input.registry_dir.as_deref(),
    )?;
    if solvers().iter().any(|solver| solver.slug == session.slug) {
        return Err(UcMcpError::InvalidArgument(format!(
            "slug '{}' is already a built-in catalogue record; pick a new slug for the forged extension",
            session.slug
        )));
    }
    let existing = target.load_records()?;
    if existing.iter().any(|record| record.slug == session.slug) {
        return Err(UcMcpError::InvalidArgument(format!(
            "slug '{}' is already registered in {}; roll it back (action \"rollback\") before registering it again",
            session.slug,
            target.label()
        )));
    }
    let mut used = BTreeSet::new();
    for solver in solvers() {
        used.insert(solver.priority);
    }
    for record in &existing {
        used.insert(record.priority);
    }
    let priority = match input.priority.or(session.priority) {
        Some(priority) => {
            if priority > MAX_PRIORITY {
                return Err(UcMcpError::InvalidArgument(format!(
                    "priority {priority} is outside the catalogue range 0-{MAX_PRIORITY}"
                )));
            }
            if used.contains(&priority) {
                return Err(UcMcpError::InvalidArgument(format!(
                    "priority {priority} is already used by another catalogue record; rotation order must be unambiguous"
                )));
            }
            priority
        }
        None => {
            let candidate = next_priority(&used);
            if candidate > MAX_PRIORITY {
                return Err(UcMcpError::InvalidArgument(format!(
                    "no free rotation slot is left below {MAX_PRIORITY}; pass an explicit priority"
                )));
            }
            candidate
        }
    };

    let package = ensure_package(workspace, session)?;
    let notes = match input
        .notes
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(notes) => notes.to_string(),
        None => default_notes(session, &package, &gate),
    };
    let record = build_record(
        workspace,
        session,
        &package,
        priority,
        &notes,
        input.artifact_url.as_deref(),
    )?;
    let record_file = format!("{}\n", serde_json::to_string_pretty(&record)?);

    // Compose and validate the full catalogue before writing anything.
    let mut next_records = existing.clone();
    next_records.push(record.clone());
    let next_index = compose_index(&next_records, &at);
    validate_index(&next_index).map_err(|error| {
        UcMcpError::InvalidArgument(format!(
            "the catalogue with this record failed validation: {error}"
        ))
    })?;

    let written = match &target {
        RegistryTarget::Index { path } => {
            write_atomic(path, &canonical_json(&serde_json::to_value(&next_index)?))?;
            json!({
                "kind": "index",
                "index_path": path.display().to_string(),
                "count": next_index.count,
                "merged": true,
            })
        }
        RegistryTarget::Repo { dir } => {
            let record_path = dir
                .join("registry")
                .join("extensions")
                .join(format!("{}.json", record.slug));
            let readme_path = dir.join("README.md");
            let readme = std::fs::read_to_string(&readme_path).map_err(|error| {
                UcMcpError::InvalidArgument(format!(
                    "registry_dir has no readable README.md ({}): {error}",
                    readme_path.display()
                ))
            })?;
            let updated_readme = splice_records_block(&readme, &next_index.extensions)?;
            let problems = records_problems(&updated_readme, &next_index.extensions);
            if !problems.is_empty() {
                return Err(UcMcpError::Unsupported(format!(
                    "the README records table did not render consistently: {}",
                    problems.join("; ")
                )));
            }
            let index_path = dir.join("registry").join("index.json");
            write_atomic(&record_path, &record_file)?;
            write_atomic(
                &index_path,
                &canonical_json(&serde_json::to_value(&next_index)?),
            )?;
            let readme_updated = updated_readme != readme;
            if readme_updated {
                write_atomic(&readme_path, &updated_readme)?;
            }
            json!({
                "kind": "repo",
                "repo_dir": dir.display().to_string(),
                "record_path": record_path.display().to_string(),
                "index_path": index_path.display().to_string(),
                "readme_path": readme_path.display().to_string(),
                "readme_updated": readme_updated,
                "count": next_index.count,
            })
        }
    };

    write_atomic(&workspace.record_path(), &record_file)?;

    let reason = input
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(crate::redact::redact_text);
    let registration_info = json!({
        "target": target.to_json(),
        "registry": written,
        "priority": priority,
        "version": session.version,
        "policy_id": policy_id,
        "sha256": package["sha256"],
        "size_bytes": package["size_bytes"],
        "trials": gate,
        "reason": reason,
        "registered_at": at,
    });
    session.status = "registered".to_string();
    session.priority = Some(priority);
    session.promoted_policy = Some(policy_id.clone());
    session.registration = Some(registration_info.clone());
    session.events.push(json!({
        "event": "register",
        "at": at,
        "target": target.to_json(),
        "priority": priority,
        "version": session.version,
        "policy_id": policy_id,
        "sha256": package["sha256"],
        "reason": reason,
    }));
    session.updated_at = at.clone();
    workspace.save_session(session)?;
    persist_registration_file(workspace, session, &at)?;

    Ok(json!({
        "registered": true,
        "slug": session.slug,
        "record": record,
        "record_path": workspace.record_path().display().to_string(),
        "registration": registration_info,
        "target": target.to_json(),
        "registry": written,
        "validation": {"valid": true, "problems": []},
        "trials": gate,
        "policy_id": policy_id,
        "package": package,
        "session_status": session.status,
        "next_steps": [
            format!("Run `npm run validate`, `npm run build:check` and `npm test` in {} before opening the catalogue pull request.", target.label()),
            "Restart the MCP server (or run it with UC_SOLVER_REGISTRY pointing at the rebuilt index) so mcp_uc_list_solvers loads the new record; the registry installs once per process."
        ],
    }))
}

/// Remove a registered record from the catalogue (undo of `register`).
pub fn rollback_extension(
    workspace: &ForgeWorkspace,
    session: &mut ForgeSession,
    registry_index: Option<&str>,
    registry_dir: Option<&str>,
    reason: Option<&str>,
) -> ToolResult<Value> {
    let at = now_rfc3339();
    let index_arg = registry_index
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let dir_arg = registry_dir
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let target = if index_arg.is_none() && dir_arg.is_none() {
        RegistryTarget::from_session_registration(session).ok_or_else(|| {
            UcMcpError::InvalidArgument(
                "rollback needs the catalogue that holds the record: pass registry_dir or registry_index (the session has no earlier registration to reuse)"
                    .to_string(),
            )
        })?
    } else {
        RegistryTarget::resolve(index_arg, dir_arg)?
    };
    let slug = session.slug.clone();

    let removed = match &target {
        RegistryTarget::Index { path } => {
            if !path.is_file() {
                return Err(UcMcpError::InvalidArgument(format!(
                    "registry index {} does not exist; nothing to roll back",
                    path.display()
                )));
            }
            let index = load_index_file(path)?;
            if !index.extensions.iter().any(|record| record.slug == slug) {
                return Err(UcMcpError::InvalidArgument(format!(
                    "slug '{slug}' is not registered in {}",
                    path.display()
                )));
            }
            let remaining: Vec<RegistryExtension> = index
                .extensions
                .into_iter()
                .filter(|record| record.slug != slug)
                .collect();
            let next = compose_index(&remaining, &at);
            validate_index(&next).map_err(|error| {
                UcMcpError::InvalidArgument(format!(
                    "the catalogue after removing '{slug}' failed validation: {error}"
                ))
            })?;
            write_atomic(path, &canonical_json(&serde_json::to_value(&next)?))?;
            json!({
                "kind": "index",
                "index_path": path.display().to_string(),
                "count": next.count,
                "removed": true,
            })
        }
        RegistryTarget::Repo { dir } => {
            let record_path = dir
                .join("registry")
                .join("extensions")
                .join(format!("{slug}.json"));
            if !record_path.is_file() {
                return Err(UcMcpError::InvalidArgument(format!(
                    "slug '{slug}' has no record at {}; nothing to roll back",
                    record_path.display()
                )));
            }
            let readme_path = dir.join("README.md");
            let readme = std::fs::read_to_string(&readme_path).map_err(|error| {
                UcMcpError::InvalidArgument(format!(
                    "registry_dir has no readable README.md ({}): {error}",
                    readme_path.display()
                ))
            })?;
            let remaining: Vec<RegistryExtension> = load_repo_records(dir)?
                .into_iter()
                .filter(|record| record.slug != slug)
                .collect();
            let next = compose_index(&remaining, &at);
            validate_index(&next).map_err(|error| {
                UcMcpError::InvalidArgument(format!(
                    "the catalogue after removing '{slug}' failed validation: {error}"
                ))
            })?;
            let updated_readme = splice_records_block(&readme, &next.extensions)?;
            let index_path = dir.join("registry").join("index.json");
            std::fs::remove_file(&record_path)
                .map_err(|error| UcMcpError::io_at(&record_path, error))?;
            write_atomic(&index_path, &canonical_json(&serde_json::to_value(&next)?))?;
            let readme_updated = updated_readme != readme;
            if readme_updated {
                write_atomic(&readme_path, &updated_readme)?;
            }
            json!({
                "kind": "repo",
                "repo_dir": dir.display().to_string(),
                "record_path": record_path.display().to_string(),
                "index_path": index_path.display().to_string(),
                "readme_path": readme_path.display().to_string(),
                "readme_updated": readme_updated,
                "count": next.count,
                "removed": true,
            })
        }
    };

    let reason = reason
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(crate::redact::redact_text);
    let rollback_info = json!({
        "target": target.to_json(),
        "registry": removed,
        "rolled_back_at": at,
        "reason": reason,
        "previous": session.registration,
    });
    session.status = "rolled_back".to_string();
    session.registration = Some(rollback_info.clone());
    session.events.push(json!({
        "event": "rollback",
        "at": at,
        "target": target.to_json(),
        "reason": reason,
    }));
    session.updated_at = at.clone();
    workspace.save_session(session)?;
    persist_registration_file(workspace, session, &at)?;

    Ok(json!({
        "rolled_back": true,
        "slug": slug,
        "registry": removed,
        "target": target.to_json(),
        "registration": rollback_info,
        "session_status": session.status,
        "note": "the record was removed from the catalogue; the extension, package, knowledge and trial ledger stay in the workspace so the family can be re-registered after more training",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::extension_forge::validate::tests_support::{session, write_valid_extension};
    use crate::tools::extension_forge::workspace::ForgeWorkspace;

    fn sample_record(slug: &str, name: &str, priority: u16) -> RegistryExtension {
        RegistryExtension {
            slug: slug.to_string(),
            name: name.to_string(),
            version: "1.0.0".to_string(),
            kind: RegistryKind::Solver,
            source: RegistrySource::Local {
                path: format!("/opt/{slug}"),
            },
            capabilities: vec!["image_text".to_string()],
            priority,
            host_patterns: Vec::new(),
            secret_fields: Vec::new(),
            bundle_patches: Vec::new(),
            notes: "test record".to_string(),
            maintainer: Some(MAINTAINER.to_string()),
            min_uc_version: Some(MIN_UC_VERSION.to_string()),
        }
    }

    #[test]
    fn the_next_priority_takes_the_next_free_even_slot() {
        let mut used: BTreeSet<u16> = BTreeSet::new();
        for priority in [10u16, 12, 14, 16, 20, 24, 28, 32, 36, 40] {
            used.insert(priority);
        }
        assert_eq!(next_priority(&used), 44);
        used.insert(44);
        assert_eq!(next_priority(&used), 48);
        let mut sparse: BTreeSet<u16> = BTreeSet::new();
        sparse.insert(50);
        assert_eq!(next_priority(&sparse), 54);
    }

    #[test]
    fn the_records_table_matches_the_registry_renderer() {
        // The exact block scripts/records-table.mjs renders for these three
        // records, captured from `renderRecordsBlock(sample)`.
        let mut artifact = sample_record("alpha", "Alpha", 10);
        artifact.capabilities = vec!["recaptcha".to_string(), "detection".to_string()];
        artifact.source = RegistrySource::Artifact {
            url: "https://example.com/a.zip".to_string(),
            sha256: "b".repeat(64),
            format: ArtifactFormat::Zip,
            size_bytes: None,
        };
        let local = {
            let mut record = sample_record("local-one", "Local One", 30);
            record.secret_fields = vec!["byok_api_key".to_string()];
            record.host_patterns = vec!["example.com".to_string()];
            record
        };
        let mut store = sample_record("zeta", "Zeta", 20);
        store.source = RegistrySource::Store {
            id: "a".repeat(32),
            url: Some(format!(
                "https://chromewebstore.google.com/detail/{}",
                "a".repeat(32)
            )),
        };
        let block = render_records_block(&[store, artifact, local]);
        let lines: Vec<&str> = block.lines().collect();
        assert_eq!(
            lines[0],
            "Three records: one `store`, one `artifact`, one `local`. Generated from `registry/index.json` by `npm run build`; do not edit by hand."
        );
        assert_eq!(lines[1], "");
        assert_eq!(
            lines[2],
            "| Slug | Name | Version | Kind | Priority | Capabilities | Host scope | Needs | Source |"
        );
        assert_eq!(
            lines[3],
            "| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |"
        );
        let row_slugs: Vec<&str> = lines[4..]
            .iter()
            .map(|line| line.split('|').nth(1).unwrap().trim())
            .collect();
        assert_eq!(row_slugs, vec!["`zeta`", "`alpha`", "`local-one`"]);
        let alpha_row = lines[4..]
            .iter()
            .find(|line| line.starts_with("| `alpha` |"))
            .unwrap();
        assert_eq!(
            *alpha_row,
            format!(
                "| `alpha` | [Alpha](https://example.com/a.zip) | `1.0.0` | solver | 10 | `recaptcha`, `detection` | any host | none | artifact `zip` sha256 `{}` |",
                "b".repeat(64)
            )
        );
        let local_row = lines[4..]
            .iter()
            .find(|line| line.starts_with("| `local-one` |"))
            .unwrap();
        assert_eq!(
            *local_row,
            "| `local-one` | Local One | `1.0.0` | solver | 30 | `image_text` | `example.com` | `byok_api_key` | local `/opt/local-one` |"
        );
        let store_row = lines[4..]
            .iter()
            .find(|line| line.starts_with("| `zeta` |"))
            .unwrap();
        assert!(store_row.contains(&format!(
            "[Zeta](https://chromewebstore.google.com/detail/{})",
            "a".repeat(32)
        )));
        assert!(store_row.contains(&format!("store `{}`", "a".repeat(32))));
    }

    #[test]
    fn the_records_block_splices_between_the_markers_and_detects_staleness() {
        let records = vec![sample_record("zeta", "Zeta", 20)];
        let readme = format!("# Title\n\n{RECORDS_START}\nold\n{RECORDS_END}\n\n## Next\n");
        let updated = splice_records_block(&readme, &records).unwrap();
        assert!(updated.starts_with(&format!("# Title\n\n{RECORDS_START}\n")));
        assert!(updated.ends_with(&format!("{RECORDS_END}\n\n## Next\n")));
        assert!(records_problems(&updated, &records).is_empty());
        assert_eq!(
            records_problems(
                &format!("{RECORDS_START}\n| only a header |\n{RECORDS_END}\n"),
                &records
            ),
            vec![
                "README.md records table is out of date; run `npm run build` and commit the result"
                    .to_string()
            ]
        );
        assert_eq!(records_problems("# no markers\n", &records).len(), 1);
        assert!(splice_records_block("# no markers\n", &records).is_err());
        assert!(
            splice_records_block(&format!("{RECORDS_END}\n{RECORDS_START}\n"), &records).is_err()
        );
    }

    #[test]
    fn artifact_size_and_notes_are_rendered_like_the_registry_script() {
        let mut record = sample_record("big", "Big | Pipe", 44);
        record.notes = "note".to_string();
        record.source = RegistrySource::Artifact {
            url: "https://example.com/big.zip".to_string(),
            sha256: "c".repeat(64),
            format: ArtifactFormat::Zip,
            size_bytes: Some(419126),
        };
        let row = render_records_block(&[record]);
        assert!(row.contains("artifact `zip` sha256 `"), "{row}");
        assert!(row.contains("(419,126 bytes)"), "{row}");
        assert!(
            row.contains("[Big \\| Pipe](https://example.com/big.zip)"),
            "{row}"
        );
        let mut one = sample_record("solo", "Solo", 2);
        one.source = RegistrySource::Local {
            path: "/opt/solo".to_string(),
        };
        let block = render_records_block(&[one]);
        assert!(
            block.starts_with("One record: one `local`. Generated from `registry/index.json` by `npm run build`; do not edit by hand."),
            "{block}"
        );
    }

    #[test]
    fn canonical_json_sorts_keys_with_two_spaces_and_a_trailing_newline() {
        let value = json!({"b": 1, "a": {"d": [1, 2], "c": true}});
        assert_eq!(
            canonical_json(&value),
            "{\n  \"a\": {\n    \"c\": true,\n    \"d\": [\n      1,\n      2\n    ]\n  },\n  \"b\": 1\n}\n"
        );
    }

    #[test]
    fn the_target_resolves_either_a_repo_or_an_index() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("registry-repo");
        std::fs::create_dir_all(repo.join("registry/extensions")).unwrap();
        let target = RegistryTarget::resolve(None, Some(repo.to_str().unwrap())).unwrap();
        assert_eq!(target, RegistryTarget::Repo { dir: repo.clone() });
        let index = dir.path().join("index.json");
        let target = RegistryTarget::resolve(Some(index.to_str().unwrap()), None).unwrap();
        assert_eq!(target, RegistryTarget::Index { path: index });
        assert!(RegistryTarget::resolve(None, None).is_err());
        assert!(RegistryTarget::resolve(Some("a"), Some("b")).is_err());
        assert!(RegistryTarget::resolve(Some("https://example.com/index.json"), None).is_err());
        assert!(RegistryTarget::resolve(None, Some(dir.path().to_str().unwrap())).is_err());
    }

    fn write_repo(dir: &Path, records: &[RegistryExtension]) {
        std::fs::create_dir_all(dir.join("registry/extensions")).unwrap();
        for record in records {
            std::fs::write(
                dir.join("registry/extensions")
                    .join(format!("{}.json", record.slug)),
                format!("{}\n", serde_json::to_string_pretty(record).unwrap()),
            )
            .unwrap();
        }
        let index = compose_index(records, "2027-01-01T00:00:00Z");
        std::fs::write(
            dir.join("registry/index.json"),
            canonical_json(&serde_json::to_value(&index).unwrap()),
        )
        .unwrap();
        let readme = format!(
            "# Registry\n\n## Current records\n\n{RECORDS_START}\nold\n{RECORDS_END}\n\n## Contributing\n"
        );
        std::fs::write(dir.join("README.md"), readme).unwrap();
    }

    #[test]
    fn registering_into_a_repo_writes_the_record_rebuilds_the_index_and_the_readme() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("ws"));
        workspace.create_dirs().unwrap();
        let mut current = session();
        current.status = "registered".into();
        workspace.save_session(&current).unwrap();
        write_valid_extension(&workspace);
        // Prepare a promotion + proven trials ledger.
        let at = now_rfc3339();
        let mut store = PolicyStore::load(&workspace.policies_path()).unwrap();
        store.ensure_default(&at);
        store.policies[0].status = "promoted".into();
        store.promoted = Some("policy-default".into());
        store.save(&workspace.policies_path()).unwrap();
        for index in 0..10 {
            workspace
                .append_jsonl(
                    &workspace.trials_path(),
                    &json!({
                        "id": format!("trial-{:04}", index + 1),
                        "version": "1.0.0",
                        "policy_id": "policy-default",
                        "success": index < 8,
                        "verdict": if index < 8 { "T001" } else { "F015" },
                    }),
                )
                .unwrap();
        }
        let repo = dir.path().join("uc-solver-registry");
        write_repo(&repo, &[sample_record("seed-record", "Seed Record", 50)]);
        let result = register_extension(
            &workspace,
            &mut current,
            &RegisterInput {
                registry_dir: Some(repo.display().to_string()),
                reason: Some("10 live trials".into()),
                ..RegisterInput::default()
            },
        )
        .expect("register");
        assert_eq!(result["registered"], true);
        assert_eq!(result["registry"]["kind"], "repo");
        assert_eq!(result["registry"]["count"], 2);
        assert_eq!(result["registry"]["readme_updated"], true);
        assert_eq!(result["record"]["priority"], 54);
        assert_eq!(result["record"]["kind"], "solver");
        assert_eq!(result["record"]["source"]["type"], "local");
        assert_eq!(result["policy_id"], "policy-default");
        assert_eq!(result["trials"]["trials"], 10);
        assert_eq!(result["trials"]["successes"], 8);
        assert!(result["record"]["notes"]
            .as_str()
            .unwrap()
            .contains("10 live trials at 80.0% success"));

        let record_path = repo.join("registry/extensions/acme-widget.json");
        assert!(record_path.is_file());
        let record: RegistryExtension =
            serde_json::from_str(&std::fs::read_to_string(&record_path).unwrap()).unwrap();
        assert_eq!(record.slug, "acme-widget");
        assert_eq!(record.priority, 54);
        assert_eq!(record.capabilities, vec!["image_grid", "detection"]);
        assert_eq!(record.host_patterns, vec!["example.com"]);
        assert_eq!(record.secret_fields, vec!["byok_api_key"]);
        assert_eq!(record.bundle_patches.len(), 0);
        assert_eq!(record.maintainer.as_deref(), Some("usemanusai"));
        assert_eq!(record.min_uc_version.as_deref(), Some("2.0.0"));

        let index = load_index_file(&repo.join("registry/index.json")).unwrap();
        assert_eq!(index.count, 2);
        assert_eq!(index.extensions[0].slug, "seed-record");
        assert_eq!(index.extensions[1].slug, "acme-widget");
        assert_eq!(index.extensions[1].priority, 54);
        let index_raw = std::fs::read_to_string(repo.join("registry/index.json")).unwrap();
        assert_eq!(
            index_raw,
            canonical_json(&serde_json::to_value(&index).unwrap())
        );
        let readme = std::fs::read_to_string(repo.join("README.md")).unwrap();
        assert!(
            readme.contains("| `acme-widget` | Acme Widget | `1.0.0` | solver | 54 |"),
            "{readme}"
        );
        assert!(readme.contains("Two records: two `local`."), "{readme}");
        assert!(readme.ends_with("## Contributing\n"));

        // The session records the registration and the history file exists.
        let saved = workspace.load_session().unwrap();
        assert_eq!(saved.status, "registered");
        assert_eq!(saved.priority, Some(54));
        assert_eq!(saved.promoted_policy.as_deref(), Some("policy-default"));
        assert_eq!(saved.events.len(), 1);
        assert_eq!(saved.events[0]["event"], "register");
        assert!(workspace.record_path().is_file());
        let history: Value =
            serde_json::from_str(&std::fs::read_to_string(workspace.registration_path()).unwrap())
                .unwrap();
        assert_eq!(history["events"][0]["event"], "register");
    }

    #[test]
    fn registration_refuses_before_the_gates_pass() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("ws"));
        workspace.create_dirs().unwrap();
        let mut current = session();
        workspace.save_session(&current).unwrap();
        let repo = dir.path().join("uc-solver-registry");
        write_repo(&repo, &[sample_record("seed-record", "Seed Record", 50)]);
        let input = RegisterInput {
            registry_dir: Some(repo.display().to_string()),
            ..RegisterInput::default()
        };

        // No extension yet: validation fails first.
        let error = register_extension(&workspace, &mut current, &input)
            .unwrap_err()
            .to_string();
        assert!(error.contains("does not validate"), "{error}");

        // Valid extension, but no promoted policy.
        write_valid_extension(&workspace);
        let error = register_extension(&workspace, &mut current, &input)
            .unwrap_err()
            .to_string();
        assert!(error.contains("no policy is promoted"), "{error}");

        // Promoted policy, but too few trials.
        let at = now_rfc3339();
        let mut store = PolicyStore::load(&workspace.policies_path()).unwrap();
        store.ensure_default(&at);
        store.policies[0].status = "promoted".into();
        store.promoted = Some("policy-default".into());
        store.save(&workspace.policies_path()).unwrap();
        for index in 0..5 {
            workspace
                .append_jsonl(
                    &workspace.trials_path(),
                    &json!({
                        "id": format!("trial-{:04}", index + 1),
                        "version": "1.0.0",
                        "policy_id": "policy-default",
                        "success": true,
                    }),
                )
                .unwrap();
        }
        let error = register_extension(&workspace, &mut current, &input)
            .unwrap_err()
            .to_string();
        assert!(error.contains("live trial gate has not passed"), "{error}");
        assert!(error.contains("5 more live trial(s) needed"), "{error}");
        assert!(!repo.join("registry/extensions/acme-widget.json").exists());
        assert!(!workspace.record_path().exists());
    }

    #[test]
    fn registering_into_an_index_merges_and_validates() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("ws"));
        workspace.create_dirs().unwrap();
        let mut current = session();
        workspace.save_session(&current).unwrap();
        write_valid_extension(&workspace);
        let at = now_rfc3339();
        let mut store = PolicyStore::load(&workspace.policies_path()).unwrap();
        store.ensure_default(&at);
        store.policies[0].status = "promoted".into();
        store.promoted = Some("policy-default".into());
        store.save(&workspace.policies_path()).unwrap();
        for index in 0..10 {
            workspace
                .append_jsonl(
                    &workspace.trials_path(),
                    &json!({
                        "id": format!("trial-{:04}", index + 1),
                        "version": "1.0.0",
                        "policy_id": "policy-default",
                        "success": true,
                    }),
                )
                .unwrap();
        }
        let index_path = dir.path().join("index.json");
        let seed = compose_index(
            &[sample_record("seed-record", "Seed Record", 50)],
            "2027-01-01T00:00:00Z",
        );
        std::fs::write(
            &index_path,
            canonical_json(&serde_json::to_value(&seed).unwrap()),
        )
        .unwrap();
        let result = register_extension(
            &workspace,
            &mut current,
            &RegisterInput {
                registry_index: Some(index_path.display().to_string()),
                ..RegisterInput::default()
            },
        )
        .expect("register");
        assert_eq!(result["registry"]["kind"], "index");
        assert_eq!(result["registry"]["merged"], true);
        assert_eq!(result["registry"]["count"], 2);
        assert_eq!(result["record"]["priority"], 54);
        let merged = load_index_file(&index_path).unwrap();
        assert_eq!(merged.count, 2);
        assert_eq!(merged.extensions[1].slug, "acme-widget");
        assert_eq!(merged.extensions[1].priority, 54);

        // Registering the same slug again is refused until it is rolled back.
        let error = register_extension(
            &workspace,
            &mut current,
            &RegisterInput {
                registry_index: Some(index_path.display().to_string()),
                ..RegisterInput::default()
            },
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("already registered"), "{error}");
    }

    #[test]
    fn rollback_removes_the_record_from_the_repo_and_the_readme() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("ws"));
        workspace.create_dirs().unwrap();
        let mut current = session();
        workspace.save_session(&current).unwrap();
        write_valid_extension(&workspace);
        let at = now_rfc3339();
        let mut store = PolicyStore::load(&workspace.policies_path()).unwrap();
        store.ensure_default(&at);
        store.policies[0].status = "promoted".into();
        store.promoted = Some("policy-default".into());
        store.save(&workspace.policies_path()).unwrap();
        for index in 0..10 {
            workspace
                .append_jsonl(
                    &workspace.trials_path(),
                    &json!({
                        "id": format!("trial-{:04}", index + 1),
                        "version": "1.0.0",
                        "policy_id": "policy-default",
                        "success": index < 9,
                    }),
                )
                .unwrap();
        }
        let repo = dir.path().join("uc-solver-registry");
        write_repo(&repo, &[sample_record("seed-record", "Seed Record", 50)]);
        register_extension(
            &workspace,
            &mut current,
            &RegisterInput {
                registry_dir: Some(repo.display().to_string()),
                ..RegisterInput::default()
            },
        )
        .unwrap();
        assert!(repo.join("registry/extensions/acme-widget.json").is_file());

        // Rollback without repeating the target reuses the recorded target.
        let result = rollback_extension(
            &workspace,
            &mut current,
            None,
            None,
            Some("regression found"),
        )
        .expect("rollback");
        assert_eq!(result["rolled_back"], true);
        assert_eq!(result["registry"]["count"], 1);
        assert_eq!(result["registry"]["removed"], true);
        assert!(!repo.join("registry/extensions/acme-widget.json").exists());
        let index = load_index_file(&repo.join("registry/index.json")).unwrap();
        assert_eq!(index.count, 1);
        assert_eq!(index.extensions[0].slug, "seed-record");
        let readme = std::fs::read_to_string(repo.join("README.md")).unwrap();
        assert!(!readme.contains("acme-widget"), "{readme}");
        assert!(readme.contains("One record: one `local`."), "{readme}");
        assert!(readme.contains("| `seed-record` |"), "{readme}");

        let saved = workspace.load_session().unwrap();
        assert_eq!(saved.status, "rolled_back");
        assert_eq!(saved.events.len(), 2);
        assert_eq!(saved.events[1]["event"], "rollback");
        assert!(
            workspace.record_path().is_file(),
            "the record file is kept for reference"
        );
        assert!(workspace.extension_dir().join("manifest.json").is_file());

        // Rolling back again finds nothing to remove.
        let error = rollback_extension(&workspace, &mut current, None, None, None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("nothing to roll back"), "{error}");
    }

    #[test]
    fn rollback_removes_the_record_from_an_index() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("ws"));
        workspace.create_dirs().unwrap();
        let mut current = session();
        workspace.save_session(&current).unwrap();
        write_valid_extension(&workspace);
        let at = now_rfc3339();
        let mut store = PolicyStore::load(&workspace.policies_path()).unwrap();
        store.ensure_default(&at);
        store.policies[0].status = "promoted".into();
        store.promoted = Some("policy-default".into());
        store.save(&workspace.policies_path()).unwrap();
        for index in 0..10 {
            workspace
                .append_jsonl(
                    &workspace.trials_path(),
                    &json!({
                        "id": format!("trial-{:04}", index + 1),
                        "version": "1.0.0",
                        "policy_id": "policy-default",
                        "success": true,
                    }),
                )
                .unwrap();
        }
        let index_path = dir.path().join("index.json");
        let seed = compose_index(
            &[sample_record("seed-record", "Seed Record", 50)],
            "2027-01-01T00:00:00Z",
        );
        std::fs::write(
            &index_path,
            canonical_json(&serde_json::to_value(&seed).unwrap()),
        )
        .unwrap();
        register_extension(
            &workspace,
            &mut current,
            &RegisterInput {
                registry_index: Some(index_path.display().to_string()),
                ..RegisterInput::default()
            },
        )
        .unwrap();
        let result = rollback_extension(
            &workspace,
            &mut current,
            Some(index_path.to_str().unwrap()),
            None,
            Some("test"),
        )
        .expect("rollback");
        assert_eq!(result["registry"]["count"], 1);
        let index = load_index_file(&index_path).unwrap();
        assert_eq!(index.count, 1);
        assert_eq!(index.extensions[0].slug, "seed-record");
    }

    #[test]
    fn artifact_sources_are_pinned_to_the_package_digest() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("ws"));
        workspace.create_dirs().unwrap();
        let mut current = session();
        workspace.save_session(&current).unwrap();
        write_valid_extension(&workspace);
        let package =
            crate::tools::extension_forge::package::package_extension(&workspace, &mut current)
                .unwrap();
        let record = build_record(
            &workspace,
            &current,
            &package,
            44,
            "Hosted archive.",
            Some("https://example.com/acme-widget-1.0.0.zip"),
        )
        .unwrap();
        match record.source {
            RegistrySource::Artifact {
                url,
                sha256,
                format,
                size_bytes,
            } => {
                assert_eq!(url, "https://example.com/acme-widget-1.0.0.zip");
                assert_eq!(sha256, package["sha256"].as_str().unwrap());
                assert_eq!(format, ArtifactFormat::Zip);
                assert_eq!(size_bytes, package["size_bytes"].as_u64());
            }
            other => panic!("expected an artifact source, got {other:?}"),
        }
        let error = build_record(
            &workspace,
            &current,
            &package,
            44,
            "Hosted archive.",
            Some("http://example.com/acme-widget-1.0.0.zip"),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("https://"), "{error}");
        let long_notes = "x".repeat(601);
        let error = build_record(&workspace, &current, &package, 44, &long_notes, None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("1-600 characters"), "{error}");
    }
}
