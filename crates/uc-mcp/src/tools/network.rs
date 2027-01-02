//! `mcp_uc_capture_network` — HAR 1.2, API inventory, and OpenAPI capture.
//!
//! Every session enables the CDP Network domain before its first navigation,
//! and the recorder ingests events at each tool boundary. This tool pumps any
//! remaining buffered events, fetches response bodies while Chrome still holds
//! them, and returns the redacted artifacts.

use chrono::{SecondsFormat, Utc};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::error::{ToolResult, UcMcpError};
use crate::network_capture::{
    capture_response_bodies, flush_events, pump_events, write_network_artifacts,
    DEFAULT_CAPTURE_IDLE_MS, DEFAULT_CAPTURE_MAX_MS, DEFAULT_MAX_BODY_BYTES,
};
use crate::session::BrowserSession;
use crate::state::ServerState;
use crate::tools::browser::note_call;

/// Arguments for `mcp_uc_capture_network`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct CaptureNetworkArgs {
    /// Session to capture; defaults to the most recent one.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Return the HAR 1.2 document. Defaults to true.
    #[serde(default = "default_true")]
    pub include_har: bool,
    /// Return the API endpoint inventory and inferred schemas. Defaults to true.
    #[serde(default = "default_true")]
    pub include_api: bool,
    /// Return the inferred OpenAPI 3.1 document. Defaults to true.
    #[serde(default = "default_true")]
    pub include_openapi: bool,
    /// Fetch response bodies with `Network.getResponseBody`. Defaults to true.
    #[serde(default = "default_true")]
    pub include_response_bodies: bool,
    /// Idle window for pumping network events, in milliseconds.
    #[serde(default = "default_idle_ms")]
    pub idle_ms: u64,
    /// Maximum window for pumping network events, in milliseconds.
    #[serde(default = "default_max_ms")]
    pub max_ms: u64,
    /// Optional cap on retained HTTP entries. The session default is 1000.
    #[serde(default)]
    pub max_entries: Option<u64>,
    /// Cap on each captured request or response body, in bytes.
    #[serde(default = "default_max_body_bytes")]
    pub max_body_bytes: u64,
    /// Write `har.json`, `api.json`, and `openapi.json` into this directory.
    #[serde(default)]
    pub output_dir: Option<String>,
    /// Navigate the session to this URL before pumping and capturing.
    #[serde(default)]
    pub navigate_url: Option<String>,
    /// Clear the session recorder after building the response.
    #[serde(default)]
    pub reset: bool,
}

fn default_true() -> bool {
    true
}

fn default_idle_ms() -> u64 {
    DEFAULT_CAPTURE_IDLE_MS
}

fn default_max_ms() -> u64 {
    DEFAULT_CAPTURE_MAX_MS
}

fn default_max_body_bytes() -> u64 {
    DEFAULT_MAX_BODY_BYTES as u64
}

/// Options shared by `mcp_uc_capture_network` and the page-evidence tool.
#[derive(Debug, Clone)]
pub struct NetworkArtifactRequest {
    /// Include the HAR document.
    pub include_har: bool,
    /// Include the API inventory.
    pub include_api: bool,
    /// Include the OpenAPI document.
    pub include_openapi: bool,
    /// Fetch response bodies.
    pub include_response_bodies: bool,
    /// Cap on each captured body, in bytes.
    pub max_body_bytes: u64,
    /// Optional directory for artifact files.
    pub output_dir: Option<String>,
}

/// Build the network artifacts for a live session.
pub async fn capture_network_artifacts(
    session: &mut BrowserSession,
    request: &NetworkArtifactRequest,
) -> ToolResult<Value> {
    flush_events(&mut session.cdp, &mut session.network);
    let max_body_bytes = usize::try_from(request.max_body_bytes)
        .unwrap_or(usize::MAX)
        .clamp(1, 64 * 1024 * 1024);
    let body_capture = if request.include_response_bodies {
        let summary =
            capture_response_bodies(&mut session.cdp, &mut session.network, max_body_bytes).await;
        flush_events(&mut session.cdp, &mut session.network);
        summary
    } else {
        json!({"enabled": false, "max_body_bytes": max_body_bytes})
    };
    let title = session.cdp.title().await.unwrap_or_default();
    let summary = session.network.summary();
    let har = if request.include_har {
        Some(
            session
                .network
                .to_har(&title, request.include_response_bodies),
        )
    } else {
        None
    };
    let api = if request.include_api {
        Some(session.network.to_api())
    } else {
        None
    };
    let openapi = if request.include_openapi {
        Some(session.network.to_openapi())
    } else {
        None
    };
    let artifacts = if let Some(directory) = request.output_dir.as_deref() {
        Some(
            write_network_artifacts(directory, har.as_ref(), api.as_ref(), openapi.as_ref())
                .await?,
        )
    } else {
        None
    };
    let mut payload = Map::new();
    payload.insert("network_summary".to_string(), summary);
    payload.insert("body_capture".to_string(), body_capture);
    if let Some(har) = har {
        payload.insert("har".to_string(), har);
    }
    if let Some(api) = api {
        payload.insert("api".to_string(), api);
    }
    if let Some(openapi) = openapi {
        payload.insert("openapi".to_string(), openapi);
    }
    if let Some(artifacts) = artifacts {
        payload.insert("artifacts".to_string(), artifacts);
    }
    Ok(Value::Object(payload))
}

/// Capture HAR/API/OpenAPI artifacts for a live session.
pub async fn capture_network(state: &ServerState, args: CaptureNetworkArgs) -> ToolResult<Value> {
    let handle = state.sessions.resolve(args.session_id.as_deref()).await?;
    let mut session = handle.lock().await;
    note_call(&mut session);
    let session_id = session.id.clone();

    if let Some(url) = args
        .navigate_url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
    {
        session.cdp.navigate(url).await?;
    }
    if let Some(max_entries) = args.max_entries {
        if max_entries == 0 {
            return Err(UcMcpError::InvalidArgument(
                "max_entries must be at least 1".to_string(),
            ));
        }
        session
            .network
            .set_max_entries(usize::try_from(max_entries).unwrap_or(usize::MAX));
    }
    let pump = {
        let BrowserSession { cdp, network, .. } = &mut *session;
        pump_events(
            cdp,
            network,
            args.idle_ms.min(60_000),
            args.max_ms.clamp(1, 300_000),
        )
        .await
    };
    let request = NetworkArtifactRequest {
        include_har: args.include_har,
        include_api: args.include_api,
        include_openapi: args.include_openapi,
        include_response_bodies: args.include_response_bodies,
        max_body_bytes: args.max_body_bytes,
        output_dir: args.output_dir.clone(),
    };
    let payload = capture_network_artifacts(&mut session, &request).await?;
    let url = session.cdp.current_url().await.unwrap_or_default();
    let title = session.cdp.title().await.unwrap_or_default();
    let mut result = Map::new();
    result.insert("session_id".to_string(), json!(session_id));
    result.insert("url".to_string(), json!(url));
    result.insert("title".to_string(), json!(title));
    result.insert(
        "captured_at".to_string(),
        json!(Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)),
    );
    result.insert("pump".to_string(), pump);
    if let Value::Object(payload) = payload {
        for (key, value) in payload {
            result.insert(key, value);
        }
    }
    if args.reset {
        session.network.reset();
        result.insert("reset".to_string(), json!(true));
    }
    Ok(Value::Object(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_enable_every_artifact() {
        let args: CaptureNetworkArgs = serde_json::from_value(json!({})).expect("defaults");
        assert!(args.include_har);
        assert!(args.include_api);
        assert!(args.include_openapi);
        assert!(args.include_response_bodies);
        assert_eq!(args.idle_ms, DEFAULT_CAPTURE_IDLE_MS);
        assert_eq!(args.max_ms, DEFAULT_CAPTURE_MAX_MS);
        assert_eq!(args.max_body_bytes, DEFAULT_MAX_BODY_BYTES as u64);
        assert!(args.max_entries.is_none());
        assert!(args.output_dir.is_none());
        assert!(args.navigate_url.is_none());
        assert!(!args.reset);
    }

    #[test]
    fn explicit_arguments_deserialize() {
        let args: CaptureNetworkArgs = serde_json::from_value(json!({
            "session_id": "session-1",
            "include_har": false,
            "include_api": false,
            "include_openapi": false,
            "include_response_bodies": false,
            "idle_ms": 100,
            "max_ms": 1000,
            "max_entries": 25,
            "max_body_bytes": 4096,
            "output_dir": "artifacts",
            "navigate_url": "https://example.com",
            "reset": true
        }))
        .expect("explicit");
        assert_eq!(args.session_id.as_deref(), Some("session-1"));
        assert!(!args.include_har);
        assert!(!args.include_api);
        assert!(!args.include_openapi);
        assert!(!args.include_response_bodies);
        assert_eq!(args.idle_ms, 100);
        assert_eq!(args.max_ms, 1000);
        assert_eq!(args.max_entries, Some(25));
        assert_eq!(args.max_body_bytes, 4096);
        assert_eq!(args.output_dir.as_deref(), Some("artifacts"));
        assert_eq!(args.navigate_url.as_deref(), Some("https://example.com"));
        assert!(args.reset);
    }
}
