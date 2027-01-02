//! Profile seeding and solver installation.
//!
//! A worker that launches Chrome against a cold profile spends its first seconds
//! answering notification, sign-in, and translate prompts. Seeding writes the
//! `Preferences` document ahead of time and pins the solver extensions, which is
//! what `uc-env` already does for the CLI.
//!
//! When `solver_slugs` is given the packages are downloaded from the Chrome Web
//! Store, unpacked, patched, and force-enabled before the profile is seeded, so
//! the launch that follows has working resolvers.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

use uc_env::extensions::{
    collect_extension_ids, discover_extension_dirs, seed_profile_for_extensions,
};
use uc_env::profile::ProfileEditor;
use uc_env::solvers::{catalogue, solver_by_slug};

use crate::config::ensure_dir;
use crate::error::{ToolResult, UcMcpError};
use crate::state::ServerState;
use crate::tools::solvers::{default_download_timeout, install_solvers};

/// Arguments for `mcp_uc_seed_session`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SeedSessionArgs {
    /// Profile sandbox directory (`--user-data-dir`).
    pub profile_path: String,
    /// Profile name inside the sandbox.
    #[serde(default = "default_profile_directory")]
    pub profile_directory: String,
    /// Unpacked extension directories to pin.
    #[serde(default)]
    pub extension_dirs: Vec<String>,
    /// Solver slugs from the UC-2 catalogue to download and install.
    #[serde(default)]
    pub solver_slugs: Vec<String>,
    /// Project root scanned for extension directories when none are listed.
    #[serde(default)]
    pub project_root: Option<String>,
    /// Pin the discovered extensions to the toolbar.
    #[serde(default = "default_true")]
    pub pin_extensions: bool,
    /// Write a fresh `Preferences` document before seeding extensions.
    #[serde(default = "default_true")]
    pub reset_preferences: bool,
    /// Download and unpack `solver_slugs` from the Chrome Web Store.
    #[serde(default = "default_true")]
    pub install_solvers: bool,
    /// Where downloaded CRX packages are cached.
    #[serde(default)]
    pub solver_cache_dir: Option<String>,
    /// Per-package download timeout.
    #[serde(default = "default_download_timeout")]
    pub download_timeout_secs: u64,
}

fn default_profile_directory() -> String {
    "Default".to_string()
}

fn default_true() -> bool {
    true
}

/// Seed a Chrome profile directory and install any requested solvers.
pub async fn seed_session(state: &ServerState, args: SeedSessionArgs) -> ToolResult<Value> {
    if args.profile_path.trim().is_empty() {
        return Err(UcMcpError::InvalidArgument(
            "profile_path must not be empty".to_string(),
        ));
    }
    let profile_directory = crate::session::validate_profile_directory(&args.profile_directory)
        .map_err(UcMcpError::InvalidArgument)?;

    let profile_dir = PathBuf::from(&args.profile_path);
    ensure_dir(&profile_dir)?;

    let mut extension_dirs: Vec<PathBuf> = args
        .extension_dirs
        .iter()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .collect();

    if extension_dirs.is_empty() {
        if let Some(root) = &args.project_root {
            extension_dirs = discover_extension_dirs(root);
        }
    }

    // Merge the external registry before resolving slugs so a registry-only
    // solver is reported as known rather than unknown.
    if !uc_env::registry::is_installed() {
        let _ = uc_env::registry::install_configured_async().await;
    }

    let mut unknown_solvers: Vec<String> = Vec::new();
    let mut known_solvers: Vec<Value> = Vec::new();
    for slug in &args.solver_slugs {
        match solver_by_slug(slug) {
            Some(solver) => known_solvers.push(json!({
                "slug": solver.slug,
                "id": solver.id,
                "name": solver.name,
                "capabilities": solver.capabilities.iter().map(|c| c.label()).collect::<Vec<_>>(),
                "store_url": solver.store_url,
            })),
            None => unknown_solvers.push(slug.clone()),
        }
    }

    // Install the requested solver packages before the profile is seeded, so
    // their IDs are pinned in the same `Preferences` write.
    let mut installs: Vec<Value> = Vec::new();
    if args.install_solvers && !args.solver_slugs.is_empty() {
        let cache_dir = args
            .solver_cache_dir
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(|| profile_dir.join("solver-cache"));
        let unpack_root = profile_dir.join("solver-extensions");
        ensure_dir(&cache_dir)?;
        ensure_dir(&unpack_root)?;

        let results = install_solvers(
            &args.solver_slugs,
            &cache_dir,
            &unpack_root,
            args.download_timeout_secs,
        )
        .await;

        for install in &results {
            if let Some(directory) = &install.directory {
                if !extension_dirs.contains(directory) {
                    extension_dirs.push(directory.clone());
                }
            }
            installs.push(install.to_json());
        }
    }

    if args.reset_preferences {
        let editor = ProfileEditor::new(profile_dir.clone(), Vec::new());
        editor.seed()?;
    }

    let report = seed_profile_for_extensions(&profile_dir, &profile_directory, &extension_dirs)?;

    let ids = collect_extension_ids(&extension_dirs);
    let pinned = if args.pin_extensions {
        let editor = ProfileEditor::new(
            profile_dir.clone(),
            ids.values().cloned().collect::<Vec<String>>(),
        );
        editor.seed()?;
        ids.len()
    } else {
        0
    };

    Ok(json!({
        "profile_dir": report.profile_dir.display().to_string(),
        "prefs_path": report.prefs_path.display().to_string(),
        "prefs_written": report.prefs_written,
        "profile_directory": profile_directory,
        "extension_dirs": extension_dirs
            .iter()
            .map(|dir| dir.display().to_string())
            .collect::<Vec<String>>(),
        "extension_ids": report.extension_ids,
        "extension_names": ids,
        "pinned": pinned,
        "solvers": known_solvers,
        "solver_installs": installs,
        "unknown_solvers": unknown_solvers,
        "catalogue_size": catalogue().len(),
        "telemetry_db": state.config.telemetry_db.display().to_string(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        .unwrap()
    }

    #[tokio::test]
    async fn seeding_creates_a_preferences_document() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path()).await;
        let profile = dir.path().join("profile");
        let args = SeedSessionArgs {
            profile_path: profile.display().to_string(),
            profile_directory: "Default".to_string(),
            extension_dirs: Vec::new(),
            solver_slugs: vec!["does-not-exist".to_string()],
            project_root: None,
            pin_extensions: true,
            reset_preferences: true,
            install_solvers: false,
            solver_cache_dir: None,
            download_timeout_secs: 5,
        };

        let value = seed_session(&state, args).await.unwrap();
        assert_eq!(value["prefs_written"], true);
        assert!(profile.join("Default").join("Preferences").is_file());
        assert_eq!(value["unknown_solvers"][0], "does-not-exist");
        assert_eq!(value["catalogue_size"], 10);
    }

    #[tokio::test]
    async fn an_empty_or_dot_profile_directory_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path()).await;
        for bad in ["", ".", "..", "a/b"] {
            let args = SeedSessionArgs {
                profile_path: dir.path().join("profile").display().to_string(),
                profile_directory: bad.to_string(),
                extension_dirs: Vec::new(),
                solver_slugs: Vec::new(),
                project_root: None,
                pin_extensions: true,
                reset_preferences: true,
                install_solvers: false,
                solver_cache_dir: None,
                download_timeout_secs: 5,
            };
            let error = seed_session(&state, args).await.unwrap_err();
            assert!(error.is_caller_error(), "accepted {bad:?}");
        }
    }

    #[tokio::test]
    async fn an_empty_profile_path_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path()).await;
        let args = SeedSessionArgs {
            profile_path: "  ".to_string(),
            profile_directory: "Default".to_string(),
            extension_dirs: Vec::new(),
            solver_slugs: Vec::new(),
            project_root: None,
            pin_extensions: true,
            reset_preferences: true,
            install_solvers: false,
            solver_cache_dir: None,
            download_timeout_secs: 5,
        };
        let error = seed_session(&state, args).await.unwrap_err();
        assert!(error.is_caller_error());
    }
}
