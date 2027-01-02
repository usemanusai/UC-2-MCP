//! Telemetry export.
//!
//! Writes the recorded tool calls to disk so ARTEX can bind them to its
//! exploration records, and folds in the CAPTCHA solver statistics that
//! `uc-reporting` maintains process-wide.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{ToolResult, UcMcpError};
use crate::state::ServerState;
use crate::telemetry::ExportFormat;

/// Arguments for `mcp_uc_export_telemetry`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ExportTelemetryArgs {
    /// Session to export; every session is exported when omitted.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Destination file. With `format: "both"` the extension is replaced.
    pub output_path: String,
    /// `json`, `csv`, or `both`.
    #[serde(default = "default_format")]
    pub format: String,
    /// Include the CAPTCHA solver statistics summary.
    #[serde(default = "default_true")]
    pub include_captcha_stats: bool,
}

fn default_format() -> String {
    "json".to_string()
}

fn default_true() -> bool {
    true
}

/// Export recorded telemetry.
pub async fn export_telemetry(state: &ServerState, args: ExportTelemetryArgs) -> ToolResult<Value> {
    if args.output_path.trim().is_empty() {
        return Err(UcMcpError::InvalidArgument(
            "output_path must not be empty".to_string(),
        ));
    }
    let format = ExportFormat::parse(&args.format).ok_or_else(|| {
        UcMcpError::InvalidArgument(format!(
            "format must be json, csv, or both (got '{}')",
            args.format
        ))
    })?;

    let report = state
        .telemetry
        .export(
            args.session_id.as_deref(),
            &PathBuf::from(&args.output_path),
            format,
            args.include_captcha_stats,
        )
        .await?;

    Ok(json!({
        "rows": report.rows,
        "json_path": report.json_path,
        "csv_path": report.csv_path,
        "database": report.database,
        "session_filter": args.session_id,
        "captcha_summary": report.captcha_summary,
        "captcha_stats": report.captcha_stats,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_unknown_format_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::state::ServerState::new(crate::config::ServerConfig {
            settings_path: None,
            egress_proxy: None,
            telemetry_db: dir.path().join("telemetry.sqlite"),
            profile_root: dir.path().join("profiles"),
            forge_root: dir.path().join("forge"),
            chrome_binary: None,
            max_sessions: 2,
            tool_timeout: std::time::Duration::from_secs(30),
        })
        .await
        .unwrap();

        let error = export_telemetry(
            &state,
            ExportTelemetryArgs {
                session_id: None,
                output_path: dir.path().join("out").display().to_string(),
                format: "yaml".to_string(),
                include_captcha_stats: false,
            },
        )
        .await
        .unwrap_err();
        assert!(error.is_caller_error());
    }
}
