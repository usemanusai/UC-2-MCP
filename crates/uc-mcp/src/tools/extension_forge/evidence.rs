//! Live REA capture for the forge workspace.
//!
//! The forge never invents the evidence it works from. `capture` drives the
//! same live session the discovering AI used and calls the existing REA
//! capture path:
//!
//! * `tools::evidence::capture_page_evidence` — the REA extension bridge's
//!   challenge verdict, login-form selectors, live selector map, page snapshot
//!   (HTML, visible text, forms, storage key names, resource hosts, post-login
//!   verdict) and the redacted CDP network bundle (HAR 1.2, API inventory,
//!   OpenAPI 3.1) written under `evidence/network/`;
//! * `tools::browser::screenshot` — a real PNG of the page, fingerprinted and
//!   stored under `evidence/screenshots/`.
//!
//! The full page-evidence record is written to `evidence/page-evidence.json`;
//! `evidence/summary.json` carries the compact summary the knowledge base and
//! the trigger response work from.

use std::path::PathBuf;

use serde_json::{json, Value};

use uc_env::solvers::sha256_hex;

use crate::error::{ToolResult, UcMcpError};
use crate::state::ServerState;
use crate::tools::browser::{self, NavigateArgs, ScreenshotArgs};
use crate::tools::evidence::{self, CapturePageEvidenceArgs};

use super::visual::{fingerprint_file, VisualFingerprint};
use super::workspace::{now_rfc3339, ForgeWorkspace};

/// Evidence file holding the full REA record.
pub const PAGE_EVIDENCE_FILE: &str = "page-evidence.json";
/// Evidence file holding the compact summary.
pub const SUMMARY_FILE: &str = "summary.json";

fn write_json(path: &PathBuf, value: &Value) -> ToolResult<u64> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| UcMcpError::io_at(parent, error))?;
    }
    let body = format!("{}\n", serde_json::to_string_pretty(value)?);
    std::fs::write(path, body.as_bytes()).map_err(|error| UcMcpError::io_at(path, error))?;
    Ok(body.len() as u64)
}

fn array_len(value: Option<&Value>) -> u64 {
    value
        .and_then(Value::as_array)
        .map(|items| items.len() as u64)
        .unwrap_or(0)
}

fn string_len(value: Option<&Value>) -> u64 {
    value
        .and_then(Value::as_str)
        .map(|text| text.len() as u64)
        .unwrap_or(0)
}

fn next_screenshot_path(workspace: &ForgeWorkspace) -> PathBuf {
    let directory = workspace.screenshots_dir();
    let mut highest = 0u32;
    if let Ok(entries) = std::fs::read_dir(&directory) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if let Some(number) = name
                .strip_prefix("shot-")
                .and_then(|rest| rest.strip_suffix(".png"))
                .and_then(|digits| digits.parse::<u32>().ok())
            {
                highest = highest.max(number);
            }
        }
    }
    directory.join(format!("shot-{:04}.png", highest + 1))
}

/// Capture live REA evidence and a screenshot from a running session into the
/// workspace.
///
/// `target_url` navigates the session first when present. `full_page` asks
/// the screenshot for the whole scrollable page. The returned value is the
/// compact summary also written to `evidence/summary.json`.
pub async fn capture_evidence(
    state: &ServerState,
    workspace: &ForgeWorkspace,
    session_id: Option<&str>,
    target_url: Option<&str>,
    full_page: bool,
) -> ToolResult<Value> {
    workspace.create_dirs()?;
    let captured_at = now_rfc3339();

    if let Some(url) = target_url.map(str::trim).filter(|url| !url.is_empty()) {
        browser::navigate(
            state,
            NavigateArgs {
                session_id: session_id.map(str::to_string),
                url: url.to_string(),
                timeout_secs: 30,
            },
        )
        .await?;
    }

    let network_dir = workspace.network_dir();
    let evidence_args = CapturePageEvidenceArgs {
        session_id: session_id.map(str::to_string),
        include_snapshot: true,
        include_html: true,
        include_text: true,
        include_har: true,
        include_api: true,
        include_openapi: true,
        output_dir: Some(network_dir.display().to_string()),
        ..CapturePageEvidenceArgs::default()
    };
    let mut page_evidence = evidence::capture_page_evidence(state, evidence_args).await?;
    crate::redact::redact_value(&mut page_evidence);

    let page_evidence_path = workspace.evidence_dir().join(PAGE_EVIDENCE_FILE);
    let page_evidence_bytes = write_json(&page_evidence_path, &page_evidence)?;

    let screenshot_path = next_screenshot_path(workspace);
    browser::screenshot(
        state,
        ScreenshotArgs {
            session_id: session_id.map(str::to_string),
            output_path: Some(screenshot_path.display().to_string()),
            full_page,
        },
    )
    .await?;
    let mut screenshots = Vec::new();
    if screenshot_path.is_file() {
        let bytes = std::fs::read(&screenshot_path)
            .map_err(|error| UcMcpError::io_at(&screenshot_path, error))?;
        let fingerprint: Option<VisualFingerprint> = fingerprint_file(&screenshot_path).ok();
        screenshots.push(json!({
            "path": workspace.relative(&screenshot_path),
            "bytes": bytes.len(),
            "sha256": sha256_hex(&bytes),
            "full_page": full_page,
            "visual": fingerprint.as_ref().map(VisualFingerprint::to_json),
        }));
    }

    let snapshot = page_evidence.get("snapshot");
    let network_summary = page_evidence.get("network_summary");
    let api_summary = page_evidence.get("api").and_then(|api| api.get("summary"));
    let har_entries = page_evidence
        .get("har")
        .and_then(|har| har.pointer("/log/entries"))
        .and_then(Value::as_array)
        .map(|entries| entries.len() as u64)
        .unwrap_or(0);
    let login_form = page_evidence
        .get("login_form")
        .cloned()
        .unwrap_or(Value::Null);
    let selectors = page_evidence
        .get("selectors")
        .cloned()
        .unwrap_or(Value::Null);
    let challenge = page_evidence
        .get("challenge")
        .cloned()
        .unwrap_or(Value::Null);
    let live_map = page_evidence
        .get("live_map")
        .cloned()
        .unwrap_or(Value::Null);
    let mut artifacts = serde_json::Map::new();
    artifacts.insert(
        "page_evidence".to_string(),
        json!({
            "path": workspace.relative(&page_evidence_path),
            "bytes": page_evidence_bytes,
            "sha256": sha256_hex(
                std::fs::read(&page_evidence_path)
                    .map_err(|error| UcMcpError::io_at(&page_evidence_path, error))?
                    .as_slice()
            ),
        }),
    );
    for (name, file) in [
        ("har", "har.json"),
        ("api", "api.json"),
        ("openapi", "openapi.json"),
    ] {
        let path = network_dir.join(file);
        if path.is_file() {
            let bytes = std::fs::read(&path).map_err(|error| UcMcpError::io_at(&path, error))?;
            artifacts.insert(
                name.to_string(),
                json!({
                    "path": workspace.relative(&path),
                    "bytes": bytes.len(),
                    "sha256": sha256_hex(&bytes),
                }),
            );
        }
    }

    let summary = json!({
        "captured_at": captured_at,
        "session_id": page_evidence.get("session_id").cloned().unwrap_or(Value::Null),
        "url": crate::redact::redact_url(page_evidence.get("url").and_then(Value::as_str).unwrap_or("")),
        "title": page_evidence.get("title").cloned().unwrap_or(Value::Null),
        "solver": page_evidence.get("solver").cloned().unwrap_or(Value::Null),
        "fallback_reason": page_evidence.get("fallback_reason").cloned().unwrap_or(Value::Null),
        "challenge": challenge,
        "challenge_clear": page_evidence.get("challenge_clear").cloned().unwrap_or(Value::Null),
        "challenge_stage": page_evidence.get("challenge_stage").cloned().unwrap_or(Value::Null),
        "blocked_page": page_evidence.get("blocked_page").cloned().unwrap_or(Value::Null),
        "has_credentials": page_evidence.get("has_credentials").cloned().unwrap_or(Value::Null),
        "selectors": selectors,
        "login_form": {
            "username": login_form.get("username").cloned().unwrap_or(Value::Null),
            "password": login_form.get("password").cloned().unwrap_or(Value::Null),
            "submit": login_form.get("submit").cloned().unwrap_or(Value::Null),
        },
        "live_map": if live_map.is_null() {
            json!({"available": false})
        } else {
            json!({
                "available": true,
                "total_elements": live_map.get("total_elements").cloned().unwrap_or(Value::Null),
                "unique_selectors": live_map.get("unique_selectors").cloned().unwrap_or(Value::Null),
                "selectors": array_len(live_map.get("selectors")),
            })
        },
        "snapshot": {
            "present": snapshot.is_some(),
            "html_bytes": string_len(snapshot.and_then(|value| value.get("html"))),
            "text_chars": string_len(snapshot.and_then(|value| value.get("text"))),
            "forms": array_len(snapshot.and_then(|value| value.get("forms"))),
            "links": array_len(snapshot.and_then(|value| value.get("links"))),
            "scripts": array_len(snapshot.and_then(|value| value.get("scripts"))),
            "frames": array_len(snapshot.and_then(|value| value.get("frames"))),
            "cookie_names": array_len(snapshot.and_then(|value| value.get("cookie_names"))),
            "resource_hosts": array_len(snapshot.and_then(|value| value.get("resource_hosts"))),
        },
        "network": {
            "summary": network_summary.cloned().unwrap_or(Value::Null),
            "har_entries": har_entries,
            "api_endpoints": api_summary
                .and_then(|summary| summary.get("api_endpoints"))
                .cloned()
                .unwrap_or(Value::Null),
            "openapi": page_evidence.get("openapi").is_some(),
        },
        "screenshots": screenshots,
        "artifacts": Value::Object(artifacts),
    });
    let summary_path = workspace.evidence_dir().join(SUMMARY_FILE);
    write_json(&summary_path, &summary)?;
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_helpers_count_real_json_shapes() {
        let value = json!({"items": [1, 2, 3], "text": "abc"});
        assert_eq!(array_len(value.get("items")), 3);
        assert_eq!(array_len(value.get("missing")), 0);
        assert_eq!(string_len(value.get("text")), 3);
        assert_eq!(string_len(value.get("missing")), 0);
    }

    #[test]
    fn screenshot_paths_increment_from_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("ws"));
        workspace.create_dirs().unwrap();
        assert_eq!(
            next_screenshot_path(&workspace),
            workspace.screenshots_dir().join("shot-0001.png")
        );
        std::fs::write(workspace.screenshots_dir().join("shot-0001.png"), b"x").unwrap();
        std::fs::write(workspace.screenshots_dir().join("shot-0007.png"), b"x").unwrap();
        assert_eq!(
            next_screenshot_path(&workspace),
            workspace.screenshots_dir().join("shot-0008.png")
        );
    }
}
