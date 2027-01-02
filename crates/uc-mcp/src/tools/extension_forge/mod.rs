//! `mcp_uc_autonomous_captcha_extension_forge` — the
//! `autonomous-captcha-extension-forge` capability as an MCP tool.
//!
//! The tool is a trigger and a laboratory, not a template generator. When a
//! CAPTCHA family no catalogue record covers turns up, the AI that discovered
//! it calls `trigger`: the tool returns the `autonomous-captcha-extension-forge`
//! SKILL.md (plus the related `autonomous-reinforcement-learning`,
//! `autonomous-rea-full-capture` and `autonomous-challenge-forge` skills) and
//! creates a workspace. The discovering AI designs and writes the Manifest V3
//! extension itself in `extension/`, guided by the skill and by the real data
//! this tool records:
//!
//! * `capture` — live REA page evidence from the headful Chrome session
//!   (snapshot, HAR, API inventory, OpenAPI, screenshots) under `evidence/`;
//! * `ocr` — readings from the existing local OCR tier and its shipped
//!   11-judge panel (plus the 8-judge confirming panel), stored under
//!   `ocr/readings.jsonl` with votes, share, agreement and the candidate
//!   shortlist;
//! * `sample` — real observations recorded into the reinforcement-learning
//!   corpus: outcome, verdict class, timing, arithmetic check, reward,
//!   visual-signature cluster (dHash/aHash of every screenshot) and the linked
//!   OCR reading, under `knowledge/samples.jsonl` and `knowledge/visuals.json`;
//! * `evaluate` — policy candidates over the OCR gate, math check, timing,
//!   interaction and verdict vocabulary, replayed over the real samples with an
//!   offline gate, written to `knowledge/policies.json` and
//!   `knowledge/replay.json`;
//! * `trial` — live canary trials for the current version and policy; a policy
//!   is promoted only when its offline gate passed and its live trials are
//!   proven (at least 10 trials at 80% or better, i.e. ~8/10);
//! * `validate` and `package` — static Manifest V3 validation of the AI's
//!   extension (real PNG icons, referenced files, no remote code or embedded
//!   credentials, catalogue-valid session metadata) and a deterministic zip
//!   with a pinned SHA-256;
//! * `register` and `rollback` — admission into the existing Google Chrome
//!   Extensions catalogue (`usemanusai/uc-solver-registry`) only after
//!   validation passes, a policy is promoted and the live trial gate is
//!   proven; the record is written to `registry/extensions/<slug>.json`, the
//!   index is rebuilt and the README records table refreshed exactly like
//!   `npm run build`.
//!
//! The workspace layout is documented on [`workspace`].

mod evidence;
mod knowledge;
mod ocr;
mod package;
mod policy;
mod registry;
mod rl;
mod skill;
mod trials;
mod validate;
mod visual;
mod workspace;

use std::collections::BTreeSet;
use std::path::PathBuf;

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

use uc_env::solvers::SolverCapability;

use crate::error::{ToolResult, UcMcpError};
use crate::state::ServerState;

use knowledge::{knowledge_summary, record_sample, ForgeSampleInput};
use policy::{create_or_update_policy, evaluate_policies, ForgePolicyInput, PolicyStore};
use registry::{register_extension, rollback_extension, RegisterInput};
use skill::{skills_dir_from_env, trigger_json};
use trials::{
    load_trials, record_trial, trial_gate, ForgeTrialInput, MIN_SUCCESS_RATE, MIN_TRIALS,
};
use validate::{validate_extension, ValidationReport};
use workspace::{
    capability_vocabulary, now_rfc3339, resolve_family, secret_field_vocabulary, title_from_slug,
    validate_capabilities, validate_host_patterns, validate_secret_fields, validate_slug,
    validate_version, workspace_json, FamilySpec, ForgeSession, ForgeWorkspace,
};

pub use package::package_extension;
pub use registry::RegistryTarget;

/// Name of the tool as registered on the MCP server.
pub const TOOL_NAME: &str = "mcp_uc_autonomous_captcha_extension_forge";

/// The ordered workflow the skill teaches and the tool dispatches.
pub const FORGE_WORKFLOW: [&str; 11] = [
    "trigger", "capture", "ocr", "sample", "evaluate", "trial", "validate", "package", "register",
    "rollback", "status",
];

/// One tool action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ForgeAction {
    /// Serve the SKILL.md trigger, create or load the workspace, and report
    /// catalogue coverage for the family.
    #[default]
    Trigger,
    /// Report the session, the RL knowledge summary and every registration
    /// gate.
    Status,
    /// Capture live REA page evidence (snapshot, HAR, API, OpenAPI and a
    /// headful screenshot) from the current Chrome session.
    Capture,
    /// Run the local OCR tier with its judge panel on screenshots and record
    /// every reading.
    Ocr,
    /// Record one real observation into the RL corpus (outcome, verdict,
    /// timing, arithmetic check, reward, visual cluster, OCR link).
    Sample,
    /// Create or update a policy candidate and replay every policy over the
    /// real samples.
    Evaluate,
    /// Record one live canary trial for the current version; proven trials
    /// promote the policy.
    Trial,
    /// Validate the extension the discovering AI wrote.
    Validate,
    /// Package the validated extension into a deterministic zip with a pinned
    /// SHA-256.
    Package,
    /// Register the proven extension into the Google Chrome Extensions
    /// catalogue (`registry_dir` or `registry_index`).
    Register,
    /// Remove a registered record from the catalogue.
    Rollback,
}

impl ForgeAction {
    /// Wire name of the action.
    pub fn as_str(&self) -> &'static str {
        match self {
            ForgeAction::Trigger => "trigger",
            ForgeAction::Status => "status",
            ForgeAction::Capture => "capture",
            ForgeAction::Ocr => "ocr",
            ForgeAction::Sample => "sample",
            ForgeAction::Evaluate => "evaluate",
            ForgeAction::Trial => "trial",
            ForgeAction::Validate => "validate",
            ForgeAction::Package => "package",
            ForgeAction::Register => "register",
            ForgeAction::Rollback => "rollback",
        }
    }
}

fn default_true() -> bool {
    true
}

/// Arguments for `mcp_uc_autonomous_captcha_extension_forge`.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct ForgeCaptchaExtensionArgs {
    /// Action to run: `trigger` (default; serves the SKILL.md and opens the
    /// workspace), `status`, `capture`, `ocr`, `sample`, `evaluate`, `trial`,
    /// `validate`, `package`, `register` or `rollback`.
    #[serde(default)]
    pub action: ForgeAction,
    /// Kebab-case extension slug: the workspace directory name, the record
    /// slug and the archive name. Required for `trigger` unless
    /// `workspace_dir` names an existing session.
    #[serde(default)]
    pub slug: Option<String>,
    /// CAPTCHA family: a uc-captcha kind or alias (`image_grid`, `image_text`,
    /// `numeric`, `math`, `slider`, `rotate`, `image_point`, `click_order`,
    /// `audio`, `recaptcha_v2`, `recaptcha_v3`, `hcaptcha`, `turnstile`,
    /// `geetest`, `funcaptcha`), `auto`, or the name of a new family. Required
    /// to start a new session; a re-trigger may omit it to keep the family.
    #[serde(default)]
    pub captcha_kind: Option<String>,
    /// Display name; defaults to the slug in title case.
    #[serde(default)]
    pub name: Option<String>,
    /// Extension version (default `1.0.0`); must match `manifest.json`.
    #[serde(default)]
    pub version: Option<String>,
    /// One-line description stored on the session.
    #[serde(default)]
    pub description: Option<String>,
    /// Bare host suffixes the extension is scoped to (`example.com`,
    /// `*.example.com`); empty means every host.
    #[serde(default)]
    pub host_patterns: Vec<String>,
    /// Catalogue capabilities the extension claims (`image_grid`,
    /// `image_text`, `numeric_text`, `slider`, `recaptcha`, `hcaptcha`,
    /// `turnstile`, `detection`, `site_autofill`). Defaults to the capability
    /// the known family requires plus `detection`.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Operator secret fields the extension reads at run time
    /// (`byok_provider`, `byok_api_key`, `byok_model`, `byok_base_url`,
    /// `gemini_api_key`, `cloud_vision_api_key`, `custom_model`).
    #[serde(default)]
    pub secret_fields: Vec<String>,
    /// Rotation priority 0-1000; defaults at registration to the next free
    /// even slot after the catalogue.
    #[serde(default)]
    pub priority: Option<u16>,
    /// Explicit workspace directory; defaults to `<forge_root>/<slug>`.
    #[serde(default)]
    pub workspace_dir: Option<String>,
    /// Browser session id (`mcp_uc_browser_launch`) for `capture` and the
    /// trigger auto-capture; defaults to the most recent live session.
    #[serde(default)]
    pub session_id: Option<String>,
    /// URL to navigate the session to before capturing.
    #[serde(default)]
    pub target_url: Option<String>,
    /// Capture the full scrollable page instead of the viewport.
    #[serde(default)]
    pub full_page: bool,
    /// Screenshots to read with the local OCR tier (absolute or workspace
    /// relative); empty reads every captured screenshot.
    #[serde(default)]
    pub images: Vec<String>,
    /// Previous answers passed to the OCR judges for context.
    #[serde(default)]
    pub previous_answers: Vec<String>,
    /// Directory holding skill folders; defaults to the compiled-in skills
    /// (or `UC_FORGE_SKILLS_DIR` when set).
    #[serde(default)]
    pub skills_dir: Option<String>,
    /// Include the full text of the related skills in the trigger response
    /// (default false: their names, descriptions and digests are returned).
    #[serde(default)]
    pub include_related_skills: bool,
    /// Auto-capture live evidence during `trigger` when a browser session is
    /// given or already live (default true).
    #[serde(default = "default_true")]
    pub capture_on_trigger: bool,
    /// Real observation for `sample`.
    #[serde(default)]
    pub sample: Option<ForgeSampleInput>,
    /// Policy candidate for `evaluate`.
    #[serde(default)]
    pub policy: Option<ForgePolicyInput>,
    /// Live canary trial for `trial`.
    #[serde(default)]
    pub trial: Option<ForgeTrialInput>,
    /// Path of a local uc-solver-registry `index.json` to merge into.
    #[serde(default)]
    pub registry_index: Option<String>,
    /// Path of a `uc-solver-registry` checkout: writes
    /// `registry/extensions/<slug>.json`, rebuilds `registry/index.json` and
    /// refreshes the README records table.
    #[serde(default)]
    pub registry_dir: Option<String>,
    /// Hosted https:// URL of the packaged zip; makes the record an `artifact`
    /// source pinned to the package SHA-256 instead of a `local` source.
    #[serde(default)]
    pub artifact_url: Option<String>,
    /// Operator-facing notes for the record (1-600 characters).
    #[serde(default)]
    pub notes: Option<String>,
    /// Why the action is taken (recorded in the registration history).
    #[serde(default)]
    pub reason: Option<String>,
}

impl Default for ForgeCaptchaExtensionArgs {
    fn default() -> Self {
        ForgeCaptchaExtensionArgs {
            action: ForgeAction::Trigger,
            slug: None,
            captcha_kind: None,
            name: None,
            version: None,
            description: None,
            host_patterns: Vec::new(),
            capabilities: Vec::new(),
            secret_fields: Vec::new(),
            priority: None,
            workspace_dir: None,
            session_id: None,
            target_url: None,
            full_page: false,
            images: Vec::new(),
            previous_answers: Vec::new(),
            skills_dir: None,
            include_related_skills: false,
            capture_on_trigger: true,
            sample: None,
            policy: None,
            trial: None,
            registry_index: None,
            registry_dir: None,
            artifact_url: None,
            notes: None,
            reason: None,
        }
    }
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// Resolve the workspace for actions that need an existing session.
fn resolve_workspace(
    state: &ServerState,
    slug: Option<&str>,
    workspace_dir: Option<&str>,
) -> ToolResult<ForgeWorkspace> {
    if let Some(dir) = non_empty(workspace_dir) {
        return Ok(ForgeWorkspace::open(PathBuf::from(dir)));
    }
    if let Some(slug) = non_empty(slug) {
        validate_slug(slug)?;
        return Ok(ForgeWorkspace::open(state.config.forge_root.join(slug)));
    }
    let root = &state.config.forge_root;
    let mut sessions: Vec<String> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && path.join(workspace::SESSION_FILE).is_file() {
                if let Some(name) = path.file_name().and_then(|value| value.to_str()) {
                    sessions.push(name.to_string());
                }
            }
        }
    }
    sessions.sort();
    match sessions.len() {
        0 => Err(UcMcpError::InvalidArgument(format!(
            "no forge session exists under {}; call action \"trigger\" with captcha_kind and slug first",
            root.display()
        ))),
        1 => Ok(ForgeWorkspace::open(root.join(&sessions[0]))),
        _ => Err(UcMcpError::InvalidArgument(format!(
            "multiple forge sessions exist under {} ({}); pass slug or workspace_dir to pick one",
            root.display(),
            sessions.join(", ")
        ))),
    }
}

fn family_json(spec: &FamilySpec) -> Value {
    json!({
        "source": spec.source,
        "family": spec.family,
        "canonical_kind": spec.canonical_kind,
        "known": spec.known,
        "required_capability": spec.required_capability,
    })
}

/// Coverage of the CAPTCHA family in the solver catalogue: which records
/// already claim the capability the family needs.
async fn catalogue_coverage(spec: &FamilySpec) -> Value {
    #[cfg(not(test))]
    let install = if uc_env::registry::is_installed() {
        json!({"attempted": false, "ok": true, "already_installed": true})
    } else {
        match uc_env::registry::install_configured_async().await {
            Ok(count) => json!({"attempted": true, "ok": true, "records": count}),
            Err(error) => json!({"attempted": true, "ok": false, "error": error.to_string()}),
        }
    };
    #[cfg(test)]
    let install =
        json!({"attempted": false, "ok": true, "reason": "unit tests use the built-in catalogue"});
    let catalogue = uc_env::registry::catalogue();
    let wanted = spec
        .required_capability
        .as_deref()
        .and_then(SolverCapability::parse);
    let mut records = Vec::new();
    if let Some(capability) = wanted {
        for solver in &catalogue {
            if solver.detection_only() || !solver.supports(capability) {
                continue;
            }
            let source = if solver.is_local() {
                "local"
            } else if solver.is_artifact() {
                "artifact"
            } else {
                "store"
            };
            records.push(json!({
                "slug": solver.slug,
                "name": solver.name,
                "version": solver.version,
                "priority": solver.priority,
                "capabilities": solver.capabilities.iter().map(|value| value.label()).collect::<Vec<_>>(),
                "host_patterns": solver.host_patterns,
                "source": source,
                "notes": solver.notes,
            }));
        }
    }
    let note = if spec.required_capability.is_none() {
        "no catalogue capability maps to this family; the discovering AI defines the extension and the capabilities it claims"
    } else if records.is_empty() {
        "no catalogue record claims the capability this family needs: the forge develops a new extension"
    } else {
        "catalogue records already claim the capability this family needs; the forged extension adds the discovered host-specific handling and enters the catalogue only when its live trials are proven"
    };
    json!({
        "family": spec.family,
        "known_family": spec.known,
        "required_capability": spec.required_capability,
        "catalogue_total": catalogue.len(),
        "registry_installed": uc_env::registry::is_installed(),
        "registry_install": install,
        "records_covering_family": records.len(),
        "records": records,
        "note": note,
    })
}

fn next_priority_preview() -> Value {
    let used: BTreeSet<u16> = uc_env::registry::catalogue()
        .iter()
        .map(|solver| solver.priority)
        .collect();
    json!({
        "next_even_slot": registry::next_priority(&used),
        "used_priorities": used,
        "note": "preview from the loaded catalogue; registration computes the actual slot against the target registry (registry_dir or registry_index) and the built-in records",
    })
}

fn gates_json() -> Value {
    json!({
        "registration": {
            "validation": "action \"validate\" must report valid: true (Manifest V3, referenced files exist, real PNG icons, no remote code or embedded credentials, catalogue-valid session metadata)",
            "promoted_policy": "a policy must be promoted by action \"evaluate\" after its offline gate passed and its live trials are proven",
            "live_trials": {
                "min_trials": MIN_TRIALS,
                "min_success_rate": MIN_SUCCESS_RATE,
                "policy": "trials count for the session's current version and the promoted policy; contradictory trials are rejected",
            },
        },
        "catalogue": "usemanusai/uc-solver-registry (the Google Chrome Extensions catalogue)",
    })
}

fn session_summary(session: &ForgeSession) -> Value {
    json!({
        "slug": session.slug,
        "family": session.family,
        "name": session.name,
        "version": session.version,
        "status": session.status,
        "priority": session.priority,
        "samples": session.samples,
        "trials": session.trials,
        "policies": session.policies,
        "promoted_policy": session.promoted_policy,
    })
}

async fn run_trigger(state: &ServerState, args: &ForgeCaptchaExtensionArgs) -> ToolResult<Value> {
    let slug_arg = non_empty(args.slug.as_deref());
    let workspace = if let Some(dir) = non_empty(args.workspace_dir.as_deref()) {
        ForgeWorkspace::open(PathBuf::from(dir))
    } else if let Some(slug) = slug_arg {
        validate_slug(slug)?;
        ForgeWorkspace::open(state.config.forge_root.join(slug))
    } else {
        return Err(UcMcpError::InvalidArgument(
            "slug is required for action \"trigger\" (kebab-case extension slug, 2-64 characters); alternatively pass workspace_dir of an existing session"
                .to_string(),
        ));
    };
    workspace.create_dirs()?;
    let existing = if workspace.has_session() {
        Some(workspace.load_session()?)
    } else {
        None
    };
    let slug = match slug_arg {
        Some(slug) => slug.to_string(),
        None => match &existing {
            Some(session) => session.slug.clone(),
            None => {
                let name = workspace
                    .root()
                    .file_name()
                    .and_then(|value| value.to_str())
                    .unwrap_or("");
                validate_slug(name)?;
                name.to_string()
            }
        },
    };
    validate_slug(&slug)?;
    let at = now_rfc3339();

    // Validate every caller-supplied field before creating anything.
    let version_arg = non_empty(args.version.as_deref());
    if let Some(version) = version_arg {
        validate_version(version)?;
    }
    if let Some(name) = non_empty(args.name.as_deref()) {
        if name.chars().count() > 160 {
            return Err(UcMcpError::InvalidArgument(
                "name must be 160 characters or fewer".to_string(),
            ));
        }
    }
    if !args.host_patterns.is_empty() {
        validate_host_patterns(&args.host_patterns)?;
    }
    if !args.capabilities.is_empty() {
        validate_capabilities(&args.capabilities)?;
    }
    if !args.secret_fields.is_empty() {
        validate_secret_fields(&args.secret_fields)?;
    }
    if let Some(priority) = args.priority {
        if priority > registry::MAX_PRIORITY {
            return Err(UcMcpError::InvalidArgument(format!(
                "priority {priority} is outside the catalogue range 0-{}",
                registry::MAX_PRIORITY
            )));
        }
    }

    let skills_dir = non_empty(args.skills_dir.as_deref())
        .map(PathBuf::from)
        .or_else(skills_dir_from_env);
    let (forge_skill, payload) = trigger_json(skills_dir.as_deref(), args.include_related_skills);

    let family_arg = non_empty(args.captcha_kind.as_deref());
    let spec = match family_arg {
        Some(raw) => Some(resolve_family(raw)?),
        None => None,
    };

    let mut session = match existing {
        Some(mut current) => {
            if let Some(spec) = &spec {
                if spec.family != current.family {
                    return Err(UcMcpError::InvalidArgument(format!(
                        "slug '{slug}' already belongs to the `{}` family; choose a new slug for the `{}` family",
                        current.family, spec.family
                    )));
                }
                current.family_source = spec.source.clone();
            }
            if let Some(name) = non_empty(args.name.as_deref()) {
                current.name = name.to_string();
            }
            if let Some(version) = version_arg {
                if version != current.version && current.status == "registered" {
                    current.status = "triggered".to_string();
                }
                current.version = version.to_string();
            }
            if let Some(description) = non_empty(args.description.as_deref()) {
                current.description = description.to_string();
            }
            if !args.host_patterns.is_empty() {
                current.host_patterns = args
                    .host_patterns
                    .iter()
                    .map(|host| host.trim().to_ascii_lowercase())
                    .collect();
            }
            if !args.capabilities.is_empty() {
                current.capabilities = args.capabilities.clone();
            }
            if !args.secret_fields.is_empty() {
                current.secret_fields = args.secret_fields.clone();
            }
            if let Some(priority) = args.priority {
                current.priority = Some(priority);
            }
            current
        }
        None => {
            let Some(spec) = &spec else {
                return Err(UcMcpError::InvalidArgument(format!(
                    "captcha_kind is required to start a new forge session for '{slug}': pass a uc-captcha kind (image_grid, image_text, numeric, math, slider, rotate, image_point, click_order, audio, recaptcha_v2, recaptcha_v3, hcaptcha, turnstile, geetest, funcaptcha), `auto`, or the name of the new family"
                )));
            };
            let name = non_empty(args.name.as_deref())
                .map(str::to_string)
                .unwrap_or_else(|| title_from_slug(&slug));
            let version = version_arg.unwrap_or("1.0.0").to_string();
            let description = non_empty(args.description.as_deref())
                .map(str::to_string)
                .unwrap_or_else(|| format!("Solves the `{}` CAPTCHA challenge.", spec.family));
            let capabilities = if !args.capabilities.is_empty() {
                args.capabilities.clone()
            } else if let Some(required) = spec.required_capability.as_deref() {
                vec![required.to_string(), "detection".to_string()]
            } else {
                Vec::new()
            };
            let host_patterns = args
                .host_patterns
                .iter()
                .map(|host| host.trim().to_ascii_lowercase())
                .collect();
            ForgeSession {
                schema_version: workspace::SESSION_SCHEMA_VERSION,
                slug: slug.clone(),
                family: spec.family.clone(),
                family_source: spec.source.clone(),
                canonical_kind: spec.canonical_kind.clone(),
                family_known: spec.known,
                name,
                version,
                description,
                host_patterns,
                capabilities,
                secret_fields: args.secret_fields.clone(),
                priority: args.priority,
                status: "triggered".to_string(),
                skill_sha256: forge_skill.sha256.clone(),
                created_at: at.clone(),
                updated_at: at.clone(),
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
            }
        }
    };
    session.skill_sha256 = forge_skill.sha256.clone();
    session.updated_at = at.clone();
    workspace.save_session(&session)?;

    let spec_for_coverage = spec.clone().unwrap_or_else(|| FamilySpec {
        source: session.family_source.clone(),
        family: session.family.clone(),
        canonical_kind: session.canonical_kind.clone(),
        required_capability: session
            .canonical_kind
            .as_deref()
            .and_then(uc_captcha::puzzle::required_capability)
            .map(str::to_string),
        known: session.family_known,
    });
    let coverage = catalogue_coverage(&spec_for_coverage).await;

    // Auto-capture live evidence when a browser session is named or live.
    let browser_session = non_empty(args.session_id.as_deref());
    let capture = if args.capture_on_trigger
        && (browser_session.is_some() || state.sessions.len().await > 0)
    {
        match evidence::capture_evidence(
            state,
            &workspace,
            browser_session,
            non_empty(args.target_url.as_deref()),
            args.full_page,
        )
        .await
        {
            Ok(summary) => {
                session.evidence = Some(summary.clone());
                session.updated_at = now_rfc3339();
                workspace.save_session(&session)?;
                json!({
                    "attempted": true,
                    "ok": true,
                    "url": summary["url"],
                    "challenge_stage": summary["challenge_stage"],
                    "screenshots": summary["screenshots"],
                    "summary_path": workspace.evidence_dir().join(evidence::SUMMARY_FILE).display().to_string(),
                })
            }
            Err(error) => json!({
                "attempted": true,
                "ok": false,
                "error": error.to_string(),
                "hint": "keep a headful Chrome session live with mcp_uc_browser_launch, navigate to the challenge, then call action \"capture\" with its session_id",
            }),
        }
    } else {
        json!({
            "attempted": false,
            "reason": "no live browser session and no session_id given; launch one with mcp_uc_browser_launch, open the challenge, then call action \"capture\"",
        })
    };

    // Auto-OCR when images are given.
    let ocr = if !args.images.is_empty() {
        let result = ocr::run_ocr(&workspace, &args.images, &args.previous_answers)?;
        session = workspace.load_session()?;
        Some(result)
    } else {
        None
    };

    let mut response = json!({
        "action": "trigger",
        "trigger": payload["trigger"],
        "skill": payload["skill"],
        "session": session.to_json(),
        "workspace": workspace_json(&workspace),
        "family": family_json(&spec_for_coverage),
        "catalogue": coverage,
        "priority_preview": next_priority_preview(),
        "vocabularies": {
            "capabilities": capability_vocabulary(),
            "secret_fields": secret_field_vocabulary(),
        },
        "workflow": FORGE_WORKFLOW,
        "gates": gates_json(),
        "capture": capture,
        "ocr": ocr,
        "next_steps": [
            format!("Read the returned SKILL.md and follow it: you are the AI that discovered this CAPTCHA family, so you design and write the extension in {}.", workspace.extension_dir().display()),
            "Use action \"capture\" on the live headful Chrome session for real REA evidence (snapshot, HAR, API, OpenAPI, screenshots) and action \"ocr\" for the local OCR judge readings.",
            "Record every real observation with action \"sample\" (outcome, verdict, timing, arithmetic check, screenshot) so the RL corpus, visual-signature map and policy replay learn from it.",
            "Create and evaluate policies with action \"evaluate\", then record live canary trials with action \"trial\" until the promoted policy is proven (~8/10).",
            "Run action \"validate\" and \"package\", then action \"register\" with registry_dir pointing at a uc-solver-registry checkout (or registry_index for a local index.json).",
        ],
    });
    if let Some(object) = response.as_object_mut() {
        // Keep the `ocr` field only when OCR ran, and keep the payload compact.
        if object.get("ocr").map(Value::is_null).unwrap_or(false) {
            object.remove("ocr");
        }
    }
    Ok(response)
}

async fn run_status(state: &ServerState, args: &ForgeCaptchaExtensionArgs) -> ToolResult<Value> {
    let workspace = resolve_workspace(state, args.slug.as_deref(), args.workspace_dir.as_deref())?;
    let session = workspace.load_session()?;
    let validation = validate_extension(&workspace, &session);
    let knowledge = knowledge_summary(&workspace)?;
    let store = PolicyStore::load(&workspace.policies_path())?;
    let trials = load_trials(&workspace)?;
    let promoted = store.promoted.clone();
    let gate = trial_gate(&trials, &session.version, promoted.as_deref());
    let validation_ok = validation.valid();
    let policy_promoted = promoted
        .as_deref()
        .map(|id| {
            store
                .find(id)
                .map(|policy| policy.status == "promoted")
                .unwrap_or(false)
        })
        .unwrap_or(false);
    let trials_proven = gate["gate"]["proven"].as_bool() == Some(true);
    let mut blocking = Vec::new();
    if !validation_ok {
        blocking.push(format!(
            "validation: {} problem(s); run action \"validate\" for the list",
            validation.problems.len()
        ));
    }
    if !policy_promoted {
        blocking.push(
            "policy: no promoted policy yet; record samples, run action \"evaluate\" and prove a policy with live trials"
                .to_string(),
        );
    }
    if !trials_proven {
        blocking.push(format!(
            "trials: {}",
            gate["gate"]["reason"].as_str().unwrap_or("not proven")
        ));
    }
    let policies: Vec<Value> = store
        .policies
        .iter()
        .map(|policy| {
            json!({
                "id": policy.id,
                "name": policy.name,
                "status": policy.status,
                "parent": policy.parent,
                "rollback_to": policy.rollback_to,
                "offline_gate_passed": policy.offline_gate.as_ref().and_then(|gate| gate.get("passed")).cloned().unwrap_or(Value::Bool(false)),
                "trials_proven": policy.trials.as_ref().and_then(|trials| trials.pointer("/gate/proven")).cloned().unwrap_or(Value::Bool(false)),
            })
        })
        .collect();
    Ok(json!({
        "action": "status",
        "session": session.to_json(),
        "summary": session_summary(&session),
        "workspace": workspace_json(&workspace),
        "gates": {
            "validation": {
                "ok": validation_ok,
                "problems": validation.problems,
                "warnings": validation.warnings,
                "files": validation.files.len(),
            },
            "policy": {
                "promoted": policy_promoted,
                "promoted_policy": promoted,
                "policies": policies,
            },
            "trials": gate,
            "ready_to_register": validation_ok && policy_promoted && trials_proven,
            "blocking": blocking,
        },
        "knowledge": knowledge,
        "package": session.package,
        "registration": session.registration,
        "events": session.events,
        "next_steps": if validation_ok && policy_promoted && trials_proven {
            json!([
                "Every gate passed: run action \"package\" if the extension changed, then action \"register\" with registry_dir or registry_index."
            ])
        } else {
            json!(blocking)
        },
    }))
}

async fn run_capture(state: &ServerState, args: &ForgeCaptchaExtensionArgs) -> ToolResult<Value> {
    let workspace = resolve_workspace(state, args.slug.as_deref(), args.workspace_dir.as_deref())?;
    let _session = workspace.load_session()?;
    let summary = evidence::capture_evidence(
        state,
        &workspace,
        non_empty(args.session_id.as_deref()),
        non_empty(args.target_url.as_deref()),
        args.full_page,
    )
    .await?;
    let mut session = workspace.load_session()?;
    session.evidence = Some(summary.clone());
    session.updated_at = now_rfc3339();
    workspace.save_session(&session)?;
    Ok(json!({
        "action": "capture",
        "captured": true,
        "summary": summary,
        "summary_path": workspace.evidence_dir().join(evidence::SUMMARY_FILE).display().to_string(),
        "evidence_dir": workspace.evidence_dir().display().to_string(),
        "note": "the next step is action \"ocr\" on the captured screenshots (or pass their paths in images) so the judge panel readings are linked into the RL samples",
    }))
}

async fn run_ocr(state: &ServerState, args: &ForgeCaptchaExtensionArgs) -> ToolResult<Value> {
    let workspace = resolve_workspace(state, args.slug.as_deref(), args.workspace_dir.as_deref())?;
    let _session = workspace.load_session()?;
    let mut result = ocr::run_ocr(&workspace, &args.images, &args.previous_answers)?;
    if let Some(object) = result.as_object_mut() {
        object.insert("action".to_string(), json!("ocr"));
    }
    Ok(result)
}

async fn run_sample(state: &ServerState, args: &ForgeCaptchaExtensionArgs) -> ToolResult<Value> {
    let workspace = resolve_workspace(state, args.slug.as_deref(), args.workspace_dir.as_deref())?;
    let session = workspace.load_session()?;
    let Some(input) = args.sample.as_ref() else {
        return Err(UcMcpError::InvalidArgument(
            "sample is required for action \"sample\": pass the real observation (outcome, verdict or verdict_code, timing, screenshot, prompt, answer, expected_answer, ...)"
                .to_string(),
        ));
    };
    let sample = record_sample(&workspace, &session, input)?;
    let saved = workspace.load_session()?;
    Ok(json!({
        "action": "sample",
        "recorded": true,
        "sample": sample,
        "summary": session_summary(&saved),
        "knowledge": knowledge_summary(&workspace)?,
    }))
}

async fn run_evaluate(state: &ServerState, args: &ForgeCaptchaExtensionArgs) -> ToolResult<Value> {
    let workspace = resolve_workspace(state, args.slug.as_deref(), args.workspace_dir.as_deref())?;
    let mut session = workspace.load_session()?;
    let policy = match args.policy.as_ref() {
        Some(input) => Some(create_or_update_policy(&workspace, &mut session, input)?),
        None => None,
    };
    let policy_id = policy.as_ref().map(|value| value.id.clone());
    let replay = evaluate_policies(&workspace, &mut session)?;
    workspace.save_session(&session)?;
    let store = PolicyStore::load(&workspace.policies_path())?;
    let updated_policy = policy_id
        .as_deref()
        .and_then(|id| store.find(id))
        .map(|value| value.to_json());
    let policies: Vec<Value> = store
        .policies
        .iter()
        .map(|policy| {
            json!({
                "id": policy.id,
                "name": policy.name,
                "status": policy.status,
                "parent": policy.parent,
                "rollback_to": policy.rollback_to,
                "offline_gate": policy.offline_gate,
                "metrics": policy.metrics,
                "trials": policy.trials,
            })
        })
        .collect();
    Ok(json!({
        "action": "evaluate",
        "policy": updated_policy,
        "replay": replay,
        "promoted": store.promoted,
        "policies": policies,
        "summary": session_summary(&session),
        "knowledge": knowledge_summary(&workspace)?,
        "note": "a policy is promoted when its offline gate passed and its live trials for the current version are proven (~8/10); record trials with action \"trial\"",
    }))
}

async fn run_trial(state: &ServerState, args: &ForgeCaptchaExtensionArgs) -> ToolResult<Value> {
    let workspace = resolve_workspace(state, args.slug.as_deref(), args.workspace_dir.as_deref())?;
    let mut session = workspace.load_session()?;
    let Some(input) = args.trial.as_ref() else {
        return Err(UcMcpError::InvalidArgument(
            "trial is required for action \"trial\": pass the real live attempt (success, verdict or verdict_code, solve_ms, screenshot, url, ...)"
                .to_string(),
        ));
    };
    let mut result = record_trial(&workspace, &mut session, input)?;
    if let Some(object) = result.as_object_mut() {
        object.insert("action".to_string(), json!("trial"));
        object.insert("summary".to_string(), session_summary(&session));
    }
    Ok(result)
}

async fn run_validate(state: &ServerState, args: &ForgeCaptchaExtensionArgs) -> ToolResult<Value> {
    let workspace = resolve_workspace(state, args.slug.as_deref(), args.workspace_dir.as_deref())?;
    let mut session = workspace.load_session()?;
    let report: ValidationReport = validate_extension(&workspace, &session);
    let at = now_rfc3339();
    let mut result = report.to_json();
    if let Some(object) = result.as_object_mut() {
        object.insert("action".to_string(), json!("validate"));
        object.insert(
            "extension_dir".to_string(),
            json!(workspace.extension_dir().display().to_string()),
        );
        object.insert("session_status".to_string(), json!(session.status));
    }
    session.validation = Some(report.to_json());
    session.updated_at = at;
    workspace.save_session(&session)?;
    Ok(result)
}

async fn run_package(state: &ServerState, args: &ForgeCaptchaExtensionArgs) -> ToolResult<Value> {
    let workspace = resolve_workspace(state, args.slug.as_deref(), args.workspace_dir.as_deref())?;
    let mut session = workspace.load_session()?;
    let info = package_extension(&workspace, &mut session)?;
    let mut result = info;
    if let Some(object) = result.as_object_mut() {
        object.insert("action".to_string(), json!("package"));
        object.insert("packaged".to_string(), json!(true));
        object.insert("session_status".to_string(), json!(session.status));
    }
    Ok(result)
}

async fn run_register(state: &ServerState, args: &ForgeCaptchaExtensionArgs) -> ToolResult<Value> {
    let workspace = resolve_workspace(state, args.slug.as_deref(), args.workspace_dir.as_deref())?;
    let mut session = workspace.load_session()?;
    let input = RegisterInput {
        registry_index: args.registry_index.clone(),
        registry_dir: args.registry_dir.clone(),
        artifact_url: args.artifact_url.clone(),
        notes: args.notes.clone(),
        priority: args.priority,
        reason: args.reason.clone(),
    };
    let mut result = register_extension(&workspace, &mut session, &input)?;
    if let Some(object) = result.as_object_mut() {
        object.insert("action".to_string(), json!("register"));
    }
    Ok(result)
}

async fn run_rollback(state: &ServerState, args: &ForgeCaptchaExtensionArgs) -> ToolResult<Value> {
    let workspace = resolve_workspace(state, args.slug.as_deref(), args.workspace_dir.as_deref())?;
    let mut session = workspace.load_session()?;
    let mut result = rollback_extension(
        &workspace,
        &mut session,
        args.registry_index.as_deref(),
        args.registry_dir.as_deref(),
        args.reason.as_deref(),
    )?;
    if let Some(object) = result.as_object_mut() {
        object.insert("action".to_string(), json!("rollback"));
    }
    Ok(result)
}

/// Run one action of the autonomous CAPTCHA extension forge.
pub async fn forge_captcha_extension(
    state: &ServerState,
    args: ForgeCaptchaExtensionArgs,
) -> ToolResult<Value> {
    match args.action {
        ForgeAction::Trigger => run_trigger(state, &args).await,
        ForgeAction::Status => run_status(state, &args).await,
        ForgeAction::Capture => run_capture(state, &args).await,
        ForgeAction::Ocr => run_ocr(state, &args).await,
        ForgeAction::Sample => run_sample(state, &args).await,
        ForgeAction::Evaluate => run_evaluate(state, &args).await,
        ForgeAction::Trial => run_trial(state, &args).await,
        ForgeAction::Validate => run_validate(state, &args).await,
        ForgeAction::Package => run_package(state, &args).await,
        ForgeAction::Register => run_register(state, &args).await,
        ForgeAction::Rollback => run_rollback(state, &args).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::extension_forge::validate::tests_support::write_valid_extension;

    async fn state_in(dir: &std::path::Path) -> std::sync::Arc<ServerState> {
        ServerState::new(crate::config::ServerConfig {
            settings_path: None,
            egress_proxy: None,
            telemetry_db: dir.join("telemetry.sqlite"),
            profile_root: dir.join("profiles"),
            forge_root: dir.join("forge"),
            chrome_binary: None,
            max_sessions: 2,
            tool_timeout: std::time::Duration::from_secs(30),
        })
        .await
        .expect("state")
    }

    fn trigger_args(slug: &str, kind: &str) -> ForgeCaptchaExtensionArgs {
        ForgeCaptchaExtensionArgs {
            action: ForgeAction::Trigger,
            slug: Some(slug.to_string()),
            captcha_kind: Some(kind.to_string()),
            ..ForgeCaptchaExtensionArgs::default()
        }
    }

    #[tokio::test]
    async fn trigger_serves_the_skill_and_creates_the_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path()).await;
        let mut args = trigger_args("acme-widget", "image_grid");
        args.host_patterns = vec!["Example.com".into()];
        args.secret_fields = vec!["byok_api_key".into()];
        let result = forge_captcha_extension(&state, args)
            .await
            .expect("trigger");
        assert_eq!(result["action"], "trigger");
        assert_eq!(result["trigger"]["kind"], "skill");
        assert_eq!(
            result["trigger"]["skill"],
            "autonomous-captcha-extension-forge"
        );
        assert_eq!(
            result["skill"]["name"],
            "autonomous-captcha-extension-forge"
        );
        let content = result["skill"]["content"].as_str().unwrap();
        assert!(content.starts_with("---"));
        assert!(content.contains("autonomous-captcha-extension-forge"));
        assert!(result["skill"]["sha256"].as_str().unwrap().len() == 64);
        assert!(result["skill"]["bytes"].as_u64().unwrap() > 1000);
        let phases = result["skill"]["phases"].as_array().unwrap();
        assert!(phases.len() >= 5, "phases: {phases:?}");
        let related = result["skill"]["related"].as_array().unwrap();
        let related_names: Vec<&str> = related
            .iter()
            .map(|skill| skill["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            related_names,
            vec![
                "autonomous-reinforcement-learning",
                "autonomous-rea-full-capture",
                "autonomous-challenge-forge"
            ]
        );
        assert!(related.iter().all(|skill| skill.get("content").is_none()));

        assert_eq!(result["session"]["slug"], "acme-widget");
        assert_eq!(result["session"]["family"], "image_grid");
        assert_eq!(result["session"]["status"], "triggered");
        assert_eq!(result["session"]["version"], "1.0.0");
        assert_eq!(result["session"]["name"], "Acme Widget");
        assert_eq!(result["session"]["host_patterns"], json!(["example.com"]));
        assert_eq!(
            result["session"]["capabilities"],
            json!(["image_grid", "detection"])
        );
        assert_eq!(result["session"]["secret_fields"], json!(["byok_api_key"]));
        assert_eq!(result["family"]["required_capability"], "image_grid");
        assert_eq!(result["family"]["known"], true);

        let workspace_dir = dir.path().join("forge/acme-widget");
        assert!(workspace_dir.join("session.json").is_file());
        assert!(workspace_dir.join("extension").is_dir());
        assert!(workspace_dir.join("evidence/screenshots").is_dir());
        assert!(workspace_dir.join("knowledge").is_dir());
        assert!(workspace_dir.join("ocr").is_dir());
        assert_eq!(
            result["workspace"]["dir"],
            workspace_dir.display().to_string()
        );

        // Catalogue coverage reports the records that claim image_grid.
        assert!(result["catalogue"]["catalogue_total"].as_u64().unwrap() >= 10);
        let covering: Vec<&str> = result["catalogue"]["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|record| record["slug"].as_str().unwrap())
            .collect();
        assert_eq!(
            covering,
            vec!["captcha-helper"],
            "only captcha-helper claims image_grid"
        );
        assert!(!covering.contains(&"raptor-turnstile"), "{covering:?}");
        assert!(
            result["priority_preview"]["next_even_slot"]
                .as_u64()
                .unwrap()
                >= 44
        );
        assert!(result["vocabularies"]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("image_grid")));
        assert!(result["vocabularies"]["secret_fields"]
            .as_array()
            .unwrap()
            .contains(&json!("byok_api_key")));
        assert_eq!(result["capture"]["attempted"], false);
        assert!(result.get("ocr").is_none());
        assert_eq!(
            result["gates"]["registration"]["live_trials"]["min_trials"],
            10
        );
        assert_eq!(
            result["gates"]["registration"]["live_trials"]["min_success_rate"],
            0.8
        );

        // The skill digest on the session matches the served skill.
        let session = ForgeWorkspace::open(workspace_dir).load_session().unwrap();
        assert_eq!(
            session.skill_sha256,
            result["skill"]["sha256"].as_str().unwrap()
        );
    }

    #[tokio::test]
    async fn trigger_validates_arguments_and_refuses_family_changes() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path()).await;
        let error = forge_captcha_extension(
            &state,
            ForgeCaptchaExtensionArgs {
                action: ForgeAction::Trigger,
                slug: Some("acme-widget".into()),
                ..ForgeCaptchaExtensionArgs::default()
            },
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(error.contains("captcha_kind is required"), "{error}");
        let error = forge_captcha_extension(&state, trigger_args("Bad Slug", "image_grid"))
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("kebab-case"), "{error}");
        forge_captcha_extension(&state, trigger_args("acme-widget", "image_grid"))
            .await
            .expect("first trigger");
        let error = forge_captcha_extension(&state, trigger_args("acme-widget", "slider"))
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("already belongs to the `image_grid` family"),
            "{error}"
        );
        // Re-triggering the same family updates metadata and keeps counters.
        let mut again = trigger_args("acme-widget", "image_grid");
        again.version = Some("1.1.0".into());
        again.name = Some("Acme Widget Pro".into());
        let result = forge_captcha_extension(&state, again)
            .await
            .expect("retrigger");
        assert_eq!(result["session"]["version"], "1.1.0");
        assert_eq!(result["session"]["name"], "Acme Widget Pro");
        assert_eq!(result["session"]["status"], "triggered");
        // Unknown new families are accepted.
        let mut fresh = trigger_args("brand-new", "Fancy New Puzzle");
        fresh.include_related_skills = true;
        let result = forge_captcha_extension(&state, fresh)
            .await
            .expect("new family");
        assert_eq!(result["family"]["known"], false);
        assert_eq!(result["family"]["family"], "fancy_new_puzzle");
        assert_eq!(result["catalogue"]["records_covering_family"], 0);
        assert!(result["skill"]["related"][0].get("content").is_some());
    }

    #[tokio::test]
    async fn the_lifecycle_reaches_registration_and_rolls_back() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path()).await;
        forge_captcha_extension(&state, trigger_args("acme-widget", "image_grid"))
            .await
            .expect("trigger");
        let workspace = ForgeWorkspace::open(dir.path().join("forge/acme-widget"));

        // Write the AI-authored extension and validate it.
        write_valid_extension(&workspace);
        let mut validate_args = ForgeCaptchaExtensionArgs {
            action: ForgeAction::Validate,
            slug: Some("acme-widget".into()),
            ..ForgeCaptchaExtensionArgs::default()
        };
        let validated = forge_captcha_extension(&state, validate_args.clone())
            .await
            .expect("validate");
        assert_eq!(validated["valid"], true);
        assert_eq!(validated["action"], "validate");
        assert_eq!(validated["files"].as_array().unwrap().len(), 8);

        // Package deterministically.
        validate_args.action = ForgeAction::Package;
        let packaged = forge_captcha_extension(&state, validate_args.clone())
            .await
            .expect("package");
        assert_eq!(packaged["packaged"], true);
        assert_eq!(packaged["format"], "zip");
        assert_eq!(packaged["sha256"].as_str().unwrap().len(), 64);
        let archive = workspace.root().join("dist/acme-widget-1.0.0.zip");
        assert!(archive.is_file());

        // Status before samples: blocked on policy and trials.
        let status = forge_captcha_extension(
            &state,
            ForgeCaptchaExtensionArgs {
                action: ForgeAction::Status,
                slug: Some("acme-widget".into()),
                ..ForgeCaptchaExtensionArgs::default()
            },
        )
        .await
        .expect("status");
        assert_eq!(status["gates"]["validation"]["ok"], true);
        assert_eq!(status["gates"]["policy"]["promoted"], false);
        assert_eq!(status["gates"]["ready_to_register"], false);
        assert!(!status["gates"]["blocking"].as_array().unwrap().is_empty());

        // Record real samples for the RL corpus.
        for index in 0..6 {
            let mut sample_args = ForgeCaptchaExtensionArgs {
                action: ForgeAction::Sample,
                slug: Some("acme-widget".into()),
                ..ForgeCaptchaExtensionArgs::default()
            };
            sample_args.sample = Some(ForgeSampleInput {
                outcome: if index < 5 {
                    "solved".into()
                } else {
                    "rejected".into()
                },
                screenshot: None,
                url: Some("https://example.com/login".into()),
                host: None,
                prompt: Some("Select all widgets".into()),
                verdict: Some(if index < 5 {
                    "T001".into()
                } else {
                    "F015".into()
                }),
                verdict_code: None,
                math_expression: None,
                answer: Some("ok".into()),
                expected_answer: None,
                solve_ms: Some(1200 + index * 100),
                capture_ms: Some(200),
                verify_ms: Some(150),
                total_ms: Some(2000),
                attempts: Some(1),
                retries: Some(0),
                policy_id: None,
                ocr_reading_id: None,
                challenge_stage: Some("page_challenge".into()),
                solver_path: Some("extension".into()),
                notes: Some("live observation".into()),
            });
            let result = forge_captcha_extension(&state, sample_args)
                .await
                .expect("sample");
            assert_eq!(result["recorded"], true);
            assert_eq!(
                result["sample"]["outcome"],
                if index < 5 { "solved" } else { "rejected" }
            );
        }
        assert_eq!(
            workspace
                .read_jsonl(&workspace.samples_path())
                .unwrap()
                .len(),
            6
        );

        // Create a policy candidate and replay every policy.
        let mut evaluate_args = ForgeCaptchaExtensionArgs {
            action: ForgeAction::Evaluate,
            slug: Some("acme-widget".into()),
            ..ForgeCaptchaExtensionArgs::default()
        };
        evaluate_args.policy = Some(ForgePolicyInput {
            id: None,
            name: Some("extension-first".into()),
            description: Some(
                "trusts the extension verdict without requiring an OCR reading".into(),
            ),
            params: Some(json!({"ocr": {"require_reading": false}})),
            parent: None,
        });
        let evaluated = forge_captcha_extension(&state, evaluate_args)
            .await
            .expect("evaluate");
        assert_eq!(evaluated["action"], "evaluate");
        assert_eq!(evaluated["policy"]["id"], "policy-0001");
        assert_eq!(evaluated["policy"]["status"], "canary");
        assert_eq!(evaluated["replay"]["samples"], 6);
        assert!(workspace.replay_path().is_file());
        assert_eq!(evaluated["promoted"], Value::Null);

        // Registration is refused before the trials are proven.
        let repo = dir.path().join("uc-solver-registry");
        std::fs::create_dir_all(repo.join("registry/extensions")).unwrap();
        std::fs::write(
            repo.join("README.md"),
            format!(
                "# Registry\n\n{}\nold\n{}\n",
                registry::RECORDS_START,
                registry::RECORDS_END
            ),
        )
        .unwrap();
        let mut register_args = ForgeCaptchaExtensionArgs {
            action: ForgeAction::Register,
            slug: Some("acme-widget".into()),
            registry_dir: Some(repo.display().to_string()),
            ..ForgeCaptchaExtensionArgs::default()
        };
        let refused = forge_captcha_extension(&state, register_args.clone())
            .await
            .unwrap_err()
            .to_string();
        assert!(refused.contains("no policy is promoted"), "{refused}");

        // Record ten live trials for the default policy: 8 solved, 2 rejected.
        for index in 0..10 {
            let mut trial_args = ForgeCaptchaExtensionArgs {
                action: ForgeAction::Trial,
                slug: Some("acme-widget".into()),
                ..ForgeCaptchaExtensionArgs::default()
            };
            trial_args.trial = Some(ForgeTrialInput {
                success: index < 8,
                verdict: Some(if index < 8 {
                    "T001".into()
                } else {
                    "F015".into()
                }),
                verdict_code: None,
                solve_ms: Some(1400 + index * 50),
                total_ms: Some(2100),
                screenshot: None,
                ocr_text: None,
                policy_id: Some("policy-0001".into()),
                url: Some("https://example.com/login".into()),
                attempt: Some(1),
                notes: None,
            });
            let result = forge_captcha_extension(&state, trial_args)
                .await
                .expect("trial");
            assert_eq!(result["action"], "trial");
            assert_eq!(result["recorded"], true);
        }
        let session = workspace.load_session().unwrap();
        assert_eq!(session.promoted_policy.as_deref(), Some("policy-0001"));
        assert_eq!(session.trials, 10);
        let gate = trial_gate(
            &load_trials(&workspace).unwrap(),
            "1.0.0",
            Some("policy-0001"),
        );
        assert_eq!(gate["gate"]["proven"], true);
        assert_eq!(gate["success_rate"], 0.8);

        // Registration now succeeds and writes the catalogue files.
        register_args.priority = None;
        let registered = forge_captcha_extension(&state, register_args.clone())
            .await
            .expect("register");
        assert_eq!(registered["registered"], true);
        assert_eq!(registered["action"], "register");
        assert_eq!(registered["registry"]["kind"], "repo");
        assert_eq!(registered["registry"]["count"], 1);
        assert_eq!(registered["registry"]["readme_updated"], true);
        assert_eq!(registered["record"]["priority"], 44);
        assert_eq!(registered["record"]["slug"], "acme-widget");
        assert_eq!(registered["record"]["source"]["type"], "local");
        assert_eq!(registered["policy_id"], "policy-0001");
        assert!(repo.join("registry/extensions/acme-widget.json").is_file());
        assert!(repo.join("registry/index.json").is_file());
        let readme = std::fs::read_to_string(repo.join("README.md")).unwrap();
        assert!(
            readme.contains("| `acme-widget` | Acme Widget | `1.0.0` | solver | 44 |"),
            "{readme}"
        );
        assert!(readme.contains("One record: one `local`."), "{readme}");
        assert!(workspace.record_path().is_file());
        let history: Value =
            serde_json::from_str(&std::fs::read_to_string(workspace.registration_path()).unwrap())
                .unwrap();
        assert_eq!(history["events"][0]["event"], "register");

        // Status now reports every gate passed.
        let status = forge_captcha_extension(
            &state,
            ForgeCaptchaExtensionArgs {
                action: ForgeAction::Status,
                slug: Some("acme-widget".into()),
                ..ForgeCaptchaExtensionArgs::default()
            },
        )
        .await
        .expect("status");
        assert_eq!(status["gates"]["ready_to_register"], true);
        assert_eq!(status["summary"]["status"], "registered");
        assert_eq!(status["knowledge"]["samples"], 6);

        // Rollback removes the record and refreshes index and README.
        let rolled = forge_captcha_extension(
            &state,
            ForgeCaptchaExtensionArgs {
                action: ForgeAction::Rollback,
                slug: Some("acme-widget".into()),
                reason: Some("test rollback".into()),
                ..ForgeCaptchaExtensionArgs::default()
            },
        )
        .await
        .expect("rollback");
        assert_eq!(rolled["rolled_back"], true);
        assert_eq!(rolled["action"], "rollback");
        assert_eq!(rolled["registry"]["count"], 0);
        assert!(!repo.join("registry/extensions/acme-widget.json").exists());
        let readme = std::fs::read_to_string(repo.join("README.md")).unwrap();
        assert!(!readme.contains("acme-widget"), "{readme}");
        assert!(readme.contains("Zero records:"), "{readme}");
        let session = workspace.load_session().unwrap();
        assert_eq!(session.status, "rolled_back");
        assert_eq!(session.events.len(), 2);
        assert_eq!(session.events[1]["event"], "rollback");
    }

    #[tokio::test]
    async fn actions_require_an_existing_session_and_their_payloads() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path()).await;
        let error = forge_captcha_extension(
            &state,
            ForgeCaptchaExtensionArgs {
                action: ForgeAction::Status,
                ..ForgeCaptchaExtensionArgs::default()
            },
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(error.contains("no forge session exists"), "{error}");
        forge_captcha_extension(&state, trigger_args("acme-widget", "slider"))
            .await
            .expect("trigger");
        let error = forge_captcha_extension(
            &state,
            ForgeCaptchaExtensionArgs {
                action: ForgeAction::Sample,
                slug: Some("acme-widget".into()),
                ..ForgeCaptchaExtensionArgs::default()
            },
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(error.contains("sample is required"), "{error}");
        let error = forge_captcha_extension(
            &state,
            ForgeCaptchaExtensionArgs {
                action: ForgeAction::Trial,
                slug: Some("acme-widget".into()),
                ..ForgeCaptchaExtensionArgs::default()
            },
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(error.contains("trial is required"), "{error}");
        // With a single session, slug may be omitted.
        let status = forge_captcha_extension(
            &state,
            ForgeCaptchaExtensionArgs {
                action: ForgeAction::Status,
                ..ForgeCaptchaExtensionArgs::default()
            },
        )
        .await
        .expect("status by discovery");
        assert_eq!(status["session"]["slug"], "acme-widget");
        assert_eq!(status["gates"]["validation"]["ok"], false);
        // Validation of the missing extension reports the directory.
        let validated = forge_captcha_extension(
            &state,
            ForgeCaptchaExtensionArgs {
                action: ForgeAction::Validate,
                slug: Some("acme-widget".into()),
                ..ForgeCaptchaExtensionArgs::default()
            },
        )
        .await
        .expect("validate");
        assert_eq!(validated["valid"], false);
        assert!(validated["problems"][0]
            .as_str()
            .unwrap()
            .contains("holds no files"));
    }

    #[tokio::test]
    async fn the_default_action_is_trigger_and_the_schema_advertises_it() {
        let args: ForgeCaptchaExtensionArgs = serde_json::from_value(json!({
            "slug": "acme-widget",
            "captcha_kind": "image_grid"
        }))
        .expect("defaults");
        assert_eq!(args.action, ForgeAction::Trigger);
        assert!(args.capture_on_trigger);
        let schema = schemars::schema_for!(ForgeCaptchaExtensionArgs);
        let schema = serde_json::to_value(&schema).unwrap();
        let action = &schema["properties"]["action"];
        let rendered = action.to_string();
        assert!(
            rendered.contains("ForgeAction") || rendered.contains("trigger"),
            "{rendered}"
        );
        let definition = &schema["$defs"]["ForgeAction"];
        let definition_rendered = definition.to_string();
        for name in [
            "trigger", "status", "capture", "ocr", "sample", "evaluate", "trial", "validate",
            "package", "register", "rollback",
        ] {
            assert!(
                definition_rendered.contains(name),
                "action enum is missing {name}: {definition_rendered}"
            );
        }
        let consts: Vec<&str> = definition["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .map(|variant| variant["const"].as_str().unwrap())
            .collect();
        assert_eq!(
            consts,
            vec![
                "trigger", "status", "capture", "ocr", "sample", "evaluate", "trial", "validate",
                "package", "register", "rollback"
            ]
        );
        assert!(action["description"].as_str().unwrap().contains("trigger"));
        // The trigger auto-capture default is advertised on the field itself.
        assert_eq!(schema["properties"]["capture_on_trigger"]["default"], true);
    }
}
