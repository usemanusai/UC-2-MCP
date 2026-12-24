//! Secret redaction for tool results and telemetry.
//!
//! Proxy URLs can carry credentials and provider solutions carry tokens. Both
//! cross the MCP boundary and land in the SQLite ledger, so they are redacted
//! before either happens.

use serde_json::Value;

/// Keys whose values are always secret.
const SENSITIVE_KEYS: [&str; 12] = [
    "api_key",
    "apikey",
    "password",
    "secret",
    "authorization",
    "proxy-authorization",
    "auth_token",
    "access_token",
    "refresh_token",
    "token",
    "private_key",
    "solution",
];

/// Replace the userinfo in a proxy URL with `<REDACTED>`.
///
/// Only actual proxy-shaped values are touched: a URL with a scheme whose
/// authority carries userinfo, or a schemeless `user:pass@host:port` entry.
/// An email address, an `@` in a URL path, or leading/trailing whitespace is
/// left exactly as it was, because this runs over every string in a tool
/// result, including page text and HTML.
pub fn redact_url(value: &str) -> String {
    let trimmed = value.trim();
    let redacted = redact_trimmed(trimmed);
    if redacted == trimmed {
        value.to_string()
    } else {
        redacted
    }
}

fn redact_trimmed(trimmed: &str) -> String {
    if let Some(scheme_end) = trimmed.find("://") {
        let (scheme, rest) = trimmed.split_at(scheme_end + 3);
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        if let Some(at) = authority.rfind('@') {
            return format!("{scheme}<REDACTED>@{}", &rest[at + 1..]);
        }
        return trimmed.to_string();
    }
    if uc_core::proxy::validate_proxy(trimmed).is_some() {
        if let Some(at) = trimmed.rfind('@') {
            return format!("<REDACTED>@{}", &trimmed[at + 1..]);
        }
    }
    trimmed.to_string()
}

/// Redact credentials inside free-form text, leaving everything else intact.
///
/// Error messages and page text can contain a proxy URL surrounded by prose.
/// This scans for `scheme://` URLs and schemeless `user:pass@host:port` tokens
/// without touching email addresses, `@` in URL paths, or whitespace.
pub fn redact_text(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(index) = rest.find("://") {
        let scheme_start = rest[..index]
            .rfind(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.')))
            .map(|position| position + 1)
            .unwrap_or(0);
        output.push_str(&rest[..scheme_start]);
        let after = &rest[index + 3..];
        let authority_end = after
            .find(|ch: char| {
                matches!(
                    ch,
                    '/' | '?'
                        | '#'
                        | ' '
                        | '\t'
                        | '\r'
                        | '\n'
                        | '"'
                        | '\''
                        | '<'
                        | '>'
                        | ')'
                        | ']'
                        | '}'
                        | ','
                )
            })
            .unwrap_or(after.len());
        let authority = &after[..authority_end];
        if let Some(at) = authority.rfind('@') {
            output.push_str(&rest[scheme_start..index + 3]);
            output.push_str("<REDACTED>@");
            output.push_str(&authority[at + 1..]);
            rest = &after[authority_end..];
        } else {
            output.push_str(&rest[scheme_start..index + 3 + authority_end]);
            rest = &after[authority_end..];
        }
    }
    output.push_str(rest);
    redact_schemeless_tokens(&output)
}

fn redact_schemeless_tokens(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut token = String::new();
    let flush = |token: &mut String, output: &mut String| {
        if token.is_empty() {
            return;
        }
        if uc_core::proxy::validate_proxy(token).is_some() && token.contains('@') {
            output.push_str(&redact_url(token));
        } else {
            output.push_str(token);
        }
        token.clear();
    };
    for ch in value.chars() {
        if ch.is_whitespace() {
            flush(&mut token, &mut output);
            output.push(ch);
        } else {
            token.push(ch);
        }
    }
    flush(&mut token, &mut output);
    output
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
            let redacted = redact_text(text);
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
    fn an_email_or_an_at_sign_in_a_path_is_not_a_credential() {
        assert_eq!(redact_url("support@example.com"), "support@example.com");
        assert_eq!(
            redact_url("Contact support@example.com for help"),
            "Contact support@example.com for help"
        );
        assert_eq!(
            redact_url("http://example.com/path@foo"),
            "http://example.com/path@foo"
        );
        assert_eq!(redact_url("  plain text  "), "  plain text  ");
    }

    #[test]
    fn embedded_proxy_urls_are_redacted_without_touching_surrounding_text() {
        assert_eq!(
            redact_text("proxy failed: http://user:pass@proxy.example:8080 (timeout)"),
            "proxy failed: http://<REDACTED>@proxy.example:8080 (timeout)"
        );
        assert_eq!(
            redact_text("user:pass@proxy.example:8080"),
            "<REDACTED>@proxy.example:8080"
        );
        assert_eq!(
            redact_text("Email support@example.com or visit http://example.com/path@foo"),
            "Email support@example.com or visit http://example.com/path@foo"
        );
    }

    #[test]
    fn redaction_leaves_page_text_alone() {
        let mut value = json!({
            "text": "Email support@example.com or visit http://example.com/path@foo",
            "html": "<a href=\"mailto:support@example.com\">support@example.com</a>",
            "token": "secret-token",
            "token_present": true
        });
        redact_value(&mut value);
        assert_eq!(
            value["text"],
            "Email support@example.com or visit http://example.com/path@foo"
        );
        assert_eq!(
            value["html"],
            "<a href=\"mailto:support@example.com\">support@example.com</a>"
        );
        assert_eq!(value["token"], "<REDACTED>");
        assert_eq!(value["token_present"], true);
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
