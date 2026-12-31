//! `mcp_uc_capture_page_evidence` — the REA capture bridge as a tool.
//!
//! The `rea-extractor` extension answers two page questions over CDP: the login
//! form's resilient selectors and the passive anti-bot verdict. This tool asks
//! both for the current page of a live session and returns them as one evidence
//! record, so an agent can type into the right fields and know whether the page
//! is behind a challenge without guessing either.
//!
//! Nothing here fills a field: UC types credentials itself through
//! `Input.insertText`, and a verdict is reported exactly as the extension
//! measured it.

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

use uc_browser::rea_bridge::{
    capture_login_form_with, challenge_verdict_with, live_selectors_with, page_snapshot_with,
    ReaPageSnapshotOptions, DEFAULT_BRIDGE_ATTEMPTS, DEFAULT_BRIDGE_TIMEOUT_MS,
};

use crate::error::ToolResult;
use crate::state::ServerState;
use crate::tools::browser::note_call;

/// Arguments for `mcp_uc_capture_page_evidence`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct CapturePageEvidenceArgs {
    /// Session to inspect; defaults to the most recent one.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Deadline for one bridge round trip, in milliseconds.
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    /// Attempts per bridge command before the call is reported as failed.
    #[serde(default = "default_attempts")]
    pub attempts: u32,
    /// Skip the login-form capture and ask only for the challenge verdict.
    #[serde(default)]
    pub challenge_only: bool,
    /// Include the extension's live selector map for the tab.
    #[serde(default = "default_true")]
    pub include_live_map: bool,
    /// Re-capture the page instead of reading the warm map.
    #[serde(default)]
    pub force_live_refresh: bool,
    /// Include the page snapshot: HTML, text, forms, storage keys, and the
    /// post-login read. Off by default because the HTML alone can be hundreds
    /// of kilobytes.
    #[serde(default)]
    pub include_snapshot: bool,
    /// Within the snapshot, return the page's HTML. Defaults to true.
    #[serde(default = "default_true")]
    pub include_html: bool,
    /// Within the snapshot, return the page's visible text. Defaults to true.
    #[serde(default = "default_true")]
    pub include_text: bool,
    /// Cap on each returned HTML string, in characters.
    #[serde(default = "default_max_html_bytes")]
    pub max_html_bytes: u64,
    /// Cap on the returned visible text, in characters.
    #[serde(default = "default_max_text_chars")]
    pub max_text_chars: u64,
    /// Cap on every list in the snapshot.
    #[serde(default = "default_max_list_items")]
    pub max_list_items: u64,
    /// Answer from the page DOM when the rea-extractor extension does not
    /// answer. The record then reports "solver": "dom-probe" and the bridge
    /// error in "fallback_reason", so a fallback is never mistaken for the
    /// extension. Turn this off to make a missing extension a hard error.
    #[serde(default = "default_true")]
    pub allow_dom_fallback: bool,
}

fn default_max_html_bytes() -> u64 {
    ReaPageSnapshotOptions::default().max_html_bytes
}

fn default_max_text_chars() -> u64 {
    ReaPageSnapshotOptions::default().max_text_chars
}

fn default_max_list_items() -> u64 {
    ReaPageSnapshotOptions::default().max_list_items
}

fn default_true() -> bool {
    true
}

fn default_timeout_ms() -> u64 {
    DEFAULT_BRIDGE_TIMEOUT_MS
}

fn default_attempts() -> u32 {
    DEFAULT_BRIDGE_ATTEMPTS
}

/// Capture the login form and the challenge verdict for the current page.
pub async fn capture_page_evidence(
    state: &ServerState,
    args: CapturePageEvidenceArgs,
) -> ToolResult<Value> {
    let handle = state.sessions.resolve(args.session_id.as_deref()).await?;
    let mut session = handle.lock().await;
    note_call(&mut session);

    let session_id = session.id.clone();
    let url = session.cdp.current_url().await.unwrap_or_default();
    let title = session.cdp.title().await.unwrap_or_default();

    let timeout_ms = args.timeout_ms.max(1);
    let attempts = args.attempts.max(1);
    let mut fallback_reason: Option<String> = None;

    let challenge = match challenge_verdict_with(&mut session.cdp, timeout_ms, attempts).await {
        Ok(verdict) => verdict,
        Err(error) if args.allow_dom_fallback => {
            fallback_reason = Some(error.to_string());
            uc_browser::dom_probe::challenge_verdict(&mut session.cdp).await?
        }
        Err(error) => return Err(error.into()),
    };

    let login_form = if args.challenge_only {
        None
    } else {
        match capture_login_form_with(&mut session.cdp, timeout_ms, attempts).await {
            Ok(capture) => Some(capture),
            Err(error) if args.allow_dom_fallback => {
                fallback_reason.get_or_insert_with(|| error.to_string());
                Some(uc_browser::dom_probe::login_form(&mut session.cdp).await?)
            }
            Err(error) => return Err(error.into()),
        }
    };

    let mut result = json!({
        "session_id": session_id,
        "url": url,
        "title": title,
        "solver": "rea-extractor",
        "challenge": challenge,
        "challenge_clear": challenge.is_clear(),
        "timeout_ms": timeout_ms,
        "attempts": attempts,
        "fallback_reason": Value::Null,
    });

    if args.include_live_map {
        match live_selectors_with(
            &mut session.cdp,
            args.force_live_refresh,
            timeout_ms,
            attempts,
        )
        .await
        {
            Ok(live) => {
                let map = result.as_object_mut().expect("object literal above");
                map.insert(
                    "live_map".to_string(),
                    json!({
                        "url": live.url,
                        "title": live.title,
                        "age_ms": live.age_ms,
                        "stale": live.stale,
                        "total_elements": live.total_elements,
                        "unique_selectors": live.unique_selectors,
                        "shadow_roots_pierced": live.shadow_roots_pierced,
                        "iframes_pierced": live.iframes_pierced,
                        "selectors": live.selectors,
                    }),
                );
            }
            Err(error) => {
                // The live selector map is the extension's own feed and has no
                // DOM twin; the DOM capture above still returns the selectors
                // the login form needs.
                let map = result.as_object_mut().expect("object literal above");
                map.insert("live_map".to_string(), Value::Null);
                map.insert("live_map_source".to_string(), json!("unavailable"));
                map.insert("live_map_error".to_string(), json!(error.to_string()));
            }
        }
    }

    if let Some(capture) = &login_form {
        let map = result.as_object_mut().expect("object literal above");
        map.insert("login_form".to_string(), json!(capture));
        map.insert(
            "has_credentials".to_string(),
            json!(capture.has_credentials()),
        );
        map.insert(
            "selectors".to_string(),
            json!({
                "username": capture.username,
                "password": capture.password,
                "submit": capture.submit,
            }),
        );
    }

    if args.include_snapshot {
        let options = ReaPageSnapshotOptions {
            include_html: args.include_html,
            include_text: args.include_text,
            max_html_bytes: args.max_html_bytes,
            max_text_chars: args.max_text_chars,
            max_list_items: args.max_list_items,
        };
        let snapshot =
            match page_snapshot_with(&mut session.cdp, options, timeout_ms, attempts).await {
                Ok(snapshot) => snapshot,
                Err(error) if args.allow_dom_fallback => {
                    fallback_reason.get_or_insert_with(|| error.to_string());
                    uc_browser::dom_probe::page_snapshot(&mut session.cdp, options).await?
                }
                Err(error) => return Err(error.into()),
            };
        let map = result.as_object_mut().expect("object literal above");
        map.insert("snapshot".to_string(), snapshot.to_json());
        map.insert(
            "post_login".to_string(),
            json!({
                "authenticated": snapshot.post_login.authenticated,
                "signals": snapshot.post_login.signals,
                "has_password_field": snapshot.post_login.has_password_field,
            }),
        );
        map.insert("html_truncated".to_string(), json!(snapshot.html.truncated));
        map.insert("html_sha256".to_string(), json!(snapshot.html.sha256));
    }

    if let Some(reason) = fallback_reason {
        let map = result.as_object_mut().expect("object literal above");
        map.insert("solver".to_string(), json!("dom-probe"));
        map.insert("fallback_reason".to_string(), json!(reason));
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_bridge_constants() {
        assert_eq!(default_timeout_ms(), DEFAULT_BRIDGE_TIMEOUT_MS);
        assert_eq!(default_attempts(), DEFAULT_BRIDGE_ATTEMPTS);
    }

    #[test]
    fn arguments_deserialize_with_defaults() {
        let args: CapturePageEvidenceArgs = serde_json::from_value(json!({})).expect("defaults");
        assert!(args.session_id.is_none());
        assert_eq!(args.timeout_ms, DEFAULT_BRIDGE_TIMEOUT_MS);
        assert_eq!(args.attempts, DEFAULT_BRIDGE_ATTEMPTS);
        assert!(!args.challenge_only);
        assert!(args.include_live_map);
        assert!(!args.force_live_refresh);
        assert!(!args.include_snapshot);
        assert!(args.include_html);
        assert!(args.include_text);
        assert!(args.allow_dom_fallback);
        assert_eq!(args.max_html_bytes, 512_000);
        assert_eq!(args.max_text_chars, 64_000);
        assert_eq!(args.max_list_items, 50);

        let args: CapturePageEvidenceArgs = serde_json::from_value(json!({
            "session_id": "session-abc",
            "timeout_ms": 2500,
            "attempts": 3,
            "challenge_only": true,
            "include_live_map": false,
            "force_live_refresh": true,
            "include_snapshot": true,
            "include_html": false,
            "include_text": false,
            "max_html_bytes": 4096,
            "max_text_chars": 128,
            "max_list_items": 5,
            "allow_dom_fallback": false
        }))
        .expect("explicit");
        assert_eq!(args.session_id.as_deref(), Some("session-abc"));
        assert_eq!(args.timeout_ms, 2500);
        assert_eq!(args.attempts, 3);
        assert!(args.challenge_only);
        assert!(!args.include_live_map);
        assert!(args.force_live_refresh);
        assert!(args.include_snapshot);
        assert!(!args.include_html);
        assert!(!args.include_text);
        assert_eq!(args.max_html_bytes, 4096);
        assert_eq!(args.max_text_chars, 128);
        assert_eq!(args.max_list_items, 5);
        assert!(!args.allow_dom_fallback);
    }
}
