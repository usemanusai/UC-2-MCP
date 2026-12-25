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

/// Parse the documented mode names, rejecting anything else.
fn parse_mode(raw: &str) -> Result<RotationMode, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "static" => Ok(RotationMode::Static),
        "rotating" => Ok(RotationMode::Rotating),
        other => Err(format!(
            "mode must be 'static' or 'rotating' (got '{other}')"
        )),
    }
}

fn mode_name(mode: RotationMode) -> &'static str {
    match mode {
        RotationMode::Static => "static",
        RotationMode::Rotating => "rotating",
    }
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
    let mode = parse_mode(&args.mode).map_err(UcMcpError::InvalidArgument)?;
    let rotator = ProxyRotator::global();

    let mut rejected: Vec<Value> = Vec::new();
    let mut usable: Vec<String> = Vec::new();
    for raw in &args.proxies {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if validate_proxy(trimmed).is_none() {
            rejected.push(json!({
                "entry": crate::redact::redact_url(trimmed),
                "reason": "malformed proxy entry",
            }));
            continue;
        }
        if crate::redact::has_credentials(trimmed) {
            rejected.push(json!({
                "entry": crate::redact::redact_url(trimmed),
                "reason": "Chrome rejects credentials in --proxy-server; chain through scripts/residential-egress-proxy.js --allow-no-auth --upstream",
            }));
            continue;
        }
        usable.push(trimmed.to_string());
    }

    let accepted = if args.proxies.is_empty() {
        rotator.count()
    } else {
        rotator.load(&usable, mode)
    };

    let mut quality: Vec<Value> = Vec::new();
    if args.validate_asn && !usable.is_empty() {
        quality = assess_proxies(usable.clone(), args.asn_database.clone()).await?;
        for entry in &mut quality {
            crate::redact::redact_value(entry);
        }
    }

    if let Some(requested) = args.egress_proxy.as_deref() {
        let trimmed = requested.trim();
        if trimmed.is_empty() {
            state.set_egress_override(None).await;
        } else {
            crate::redact::validate_browser_proxy(trimmed).map_err(UcMcpError::InvalidArgument)?;
            state.set_egress_override(Some(trimmed.to_string())).await;
        }
    }

    let (session_binding, session_egress) = match state
        .sessions
        .resolve(args.session_id.as_deref())
        .await
    {
        Ok(handle) => {
            let mut session = handle.lock().await;
            crate::tools::browser::note_call(&mut session);
            (
                Some(json!({
                    "session_id": session.id,
                    "egress_proxy": session.egress_proxy.as_deref().map(crate::redact::redact_url),
                    "debug_port": session.port(),
                })),
                session.egress_proxy.clone(),
            )
        }
        Err(error) if args.session_id.is_some() => return Err(error),
        Err(_) => (None, None),
    };

    let desired_egress = state
        .egress_proxy()
        .await
        .unwrap_or_else(|| state.config.egress_proxy_or_default());

    let requires_relaunch = session_egress
        .as_deref()
        .map(|current| current != desired_egress)
        .unwrap_or(false);

    Ok(json!({
        "mode": mode_name(mode),
        "accepted": accepted,
        "rejected": rejected,
        "loaded": rotator.is_loaded(),
        "proxies": rotator.proxies().iter().map(|proxy| crate::redact::redact_url(proxy)).collect::<Vec<_>>(),
        "egress_proxy": crate::redact::redact_url(&desired_egress),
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
    fn tool_modes_are_validated_and_rendered_as_documented() {
        assert_eq!(parse_mode("static").unwrap(), RotationMode::Static);
        assert_eq!(parse_mode(" ROTATING ").unwrap(), RotationMode::Rotating);
        assert!(parse_mode("random").is_err());
        assert!(parse_mode("").is_err());
        assert_eq!(mode_name(RotationMode::Static), "static");
        assert_eq!(mode_name(RotationMode::Rotating), "rotating");
    }

    #[test]
    fn malformed_entries_are_rejected_before_loading() {
        assert!(validate_proxy("http://user:pass@1.2.3.4:8080").is_some());
        assert!(validate_proxy("not a proxy").is_none());
    }
}
