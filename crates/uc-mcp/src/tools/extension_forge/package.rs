//! Packaging the AI-authored extension into a deterministic archive.
//!
//! The extension directory is written by the discovering AI; this module
//! zips it into `dist/<slug>-<version>.zip` only after
//! [`validate_extension`](super::validate::validate_extension) passes, pins
//! the archive's SHA-256 and size on the session, and records a digest of the
//! source tree so a later registration can tell whether the archive still
//! matches the files on disk.

use std::io::Write as _;

use serde_json::{json, Value};

use uc_env::solvers::sha256_hex;

use super::validate::{collect_extension_files, is_safe_relative_path, validate_extension};
use super::workspace::{now_rfc3339, ForgeSession, ForgeWorkspace};
use crate::error::{ToolResult, UcMcpError};

/// Relative path of the archive for a slug and version.
pub fn archive_relative_path(slug: &str, version: &str) -> String {
    format!("dist/{slug}-{version}.zip")
}

/// Digest of the extension directory's contents: the sorted relative paths
/// and file bytes, so any added, removed or edited file changes the digest.
pub fn extension_tree_sha256(workspace: &ForgeWorkspace) -> ToolResult<String> {
    let extension_dir = workspace.extension_dir();
    let mut combined: Vec<u8> = Vec::new();
    for relative in collect_extension_files(&extension_dir) {
        let path = extension_dir.join(&relative);
        let bytes = std::fs::read(&path).map_err(|error| UcMcpError::io_at(&path, error))?;
        combined.extend_from_slice(relative.as_bytes());
        combined.push(0);
        combined.extend_from_slice(&bytes);
        combined.push(0);
    }
    Ok(sha256_hex(&combined))
}

/// Whether the session's recorded package still matches the archive and the
/// current extension tree.
pub fn package_is_current(workspace: &ForgeWorkspace, session: &ForgeSession) -> bool {
    let Some(package) = session.package.as_ref() else {
        return false;
    };
    let expected_relative = archive_relative_path(&session.slug, &session.version);
    if package.get("relative_path").and_then(Value::as_str) != Some(expected_relative.as_str()) {
        return false;
    }
    let archive_path = workspace.root().join(&expected_relative);
    let Ok(bytes) = std::fs::read(&archive_path) else {
        return false;
    };
    if package.get("sha256").and_then(Value::as_str) != Some(sha256_hex(&bytes).as_str()) {
        return false;
    }
    let Ok(current_tree) = extension_tree_sha256(workspace) else {
        return false;
    };
    package.get("extension_sha256").and_then(Value::as_str) == Some(current_tree.as_str())
}

/// Package the validated extension directory into `dist/<slug>-<version>.zip`.
///
/// The archive is deterministic: entries are sorted, timestamps are the zip
/// epoch (1980-01-01), permissions are 0644 and compression is Deflated, so
/// the same tree always produces the same bytes and the same SHA-256.
pub fn package_extension(
    workspace: &ForgeWorkspace,
    session: &mut ForgeSession,
) -> ToolResult<Value> {
    workspace.create_dirs()?;
    let extension_dir = workspace.extension_dir();
    if !extension_dir.is_dir() {
        return Err(UcMcpError::InvalidArgument(format!(
            "extension directory {} does not exist; write the extension files there first",
            extension_dir.display()
        )));
    }
    let report = validate_extension(workspace, session);
    if !report.valid() {
        return Err(UcMcpError::InvalidArgument(format!(
            "the extension does not validate, so it was not packaged; fix these problems first: {}",
            report.problems.join("; ")
        )));
    }
    let files = report.files.clone();
    let relative_archive = archive_relative_path(&session.slug, &session.version);
    let archive_path = workspace.root().join(&relative_archive);
    if let Some(parent) = archive_path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| UcMcpError::io_at(parent, error))?;
    }
    let temporary = archive_path.with_extension("zip.tmp");
    {
        let file = std::fs::File::create(&temporary)
            .map_err(|error| UcMcpError::io_at(&temporary, error))?;
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(0o644);
        for relative in &files {
            if !is_safe_relative_path(relative) {
                continue;
            }
            let path = extension_dir.join(relative);
            let bytes = std::fs::read(&path).map_err(|error| UcMcpError::io_at(&path, error))?;
            writer
                .start_file(relative.clone(), options)
                .map_err(|error| {
                    UcMcpError::Unsupported(format!("zip entry {relative}: {error}"))
                })?;
            writer
                .write_all(&bytes)
                .map_err(|error| UcMcpError::io_at(&temporary, error))?;
        }
        writer
            .finish()
            .map_err(|error| UcMcpError::Unsupported(format!("zip finish: {error}")))?;
    }
    std::fs::rename(&temporary, &archive_path)
        .map_err(|error| UcMcpError::io_at(&archive_path, error))?;

    let bytes =
        std::fs::read(&archive_path).map_err(|error| UcMcpError::io_at(&archive_path, error))?;
    let digest = sha256_hex(&bytes);
    let tree_digest = extension_tree_sha256(workspace)?;
    let packaged_at = now_rfc3339();
    let info = json!({
        "path": archive_path.display().to_string(),
        "relative_path": relative_archive,
        "format": "zip",
        "sha256": digest,
        "size_bytes": bytes.len(),
        "files": files.len(),
        "extension_sha256": tree_digest,
        "packaged_at": packaged_at,
        "extension_dir": extension_dir.display().to_string(),
    });
    session.package = Some(info.clone());
    session.validation = Some(report.to_json());
    session.updated_at = packaged_at;
    workspace.save_session(session)?;
    Ok(info)
}

/// Package only when the recorded archive is missing or stale.
pub fn ensure_package(workspace: &ForgeWorkspace, session: &mut ForgeSession) -> ToolResult<Value> {
    if package_is_current(workspace, session) {
        if let Some(package) = session.package.clone() {
            return Ok(package);
        }
    }
    package_extension(workspace, session)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::extension_forge::validate::tests_support::session;
    use crate::tools::extension_forge::validate::tests_support::write_valid_extension;

    #[test]
    fn packaging_is_deterministic_and_records_the_digest() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("ws"));
        workspace.create_dirs().unwrap();
        let mut current = session();
        workspace.save_session(&current).unwrap();
        write_valid_extension(&workspace);

        let first = package_extension(&workspace, &mut current).expect("package");
        assert_eq!(first["relative_path"], "dist/acme-widget-1.0.0.zip");
        assert_eq!(first["format"], "zip");
        assert_eq!(first["files"], 8);
        let archive = workspace.root().join("dist/acme-widget-1.0.0.zip");
        assert!(archive.is_file());
        let bytes = std::fs::read(&archive).unwrap();
        assert_eq!(first["size_bytes"], bytes.len());
        assert_eq!(first["sha256"], sha256_hex(&bytes));
        assert_eq!(first["sha256"].as_str().unwrap().len(), 64);

        let saved = workspace.load_session().unwrap();
        assert_eq!(saved.package.as_ref().unwrap()["sha256"], first["sha256"]);
        assert!(package_is_current(&workspace, &saved));

        // Repackaging the same tree yields identical bytes.
        let mut again = saved.clone();
        let second = package_extension(&workspace, &mut again).expect("package again");
        assert_eq!(second["sha256"], first["sha256"]);
        assert_eq!(second["size_bytes"], first["size_bytes"]);
    }

    #[test]
    fn a_changed_tree_makes_the_package_stale_and_is_rebuilt() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("ws"));
        workspace.create_dirs().unwrap();
        let mut current = session();
        workspace.save_session(&current).unwrap();
        write_valid_extension(&workspace);
        let first = package_extension(&workspace, &mut current).expect("package");
        std::fs::write(
            workspace.extension_dir().join("src/background.js"),
            "chrome.runtime.onInstalled.addListener(() => { /* v2 */ });\n",
        )
        .unwrap();
        assert!(!package_is_current(&workspace, &current));
        let second = ensure_package(&workspace, &mut current).expect("repackage");
        assert_ne!(second["sha256"], first["sha256"]);
        assert!(package_is_current(&workspace, &current));
    }

    #[test]
    fn an_invalid_extension_is_not_packaged() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("ws"));
        workspace.create_dirs().unwrap();
        let mut current = session();
        workspace.save_session(&current).unwrap();
        let error = package_extension(&workspace, &mut current).expect_err("must refuse");
        let message = error.to_string();
        assert!(message.contains("does not validate"), "{message}");
        assert!(current.package.is_none());
        assert!(!workspace.root().join("dist/acme-widget-1.0.0.zip").exists());
    }

    #[test]
    fn the_archive_carries_the_manifest_at_its_root_and_excludes_workspace_files() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("ws"));
        workspace.create_dirs().unwrap();
        let mut current = session();
        workspace.save_session(&current).unwrap();
        write_valid_extension(&workspace);
        std::fs::write(workspace.extension_dir().join("record.json"), "{}").unwrap();
        std::fs::write(workspace.extension_dir().join(".hidden"), "x").unwrap();
        package_extension(&workspace, &mut current).expect("package");
        let archive = workspace.root().join("dist/acme-widget-1.0.0.zip");
        let file = std::fs::File::open(&archive).unwrap();
        let mut zip = zip::ZipArchive::new(file).unwrap();
        let names: Vec<String> = (0..zip.len())
            .map(|index| zip.by_index(index).unwrap().name().to_string())
            .collect();
        assert_eq!(
            names,
            vec![
                "README.md",
                "icons/icon128.png",
                "icons/icon16.png",
                "icons/icon48.png",
                "manifest.json",
                "src/background.js",
                "src/content.js",
                "src/popup.html",
            ]
        );
        let mut manifest = String::new();
        use std::io::Read as _;
        zip.by_name("manifest.json")
            .unwrap()
            .read_to_string(&mut manifest)
            .unwrap();
        let parsed: Value = serde_json::from_str(&manifest).unwrap();
        assert_eq!(parsed["manifest_version"], 3);
    }
}
