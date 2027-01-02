//! Tool implementations.
//!
//! Each module owns one subsystem of the UC-2 engine and exposes it as MCP
//! tools. Handlers stay thin: they validate arguments, resolve a session, call
//! the existing UC-2 API, and hand the result back through [`finish_call`] so
//! telemetry is recorded in one place.

pub mod browser;
pub mod challenge;
pub mod evidence;
pub mod extension_forge;
pub mod interact;
pub mod locate;
pub mod network;
pub mod proxy;
pub mod seed;
pub mod solvers;
pub mod telemetry;

use std::time::Instant;

use rmcp::model::{CallToolResult, ContentBlock, ErrorData};
use serde_json::Value;

use crate::error::ToolResult;
use crate::state::ServerState;
use crate::telemetry::ToolCallRecord;

/// Build a successful tool result.
///
/// The JSON payload is rendered as a text block because MCP clients (ARTEX
/// included) read `content[].text`; the same value is also attached as
/// `structuredContent` for clients that understand it.
pub fn json_result(value: Value) -> CallToolResult {
    let text = serde_json::to_string_pretty(&value)
        .unwrap_or_else(|error| format!("{{\"error\":\"could not render result: {error}\"}}"));
    let mut result = CallToolResult::success(vec![ContentBlock::text(text)]);
    result.structured_content = Some(value);
    result
}

/// Build a tool-level error result the caller can read.
pub fn error_result(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message.into())])
}

/// Record the call and convert the outcome into a transport result.
///
/// A caller mistake becomes a JSON-RPC `invalid_params` error; a subsystem
/// failure becomes a tool-level error result so the message survives into the
/// worker's transcript instead of being rendered as an opaque protocol error.
pub async fn finish_call(
    state: &ServerState,
    tool: &'static str,
    session_id: Option<&str>,
    started: Instant,
    outcome: ToolResult<Value>,
) -> Result<CallToolResult, ErrorData> {
    let duration_ms = started.elapsed().as_secs_f64() * 1000.0;
    let session = session_id.unwrap_or("-").to_string();

    match outcome {
        Ok(mut value) => {
            crate::redact::redact_value(&mut value);
            let record = ToolCallRecord::new(&session, tool, true, duration_ms, value.clone());
            if let Err(error) = state.telemetry.record(&record).await {
                tracing::warn!("[uc-mcp] telemetry write failed for {tool}: {error}");
            }
            tracing::info!(
                tool,
                session = %session,
                duration_ms,
                "tool call completed"
            );
            Ok(json_result(value))
        }
        Err(error) => {
            let message = redacted_error(&error);
            let mut detail = serde_json::json!({
                "error": message,
                "caller_error": error.is_caller_error(),
            });
            crate::redact::redact_value(&mut detail);
            let record = ToolCallRecord::new(&session, tool, false, duration_ms, detail);
            if let Err(write_error) = state.telemetry.record(&record).await {
                tracing::warn!("[uc-mcp] telemetry write failed for {tool}: {write_error}");
            }
            tracing::warn!(
                tool,
                session = %session,
                duration_ms,
                error = %message,
                "tool call failed"
            );
            if error.is_caller_error() {
                Err(ErrorData::invalid_params(message, None))
            } else {
                Ok(error_result(message))
            }
        }
    }
}

/// Error text with proxy credentials removed before it reaches logs or callers.
fn redacted_error(error: &crate::error::UcMcpError) -> String {
    crate::redact::redact_text(&error.to_string())
}

/// Render a `serde_json::Value` from any serialisable payload.
pub fn to_value<T: serde::Serialize>(payload: &T) -> ToolResult<Value> {
    Ok(serde_json::to_value(payload)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_results_carry_both_text_and_structure() {
        let result = json_result(serde_json::json!({"ok": true}));
        assert_eq!(result.is_error, Some(false));
        assert_eq!(result.content.len(), 1);
        assert!(result.structured_content.is_some());
        let text = result.content[0]
            .as_text()
            .expect("text block")
            .text
            .clone();
        assert!(text.contains("\"ok\": true"));
    }

    #[test]
    fn error_text_is_redacted_before_it_reaches_callers() {
        let error = crate::error::UcMcpError::InvalidArgument(
            "proxy http://user:pass@proxy.example:8080 failed".to_string(),
        );
        let message = redacted_error(&error);
        assert!(message.contains("http://<REDACTED>@proxy.example:8080"));
        assert!(!message.contains("user:pass"));
    }

    #[test]
    fn error_results_are_flagged() {
        let result = error_result("boom");
        assert_eq!(result.is_error, Some(true));
        assert_eq!(
            result.content[0].as_text().expect("text block").text,
            "boom"
        );
    }
}
