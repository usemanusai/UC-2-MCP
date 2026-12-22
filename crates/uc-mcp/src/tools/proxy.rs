//! Proxy configuration and egress binding.
//!
//! The rotator is a process-wide singleton in `uc-core`, so configuring it here
//! affects every subsequent launch. Egress binding is a Chrome launch flag, which
//! means an already-running session keeps the proxy it started with; the tool
//! reports that explicitly instead of pretending it re-bound a live browser.

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

use uc_browser::network::NetworkStealth;
use uc_core::proxy::{validate_proxy, ProxyRotator, RotationMode};

use crate::error::{ToolResult, UcMcpError};
use crate::state::ServerState;

/// Arguments for `mcp_uc_configure_proxy`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ConfigureProxyArgs {
    /// Proxy entries (`host:port`, `user:pass@host:port`, or a full URL).
    #[serde(default)]
    pub proxies: Vec<String>,
    /// `static` (insertion order) or `rotating` (random per request).
    #[serde(default = "default_mode")]
    pub mode: String,
    /// ARTEX recording proxy every launch egresses through.
    #[serde(default)]
    pub egress_proxy: Option<String>,
    /// Probe each proxy's ASN and residential status.
    #[serde(default)]
    pub validate_asn: bool,
    /// Path to a GeoLite2 ASN database for offline lookups.
    #[serde(default)]
    pub asn_database: Option<String>,
    /// Session whose current binding should be reported.
    #[serde(default)]
    pub session_id: Option<String>,
}

fn default_mode() -> String {
    "static".to_string()
}

/// Assess every proxy's ASN and residential status.
///
/// `NetworkStealth::validate_ip_quality` holds a `&dyn AsnLookup` across an
/// await, which makes its future non-`Send`; MCP tool handlers must be `Send`,
/// so the assessment runs on a blocking thread with its own current-thread
/// runtime instead of being dropped from the tool.
async fn assess_proxies(proxies: Vec<String>, database: Option<String>) -> ToolResult<Vec<Value>> {
    tokio::task::spawn_blocking(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| {
                UcMcpError::Unsupported(format!("could not start a runtime: {error}"))
            })?;
        runtime.block_on(async move {
            let mut stealth = NetworkStealth::new(proxies.clone());
            if let Some(database) = &database {
                stealth = stealth.with_database(database);
            }
            let mut quality = Vec::with_capacity(proxies.len());
            for proxy in &proxies {
                let assessment = stealth.validate_ip_quality(proxy).await;
                quality.push(json!({
                    "proxy": proxy,
                    "quality": assessment.to_json(),
                }));
            }
            Ok(quality)
        })
    })
    .await
    .map_err(|error| UcMcpError::Unsupported(format!("ASN assessment task failed: {error}")))?
}

/// Configure the rotator and report the effective egress.
pub async fn configure_proxy(state: &ServerState, args: ConfigureProxyArgs) -> ToolResult<Value> {
    let mode = RotationMode::parse(&args.mode);
    let rotator = ProxyRotator::global();

    let mut rejected: Vec<Value> = Vec::new();
    for raw in &args.proxies {
        if validate_proxy(raw).is_none() && !raw.trim().is_empty() {
            rejected.push(json!({"entry": raw, "reason": "malformed proxy entry"}));
        }
    }

    let accepted = if args.proxies.is_empty() {
        rotator.count()
    } else {
        rotator.load(&args.proxies, mode)
    };

    let mut quality: Vec<Value> = Vec::new();
    if args.validate_asn && !args.proxies.is_empty() {
        quality = assess_proxies(args.proxies.clone(), args.asn_database.clone()).await?;
    }

    let session_binding = match state.sessions.resolve(args.session_id.as_deref()).await {
        Ok(handle) => {
            let session = handle.lock().await;
            Some(json!({
                "session_id": session.id,
                "egress_proxy": session.egress_proxy,
                "debug_port": session.port(),
            }))
        }
        Err(_) => None,
    };

    let desired_egress = args
        .egress_proxy
        .clone()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| state.config.egress_proxy.clone())
        .unwrap_or_else(|| state.config.egress_proxy_or_default());

    let requires_relaunch = session_binding
        .as_ref()
        .and_then(|binding| binding.get("egress_proxy"))
        .and_then(Value::as_str)
        .map(|current| current != desired_egress)
        .unwrap_or(false);

    Ok(json!({
        "mode": mode.as_str(),
        "accepted": accepted,
        "rejected": rejected,
        "loaded": rotator.is_loaded(),
        "proxies": rotator.proxies(),
        "egress_proxy": desired_egress,
        "session_binding": session_binding,
        "requires_relaunch": requires_relaunch,
        "asn_quality": quality,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_modes_parse_from_the_tool_string() {
        assert_eq!(RotationMode::parse("static"), RotationMode::Static);
        assert_eq!(RotationMode::parse("rotating"), RotationMode::Rotating);
        assert_eq!(RotationMode::parse("random"), RotationMode::Rotating);
    }

    #[test]
    fn malformed_entries_are_rejected_before_loading() {
        assert!(validate_proxy("http://user:pass@1.2.3.4:8080").is_some());
        assert!(validate_proxy("not a proxy").is_none());
    }
}
