//! Secret redaction for tool results and telemetry.
//!
//! Proxy URLs can carry credentials and provider solutions carry tokens. Both
//! cross the MCP boundary and land in the SQLite ledger, so they are redacted
//! before either happens.

use serde_json::Value;

/// Keys whose values are always secret.
const SENSITIVE_KEYS: [&str; 10] = [
    "api_key",
    "apikey",
    "password",
    "secret",
    "authorization",
    "proxy-authorization",
    "auth_token",
    "access_token",
    "refresh_token",
    "solution",
];

/// Replace the userinfo in a proxy URL with `<REDACTED>`.
pub fn redact_url(value: &str) -> String {
    let trimmed = value.trim();
    if let Some(scheme_end) = trimmed.find("://") {
        let (scheme, rest) = trimmed.split_at(scheme_end + 3);
        if let Some(at) = rest.find('@') {
            return format!("{scheme}<REDACTED>@{}", &rest[at + 1..]);
        }
        return trimmed.to_string();
    }
    if let Some(at) = trimmed.find('@') {
        let host = &trimmed[at + 1..];
        if !host.is_empty() && !trimmed[..at].contains('/') {
            return format!("<REDACTED>@{host}");
        }
    }
    trimmed.to_string()
}

/// Whether a proxy entry carries a username or password.
pub fn has_credentials(value: &str) -> bool {
    redact_url(value).contains("<REDACTED>")
}

/// Reject a proxy URL Chrome cannot use.
///
/// Chrome's `--proxy-server` flag rejects credentials in the URL and fails the
/// navigation with `ERR_NO_SUPPORTED_PROXIES`. An authenticated upstream has to
/// sit behind an unauthenticated local listener, such as
/// `scripts/residential-egress-proxy.js --allow-no-auth --upstream ...`.
pub fn validate_browser_proxy(value: &str) -> Result<(), String> {
    if has_credentials(value) {
        return Err(format!(
            "egress proxy '{}' contains credentials; Chrome rejects credentials in --proxy-server. \
             Chain through an unauthenticated local listener (scripts/residential-egress-proxy.js \
             --allow-no-auth --upstream ...) or remove the credentials.",
            redact_url(value)
        ));
    }
    Ok(())
}

/// Redact secrets in a JSON value in place.
pub fn redact_value(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, entry) in map.iter_mut() {
                let lower = key.to_ascii_lowercase();
                if SENSITIVE_KEYS.iter().any(|sensitive| {
                    lower == *sensitive || lower.ends_with(&format!("_{sensitive}"))
                }) {
                    if !entry.is_null() && !entry.is_boolean() {
                        *entry = Value::String("<REDACTED>".to_string());
                    }
                    continue;
                }
                if lower == "egress_proxy" || lower == "proxies" {
                    redact_proxy_field(entry);
                    continue;
                }
                redact_value(entry);
            }
        }
        Value::Array(items) => {
            for item in items {
                redact_value(item);
            }
        }
        Value::String(text) => {
            let redacted = redact_url(text);
            if redacted != *text {
                *text = redacted;
            }
        }
        _ => {}
    }
}

fn redact_proxy_field(value: &mut Value) {
    match value {
        Value::String(text) => *text = redact_url(text),
        Value::Array(items) => {
            for item in items {
                if let Value::String(text) = item {
                    *text = redact_url(text);
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_proxy_url_loses_its_userinfo() {
        assert_eq!(
            redact_url("http://user:pass@proxy.example:8080"),
            "http://<REDACTED>@proxy.example:8080"
        );
        assert_eq!(
            redact_url("user:pass@proxy.example:8080"),
            "<REDACTED>@proxy.example:8080"
        );
        assert_eq!(
            redact_url("http://proxy.example:8080"),
            "http://proxy.example:8080"
        );
    }

    #[test]
    fn credentialed_proxies_are_rejected_for_chrome() {
        assert!(validate_browser_proxy("http://user:pass@proxy.example:8080").is_err());
        assert!(validate_browser_proxy("http://proxy.example:8080").is_ok());
    }

    #[test]
    fn sensitive_keys_and_proxy_urls_are_redacted() {
        let mut value = json!({
            "api_key": "sk-live",
            "solution": {"gRecaptchaResponse": "token"},
            "egress_proxy": "http://user:pass@proxy.example:8080",
            "proxies": ["http://user:pass@a.example:1", "http://b.example:2"],
            "token_present": true,
            "nested": {"password": "hunter2"}
        });
        redact_value(&mut value);
        assert_eq!(value["api_key"], "<REDACTED>");
        assert_eq!(value["solution"], "<REDACTED>");
        assert_eq!(
            value["egress_proxy"],
            "http://<REDACTED>@proxy.example:8080"
        );
        assert_eq!(value["proxies"][0], "http://<REDACTED>@a.example:1");
        assert_eq!(value["proxies"][1], "http://b.example:2");
        assert_eq!(value["token_present"], true);
        assert_eq!(value["nested"]["password"], "<REDACTED>");
    }
}
