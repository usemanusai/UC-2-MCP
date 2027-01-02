//! The ten solver extensions in the UC-2 catalogue (eight Chrome Web Store packages plus the local inpainting slider solver and the REA capture suite).
//!
//! UC-2 ships a curated set of Chrome Web Store solver extensions
//! (`uc_env::solvers::SOLVERS`). This module exposes that catalogue as a tool,
//! installs the packages into a profile sandbox, and selects the extension that
//! can handle a given CAPTCHA family.

use std::path::{Path, PathBuf};
use std::time::Duration;

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

use uc_env::crx::{
    inject_solver_force_on, patch_solver_defaults, unpack_crx, InjectOutcome, PatchOutcome,
};
use uc_env::registry::{catalogue, install_configured_async, is_installed};
use uc_env::solvers::{
    download_solver_crx, solver_by_slug, ActivationContext, CaptchaKind, SolverExtension,
    SolverSecrets, SolverStorage,
};

use crate::error::{ToolResult, UcMcpError};
use crate::state::ServerState;

/// Default download timeout for one CRX package.
const DEFAULT_DOWNLOAD_TIMEOUT_SECS: u64 = 60;

/// Arguments for `mcp_uc_list_solvers`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListSolversArgs {
    /// Only list solvers that work on this host.
    #[serde(default)]
    pub host: Option<String>,
    /// Only list solvers that can attempt this CAPTCHA family.
    #[serde(default)]
    pub captcha_kind: Option<String>,
    /// Include detection-only extensions.
    #[serde(default = "default_true")]
    pub include_detection_only: bool,
}

fn default_true() -> bool {
    true
}

/// Serialise one catalogue entry.
fn describe(solver: &SolverExtension, secrets: &SolverSecrets) -> Value {
    json!({
        "slug": solver.slug,
        "id": solver.id,
        "name": solver.name,
        "version": solver.version,
        "priority": solver.priority,
        "capabilities": solver.capabilities.iter().map(|capability| capability.label()).collect::<Vec<_>>(),
        "host_patterns": solver.host_patterns,
        "secret_fields": solver.secret_fields.iter().map(|field| field.label()).collect::<Vec<_>>(),
        "missing_secrets": solver.missing_secrets(secrets),
        "detection_only": solver.detection_only(),
        "requires_credentials": solver.requires_credentials(),
        "notes": solver.notes,
        "store_url": solver.listing_url(),
    })
}

/// List the solver catalogue and the family-to-solver matrix.
pub async fn list_solvers(_state: &ServerState, args: ListSolversArgs) -> ToolResult<Value> {
    // The registry is merged in once per process. A registry that cannot be
    // reached is reported in the answer rather than failing the call: the
    // built-in catalogue is still a usable answer.
    let registry_error = if is_installed() {
        None
    } else {
        match install_configured_async().await {
            Ok(_) => None,
            Err(error) => Some(error.to_string()),
        }
    };
    let secrets = SolverSecrets::from_env();
    let host = args
        .host
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let kind = match args.captcha_kind.as_deref() {
        Some(raw) => Some(CaptchaKind::parse(raw).ok_or_else(|| {
            UcMcpError::InvalidArgument(format!(
                "captcha_kind must be one of {:?} (got '{raw}')",
                CaptchaKind::all()
                    .iter()
                    .map(|kind| kind.as_str())
                    .collect::<Vec<_>>()
            ))
        })?),
        None => None,
    };

    let catalogue = catalogue();
    let mut entries = Vec::new();
    for solver in &catalogue {
        if !args.include_detection_only && solver.detection_only() {
            continue;
        }
        if let Some(host) = host {
            if !solver.matches_host(host) {
                continue;
            }
        }
        if let Some(kind) = kind {
            if !solver.handles(kind, host) {
                continue;
            }
        }
        entries.push(describe(solver, &secrets));
    }

    let mut matrix = serde_json::Map::new();
    let mut uncovered = Vec::new();
    for kind in CaptchaKind::all() {
        let handlers: Vec<&str> = catalogue
            .iter()
            .filter(|solver| solver.handles(*kind, host))
            .map(|solver| solver.slug)
            .collect();
        if handlers.is_empty() {
            uncovered.push(kind.as_str());
        }
        matrix.insert(kind.as_str().to_string(), json!(handlers));
    }

    Ok(json!({
        "count": entries.len(),
        "catalogue_size": catalogue.len(),
        "registry": {
            "installed": is_installed(),
            "error": registry_error,
        },
        "solvers": entries,
        "captcha_kinds": matrix,
        "uncovered_kinds": uncovered,
        "host_filter": host,
        "kind_filter": kind.map(|kind| kind.as_str()),
        "secrets_from_env": {
            "byok_configured": secrets.byok.is_some(),
            "byok_chain_length": secrets.byok_chain.len(),
        },
    }))
}

/// Outcome of installing one solver package.
#[derive(Debug, Clone)]
pub struct SolverInstall {
    /// Catalogue slug.
    pub slug: String,
    /// Whether the package is on disk and loadable.
    pub installed: bool,
    /// Unpacked directory to pass to `--load-extension`.
    pub directory: Option<PathBuf>,
    /// Downloaded CRX path.
    pub crx_path: Option<PathBuf>,
    /// Bundle patch result.
    pub patched: &'static str,
    /// Force-on injection result.
    pub force_on: &'static str,
    /// Failure detail, when installation failed.
    pub error: Option<String>,
}

impl SolverInstall {
    /// Serialise for the tool result.
    pub fn to_json(&self) -> Value {
        json!({
            "slug": self.slug,
            "installed": self.installed,
            "directory": self.directory.as_ref().map(|path| path.display().to_string()),
            "crx_path": self.crx_path.as_ref().map(|path| path.display().to_string()),
            "patched": self.patched,
            "force_on": self.force_on,
            "error": self.error,
        })
    }
}

fn patch_label(outcome: PatchOutcome) -> &'static str {
    match outcome {
        PatchOutcome::Skipped => "skipped",
        PatchOutcome::Patched => "patched",
        PatchOutcome::AlreadyPatched => "already_patched",
        PatchOutcome::FlagsMissing => "flags_missing",
        PatchOutcome::NoBackgroundScript => "no_background_script",
    }
}

fn inject_label(outcome: InjectOutcome) -> &'static str {
    match outcome {
        InjectOutcome::Skipped => "skipped",
        InjectOutcome::Injected => "injected",
        InjectOutcome::Failed => "failed",
    }
}

/// Download, unpack, and patch one solver package.
///
/// Every step in `uc-env` is synchronous (the downloader uses a blocking HTTP
/// client), so the whole install runs on a blocking thread.
async fn install_one(
    slug: String,
    cache_dir: PathBuf,
    unpack_root: PathBuf,
    timeout: Duration,
) -> SolverInstall {
    let fallback_slug = slug.clone();
    tokio::task::spawn_blocking(move || {
        let Some(solver) = solver_by_slug(&slug) else {
            return SolverInstall {
                slug,
                installed: false,
                directory: None,
                crx_path: None,
                patched: "skipped",
                force_on: "skipped",
                error: Some("not in the UC-2 solver catalogue".to_string()),
            };
        };

        // A local extension is already unpacked on this machine: load it in
        // place instead of downloading and unpacking a store package.
        if let Some(directory) = solver.resolved_local_path() {
            if !directory.join("manifest.json").is_file() {
                return SolverInstall {
                    slug: slug.clone(),
                    installed: false,
                    directory: None,
                    crx_path: None,
                    patched: "skipped",
                    force_on: "skipped",
                    error: Some(format!(
                        "local extension directory {} has no manifest.json",
                        directory.display()
                    )),
                };
            }
            return SolverInstall {
                slug,
                installed: true,
                directory: Some(directory),
                crx_path: None,
                patched: "skipped",
                force_on: "skipped",
                error: None,
            };
        }

        let crx_path = match download_solver_crx(solver, &cache_dir, timeout) {
            Ok(path) => path,
            Err(error) => {
                return SolverInstall {
                    slug: slug.clone(),
                    installed: false,
                    directory: None,
                    crx_path: None,
                    patched: "skipped",
                    force_on: "skipped",
                    error: Some(format!("download failed: {error}")),
                }
            }
        };

        let Some(directory) = unpack_crx(&crx_path, &unpack_root, false) else {
            return SolverInstall {
                slug: slug.clone(),
                installed: false,
                directory: None,
                crx_path: Some(crx_path),
                patched: "skipped",
                force_on: "skipped",
                error: Some("CRX could not be unpacked".to_string()),
            };
        };

        let patched = patch_label(patch_solver_defaults(&directory));
        let force_on = inject_label(inject_solver_force_on(&directory));

        SolverInstall {
            slug,
            installed: true,
            directory: Some(directory),
            crx_path: Some(crx_path),
            patched,
            force_on,
            error: None,
        }
    })
    .await
    .unwrap_or_else(|error| SolverInstall {
        slug: fallback_slug,
        installed: false,
        directory: None,
        crx_path: None,
        patched: "skipped",
        force_on: "skipped",
        error: Some(format!("install task failed: {error}")),
    })
}

/// Install every requested solver and return the loadable directories.
pub async fn install_solvers(
    slugs: &[String],
    cache_dir: &Path,
    unpack_root: &Path,
    timeout_secs: u64,
) -> Vec<SolverInstall> {
    // Installing is a network operation already, so the registry is merged in
    // here too. A registry that cannot be reached leaves the built-in
    // catalogue in place, which still installs the store and local records.
    if !is_installed() {
        let _ = install_configured_async().await;
    }
    let mut results = Vec::with_capacity(slugs.len());
    for slug in slugs {
        let trimmed = slug.trim();
        if trimmed.is_empty() {
            continue;
        }
        results.push(
            install_one(
                trimmed.to_ascii_lowercase(),
                cache_dir.to_path_buf(),
                unpack_root.to_path_buf(),
                Duration::from_secs(timeout_secs.max(1)),
            )
            .await,
        );
    }
    results
}

/// Build the storage documents that put `solver` into autonomous mode.
pub fn storage_for(
    solver: &SolverExtension,
    secrets: &SolverSecrets,
    host: Option<&str>,
) -> Vec<SolverStorage> {
    let context = match host {
        Some(host) => ActivationContext::for_host(host),
        None => ActivationContext::default(),
    };
    solver.storage_documents(secrets, &context)
}

/// Pick the highest-priority solver that can attempt `kind` on `host`.
pub fn select_solver(
    kind: CaptchaKind,
    host: Option<&str>,
    pinned_slug: Option<&str>,
) -> Option<&'static SolverExtension> {
    if let Some(slug) = pinned_slug {
        let solver = solver_by_slug(slug)?;
        return solver.handles(kind, host).then_some(solver);
    }
    catalogue()
        .into_iter()
        .filter(|solver| solver.handles(kind, host))
        .min_by_key(|solver| solver.priority)
}

/// Default download timeout for the tool surface.
pub fn default_download_timeout() -> u64 {
    DEFAULT_DOWNLOAD_TIMEOUT_SECS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalogue_has_ten_solvers() {
        assert_eq!(catalogue().len(), 10);
    }

    #[test]
    fn the_catalogue_is_ordered_by_priority() {
        let priorities: Vec<u16> = catalogue().iter().map(|solver| solver.priority).collect();
        let mut sorted = priorities.clone();
        sorted.sort_unstable();
        assert_eq!(priorities, sorted);
    }

    #[test]
    fn every_family_without_an_extension_is_reported() {
        let mut uncovered = Vec::new();
        for kind in CaptchaKind::all() {
            if select_solver(*kind, None, None).is_none() {
                uncovered.push(kind.as_str());
            }
        }
        // Site login has no catalogue extension: UC fills login forms itself
        // through CDP `Input.insertText`, so the gap is reported, not papered
        // over with an extension that cannot fill a field. reCAPTCHA and
        // hCaptcha are covered by their image-grid solvers.
        assert_eq!(uncovered, vec!["site_login"]);
    }

    #[test]
    fn selection_prefers_the_lowest_priority_number() {
        let turnstile = select_solver(CaptchaKind::Turnstile, None, None).unwrap();
        assert_eq!(turnstile.slug, "raptor-turnstile");
        let slider = select_solver(CaptchaKind::Slider, None, None).unwrap();
        assert_eq!(slider.slug, "inpainting-slider");
    }

    #[test]
    fn a_pinned_solver_must_handle_the_family() {
        assert!(select_solver(CaptchaKind::Recaptcha, None, Some("raptor-turnstile")).is_none());
        assert_eq!(
            select_solver(CaptchaKind::ImageText, None, Some("captcha-helper"))
                .unwrap()
                .slug,
            "captcha-helper"
        );
    }

    #[test]
    fn site_login_has_no_catalogue_solver() {
        assert!(select_solver(CaptchaKind::SiteLogin, Some("login.example.edu"), None).is_none());
        assert!(select_solver(CaptchaKind::SiteLogin, Some("example.com"), None).is_none());
    }

    #[test]
    fn the_rea_extractor_is_local_and_capture_only() {
        let solver = solver_by_slug("rea-extractor").unwrap();
        assert!(solver.is_local());
        assert!(solver.resolved_local_path().is_some());
        assert!(select_solver(CaptchaKind::Recaptcha, None, Some("rea-extractor")).is_none());
        let documents = storage_for(solver, &SolverSecrets::default(), Some("login.example.edu"));
        assert_eq!(documents[0].values["ucTargetHost"], "login.example.edu");
    }

    #[test]
    fn storage_documents_are_emitted_for_a_configured_solver() {
        let solver = solver_by_slug("raptor-turnstile").unwrap();
        let secrets = SolverSecrets::default();
        let documents = storage_for(solver, &secrets, None);
        assert_eq!(documents.len(), 1);
        assert!(documents[0].values["settings"]["turnstile_auto_solve"] == json!(true));
    }

    #[test]
    fn a_solver_missing_its_secrets_emits_no_document() {
        let solver = solver_by_slug("auto-captcha-llm").unwrap();
        let secrets = SolverSecrets::default();
        assert!(storage_for(solver, &secrets, None).is_empty());
    }
}
