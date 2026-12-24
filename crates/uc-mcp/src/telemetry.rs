//! Tool-call telemetry persisted to SQLite.
//!
//! ARTEX binds evidence to its exploration graph by tool call, so every
//! invocation is recorded with its session, outcome, duration, and a structured
//! detail payload. The store reuses the UC-2 connection pool
//! ([`uc_core::db::DatabasePool`]) rather than opening its own SQLite handles.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use uc_core::db::{DatabasePool, SqlParam};
use uc_reporting::captcha_stats::{global_stats, render_summary};

use crate::error::{ToolResult, UcMcpError};

/// Table holding one row per tool call.
pub const TOOL_CALL_TABLE: &str = "uc_mcp_tool_calls";

/// Longest string kept in a telemetry detail payload.
const MAX_DETAIL_STRING: usize = 4096;

/// Schema for the telemetry table.
const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS uc_mcp_tool_calls (\
     id INTEGER PRIMARY KEY AUTOINCREMENT,\
     session_id TEXT NOT NULL,\
     tool TEXT NOT NULL,\
     ok INTEGER NOT NULL,\
     duration_ms REAL NOT NULL,\
     detail TEXT NOT NULL,\
     recorded_at TEXT NOT NULL\
     )";

/// Index used by per-session exports.
const SESSION_INDEX: &str = "CREATE INDEX IF NOT EXISTS idx_uc_mcp_tool_calls_session \
     ON uc_mcp_tool_calls(session_id)";

/// One recorded invocation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCallRecord {
    /// Session the call ran against (`-` when the tool is session-free).
    pub session_id: String,
    /// Registered tool name.
    pub tool: String,
    /// Whether the handler returned a successful result.
    pub ok: bool,
    /// Wall-clock duration in milliseconds.
    pub duration_ms: f64,
    /// Structured detail the handler chose to expose.
    pub detail: Value,
    /// RFC 3339 timestamp.
    pub recorded_at: String,
}

impl ToolCallRecord {
    /// Build a record stamped with the current time.
    pub fn new(
        session_id: impl Into<String>,
        tool: impl Into<String>,
        ok: bool,
        duration_ms: f64,
        detail: Value,
    ) -> Self {
        ToolCallRecord {
            session_id: session_id.into(),
            tool: tool.into(),
            ok,
            duration_ms,
            detail,
            recorded_at: Utc::now().to_rfc3339(),
        }
    }
}

/// Output format for `mcp_uc_export_telemetry`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    /// One JSON document with every matching row.
    Json,
    /// CSV written by the reporting crate's exporter.
    Csv,
    /// Both files, sharing the output stem.
    Both,
}

impl ExportFormat {
    /// Parse the tool argument.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "json" => Some(ExportFormat::Json),
            "csv" => Some(ExportFormat::Csv),
            "both" => Some(ExportFormat::Both),
            _ => None,
        }
    }
}

/// What an export produced.
#[derive(Debug, Clone, Serialize)]
pub struct ExportReport {
    /// Rows included in the export.
    pub rows: usize,
    /// JSON document path, when written.
    pub json_path: Option<String>,
    /// CSV document path, when written.
    pub csv_path: Option<String>,
    /// Rendered CAPTCHA solver summary, when requested.
    pub captcha_summary: Option<String>,
    /// Raw solver statistics, when requested.
    pub captcha_stats: Option<Value>,
    /// Database the rows came from.
    pub database: String,
}

/// SQLite-backed telemetry store.
pub struct TelemetryStore {
    pool: Arc<DatabasePool>,
    path: PathBuf,
}

impl TelemetryStore {
    /// Open (and create) the telemetry database.
    pub async fn open(path: impl Into<PathBuf>) -> ToolResult<Self> {
        let path = path.into();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| UcMcpError::io_at(parent, error))?;
            }
        }
        let pool = DatabasePool::new(path.clone(), 2);
        pool.initialize()?;
        let store = TelemetryStore { pool, path };
        store.ensure_schema().await?;
        Ok(store)
    }

    /// Database file backing the store.
    pub fn path(&self) -> &Path {
        &self.path
    }

    async fn ensure_schema(&self) -> ToolResult<()> {
        self.pool.execute(SCHEMA, &[]).await?;
        self.pool.execute(SESSION_INDEX, &[]).await?;
        Ok(())
    }

    /// Append one record.
    pub async fn record(&self, record: &ToolCallRecord) -> ToolResult<()> {
        let mut detail_value = record.detail.clone();
        sanitize_detail(&mut detail_value);
        crate::redact::redact_value(&mut detail_value);
        let detail = serde_json::to_string(&detail_value)?;
        let params = [
            SqlParam::Text(record.session_id.clone()),
            SqlParam::Text(record.tool.clone()),
            SqlParam::Integer(i64::from(record.ok)),
            SqlParam::Real(record.duration_ms),
            SqlParam::Text(detail),
            SqlParam::Text(record.recorded_at.clone()),
        ];
        self.pool
            .execute(
                "INSERT INTO uc_mcp_tool_calls \
                 (session_id, tool, ok, duration_ms, detail, recorded_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                &params,
            )
            .await?;
        Ok(())
    }

    /// Every recorded call, oldest first, optionally filtered by session.
    pub async fn rows(&self, session_id: Option<&str>) -> ToolResult<Vec<ToolCallRecord>> {
        let (sql, params) = match session_id {
            Some(id) => (
                "SELECT session_id, tool, ok, duration_ms, detail, recorded_at \
                 FROM uc_mcp_tool_calls WHERE session_id = ?1 ORDER BY id ASC",
                vec![SqlParam::Text(id.to_string())],
            ),
            None => (
                "SELECT session_id, tool, ok, duration_ms, detail, recorded_at \
                 FROM uc_mcp_tool_calls ORDER BY id ASC",
                Vec::new(),
            ),
        };
        let rows = self.pool.execute(sql, &params).await?;
        let mut records = Vec::with_capacity(rows.len());
        for row in rows {
            let detail = row
                .get_str("detail")
                .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
                .unwrap_or(Value::Null);
            records.push(ToolCallRecord {
                session_id: row.get_str("session_id").unwrap_or_default(),
                tool: row.get_str("tool").unwrap_or_default(),
                ok: row
                    .get("ok")
                    .and_then(Value::as_i64)
                    .map(|value| value != 0)
                    .unwrap_or(false),
                duration_ms: row
                    .get("duration_ms")
                    .and_then(Value::as_f64)
                    .unwrap_or_default(),
                detail,
                recorded_at: row.get_str("recorded_at").unwrap_or_default(),
            });
        }
        Ok(records)
    }

    /// Write the export described by `format` to `output`.
    pub async fn export(
        &self,
        session_id: Option<&str>,
        output: &Path,
        format: ExportFormat,
        include_captcha_stats: bool,
    ) -> ToolResult<ExportReport> {
        let records = self.rows(session_id).await?;
        if let Some(parent) = output.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }

        let mut json_path = None;
        let mut csv_path = None;

        if matches!(format, ExportFormat::Json | ExportFormat::Both) {
            let path = if format == ExportFormat::Both {
                with_extension(output, "json")
            } else {
                output.to_path_buf()
            };
            let document = serde_json::json!({
                "generated_at": Utc::now().to_rfc3339(),
                "database": self.path.display().to_string(),
                "session_filter": session_id,
                "row_count": records.len(),
                "calls": records,
            });
            std::fs::write(&path, serde_json::to_vec_pretty(&document)?)?;
            json_path = Some(path.display().to_string());
        }

        if matches!(format, ExportFormat::Csv | ExportFormat::Both) {
            let path = if format == ExportFormat::Both {
                with_extension(output, "csv")
            } else {
                output.to_path_buf()
            };
            let rows = self.csv_rows(session_id).await?;
            let mut csv = String::from("id,session_id,tool,ok,duration_ms,detail,recorded_at\r\n");
            for row in &rows {
                let fields: Vec<String> = row.iter().map(|field| csv_field(field)).collect();
                csv.push_str(&fields.join(","));
                csv.push_str("\r\n");
            }
            std::fs::write(&path, csv)?;
            csv_path = Some(path.display().to_string());
        }

        let (captcha_summary, captcha_stats) = if include_captcha_stats {
            let stats = global_stats().get_stats();
            (
                Some(render_summary(&stats)),
                serde_json::to_value(&stats).ok(),
            )
        } else {
            (None, None)
        };

        Ok(ExportReport {
            rows: records.len(),
            json_path,
            csv_path,
            captcha_summary,
            captcha_stats,
            database: self.path.display().to_string(),
        })
    }
}

impl TelemetryStore {
    async fn csv_rows(&self, session_id: Option<&str>) -> ToolResult<Vec<Vec<String>>> {
        let (sql, params) = match session_id {
            Some(id) => (
                "SELECT id, session_id, tool, ok, duration_ms, detail, recorded_at \
                 FROM uc_mcp_tool_calls WHERE session_id = ?1 ORDER BY id ASC",
                vec![SqlParam::Text(id.to_string())],
            ),
            None => (
                "SELECT id, session_id, tool, ok, duration_ms, detail, recorded_at \
                 FROM uc_mcp_tool_calls ORDER BY id ASC",
                Vec::new(),
            ),
        };
        let rows = self.pool.execute(sql, &params).await?;
        let mut rendered = Vec::with_capacity(rows.len());
        for row in rows {
            rendered.push(vec![
                row.get("id")
                    .and_then(Value::as_i64)
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
                row.get_str("session_id").unwrap_or_default(),
                row.get_str("tool").unwrap_or_default(),
                row.get("ok")
                    .and_then(Value::as_i64)
                    .map(|value| if value != 0 { "1" } else { "0" }.to_string())
                    .unwrap_or_default(),
                row.get("duration_ms")
                    .and_then(Value::as_f64)
                    .map(|value| format!("{value:?}"))
                    .unwrap_or_default(),
                row.get_str("detail").unwrap_or_default(),
                row.get_str("recorded_at").unwrap_or_default(),
            ]);
        }
        Ok(rendered)
    }
}

/// Remove bulky or binary payloads before a detail is persisted.
fn sanitize_detail(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, entry) in map.iter_mut() {
                if key == "image_base64" {
                    if let Some(text) = entry.as_str() {
                        *entry = Value::String(format!(
                            "<omitted from telemetry: {} base64 chars>",
                            text.len()
                        ));
                    }
                    continue;
                }
                sanitize_detail(entry);
            }
        }
        Value::Array(items) => {
            for item in items {
                sanitize_detail(item);
            }
        }
        Value::String(text) if text.len() > MAX_DETAIL_STRING => {
            let mut cut = MAX_DETAIL_STRING;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            let omitted = text.len() - cut;
            *text = format!("{}… (truncated, {omitted} chars omitted)", &text[..cut]);
        }
        _ => {}
    }
}

fn csv_field(field: &str) -> String {
    if field.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

/// Replace a path's extension, keeping the stem.
fn with_extension(path: &Path, extension: &str) -> PathBuf {
    let mut owned = path.to_path_buf();
    owned.set_extension(extension);
    owned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn records_round_trip_through_sqlite() {
        let dir = tempfile::tempdir().unwrap();
        let store = TelemetryStore::open(dir.path().join("telemetry.sqlite"))
            .await
            .unwrap();
        store
            .record(&ToolCallRecord::new(
                "s1",
                "mcp_uc_browser_launch",
                true,
                12.5,
                serde_json::json!({"port": 9222}),
            ))
            .await
            .unwrap();
        store
            .record(&ToolCallRecord::new(
                "s2",
                "mcp_uc_locate_element",
                false,
                3.0,
                serde_json::json!({"tier": 3}),
            ))
            .await
            .unwrap();

        let all = store.rows(None).await.unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].tool, "mcp_uc_browser_launch");
        assert!(all[0].ok);
        assert_eq!(all[0].detail["port"], 9222);

        let filtered = store.rows(Some("s2")).await.unwrap();
        assert_eq!(filtered.len(), 1);
        assert!(!filtered[0].ok);
    }

    #[tokio::test]
    async fn json_export_writes_every_row() {
        let dir = tempfile::tempdir().unwrap();
        let store = TelemetryStore::open(dir.path().join("telemetry.sqlite"))
            .await
            .unwrap();
        store
            .record(&ToolCallRecord::new(
                "s1",
                "mcp_uc_interact_human",
                true,
                1.0,
                serde_json::json!({}),
            ))
            .await
            .unwrap();

        let output = dir.path().join("export.json");
        let report = store
            .export(None, &output, ExportFormat::Json, false)
            .await
            .unwrap();
        assert_eq!(report.rows, 1);
        assert!(report.captcha_summary.is_none());

        let document: Value = serde_json::from_slice(&std::fs::read(&output).unwrap()).unwrap();
        assert_eq!(document["row_count"], 1);
        assert_eq!(document["calls"][0]["tool"], "mcp_uc_interact_human");
    }

    #[tokio::test]
    async fn csv_export_respects_the_session_filter_and_handles_empty_results() {
        let dir = tempfile::tempdir().unwrap();
        let store = TelemetryStore::open(dir.path().join("telemetry.sqlite"))
            .await
            .unwrap();
        store
            .record(&ToolCallRecord::new(
                "s1",
                "mcp_uc_browser_launch",
                true,
                1.0,
                serde_json::json!({}),
            ))
            .await
            .unwrap();
        store
            .record(&ToolCallRecord::new(
                "s2",
                "mcp_uc_locate_element",
                false,
                2.0,
                serde_json::json!({"tier": 3}),
            ))
            .await
            .unwrap();

        let filtered = dir.path().join("filtered.csv");
        let report = store
            .export(Some("s2"), &filtered, ExportFormat::Csv, false)
            .await
            .unwrap();
        assert_eq!(report.rows, 1);
        let text = std::fs::read_to_string(&filtered).unwrap();
        assert!(text.starts_with("id,session_id,tool,ok,duration_ms,detail,recorded_at\r\n"));
        assert!(text.contains("s2,mcp_uc_locate_element,0"));
        assert!(!text.contains("s1"));

        let empty = dir.path().join("empty.csv");
        let report = store
            .export(Some("missing"), &empty, ExportFormat::Csv, false)
            .await
            .unwrap();
        assert_eq!(report.rows, 0);
        let text = std::fs::read_to_string(&empty).unwrap();
        assert_eq!(
            text,
            "id,session_id,tool,ok,duration_ms,detail,recorded_at\r\n"
        );
    }

    #[tokio::test]
    async fn telemetry_detail_omits_screenshots_and_truncates_long_text() {
        let dir = tempfile::tempdir().unwrap();
        let store = TelemetryStore::open(dir.path().join("telemetry.sqlite"))
            .await
            .unwrap();
        let long_text = "x".repeat(MAX_DETAIL_STRING + 100);
        store
            .record(&ToolCallRecord::new(
                "s1",
                "mcp_uc_screenshot",
                true,
                1.0,
                serde_json::json!({
                    "image_base64": "a".repeat(100_000),
                    "text": long_text,
                }),
            ))
            .await
            .unwrap();
        let rows = store.rows(None).await.unwrap();
        assert_eq!(rows.len(), 1);
        let image = rows[0].detail["image_base64"].as_str().unwrap();
        assert!(image.starts_with("<omitted from telemetry: 100000 base64 chars>"));
        let text = rows[0].detail["text"].as_str().unwrap();
        assert!(text.ends_with("chars omitted)"));
        assert!(text.len() < MAX_DETAIL_STRING + 100);
    }

    #[test]
    fn export_format_parsing_is_strict() {
        assert_eq!(ExportFormat::parse("JSON"), Some(ExportFormat::Json));
        assert_eq!(ExportFormat::parse(" both "), Some(ExportFormat::Both));
        assert_eq!(ExportFormat::parse("yaml"), None);
    }
}
