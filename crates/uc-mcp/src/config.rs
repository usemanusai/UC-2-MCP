//! Server configuration resolved from the environment.
//!
//! ARTEX starts the server as a child process and passes configuration through
//! `env`, so every knob is an environment variable with a documented default.
//! Nothing here reads a file the operator did not point at.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// Environment variable naming the UC-2 settings document.
pub const SETTINGS_PATH_ENV: &str = "UC_SETTINGS_PATH";

/// Environment variable naming the ARTEX recording proxy.
pub const EGRESS_PROXY_ENV: &str = "ARTEX_EGRESS_PROXY_URL";

/// Proxy variables ARTEX exports into a task's MCP container, highest first.
///
/// The runner sets these to the task's scoped egress proxy and the MCP server
/// inherits them, so a containerised launch binds the right proxy without any
/// per-task configuration.
pub const CONTAINER_PROXY_ENVS: [&str; 4] =
    ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"];

/// Environment variable overriding the telemetry database path.
pub const TELEMETRY_DB_ENV: &str = "UC_MCP_TELEMETRY_DB";

/// Environment variable overriding the profile sandbox root.
pub const PROFILE_ROOT_ENV: &str = "UC_MCP_PROFILE_ROOT";

/// Environment variable pinning the Chrome binary.
pub const CHROME_BINARY_ENV: &str = "UC_MCP_CHROME_BINARY";

/// Environment variable bounding concurrent browser sessions.
pub const MAX_SESSIONS_ENV: &str = "UC_MCP_MAX_SESSIONS";

/// Environment variable bounding a single tool call.
pub const TOOL_TIMEOUT_ENV: &str = "UC_MCP_TOOL_TIMEOUT_SECS";

/// Default ARTEX recording proxy, matching the compose service name.
pub const DEFAULT_EGRESS_PROXY: &str = "http://artex-egress-proxy:8788";

/// Default concurrent session ceiling.
pub const DEFAULT_MAX_SESSIONS: usize = 8;

/// Default per-call deadline.
pub const DEFAULT_TOOL_TIMEOUT_SECS: u64 = 300;

/// Resolved server configuration.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// Optional UC-2 settings document (`UC_SETTINGS_PATH`).
    pub settings_path: Option<PathBuf>,
    /// ARTEX recording proxy every launch egresses through.
    pub egress_proxy: Option<String>,
    /// SQLite database holding tool-call telemetry.
    pub telemetry_db: PathBuf,
    /// Root directory for isolated Chrome profiles.
    pub profile_root: PathBuf,
    /// Chrome binary override; discovery runs when unset.
    pub chrome_binary: Option<PathBuf>,
    /// Concurrent session ceiling.
    pub max_sessions: usize,
    /// Per-call deadline.
    pub tool_timeout: Duration,
}

impl ServerConfig {
    /// Resolve configuration from the process environment.
    pub fn from_env() -> Self {
        let data_dir = default_data_dir();
        ServerConfig {
            settings_path: std::env::var_os(SETTINGS_PATH_ENV).map(PathBuf::from),
            egress_proxy: resolve_egress_proxy(),
            telemetry_db: std::env::var_os(TELEMETRY_DB_ENV)
                .map(PathBuf::from)
                .unwrap_or_else(|| data_dir.join("uc-mcp-telemetry.sqlite")),
            profile_root: std::env::var_os(PROFILE_ROOT_ENV)
                .map(PathBuf::from)
                .unwrap_or_else(|| data_dir.join("uc-mcp-profiles")),
            chrome_binary: std::env::var_os(CHROME_BINARY_ENV).map(PathBuf::from),
            max_sessions: env_usize(MAX_SESSIONS_ENV).unwrap_or(DEFAULT_MAX_SESSIONS),
            tool_timeout: Duration::from_secs(
                env_u64(TOOL_TIMEOUT_ENV).unwrap_or(DEFAULT_TOOL_TIMEOUT_SECS),
            ),
        }
    }

    /// Egress proxy to bind, falling back to the ARTEX default.
    pub fn egress_proxy_or_default(&self) -> String {
        self.egress_proxy
            .clone()
            .unwrap_or_else(|| DEFAULT_EGRESS_PROXY.to_string())
    }

    /// Profile sandbox directory for one session.
    pub fn profile_dir_for(&self, session_id: &str) -> PathBuf {
        self.profile_root.join(session_id)
    }
}

/// Resolve the egress proxy a launch should bind.
///
/// `ARTEX_EGRESS_PROXY_URL` wins because it is explicit. Otherwise the task's
/// scoped proxy is taken from the container environment: ARTEX exports it as
/// `HTTP(S)_PROXY` and deliberately omits `ALL_PROXY`, because Chromium prefers
/// `all_proxy` and cannot parse the `socks5h` scheme it carries.
pub fn resolve_egress_proxy() -> Option<String> {
    resolve_egress_proxy_from(|name| std::env::var(name).ok())
}

/// Resolve the egress proxy against an arbitrary variable lookup.
///
/// Split out so the precedence can be tested without mutating the process
/// environment, which is shared with every other test in the binary.
pub fn resolve_egress_proxy_from<F>(lookup: F) -> Option<String>
where
    F: Fn(&str) -> Option<String>,
{
    let clean = |value: Option<String>| {
        value
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
    };

    if let Some(explicit) = clean(lookup(EGRESS_PROXY_ENV)) {
        return Some(explicit);
    }
    for name in CONTAINER_PROXY_ENVS {
        if let Some(value) = clean(lookup(name)) {
            return Some(value);
        }
    }
    None
}

/// Platform data directory, honouring `UC_DATA_DIR`.
pub fn default_data_dir() -> PathBuf {
    if let Some(path) = std::env::var_os("UC_DATA_DIR") {
        return PathBuf::from(path);
    }
    // The reporting crate already resolves the canonical UC data directory.
    if let Some(parent) = uc_reporting::captcha_stats::default_path().parent() {
        return parent.to_path_buf();
    }
    std::env::temp_dir().join("uc")
}

/// Read a `usize` environment variable, ignoring unparsable values.
pub fn env_usize(name: &str) -> Option<usize> {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|value| *value > 0)
}

/// Read a `u64` environment variable, ignoring unparsable values.
pub fn env_u64(name: &str) -> Option<u64> {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|value| *value > 0)
}

/// Ensure `path` exists as a directory.
pub fn ensure_dir(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    std::fs::create_dir_all(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_documented_contract() {
        let config = ServerConfig {
            settings_path: None,
            egress_proxy: None,
            telemetry_db: PathBuf::from("t.sqlite"),
            profile_root: PathBuf::from("profiles"),
            chrome_binary: None,
            max_sessions: DEFAULT_MAX_SESSIONS,
            tool_timeout: Duration::from_secs(DEFAULT_TOOL_TIMEOUT_SECS),
        };
        assert_eq!(config.egress_proxy_or_default(), DEFAULT_EGRESS_PROXY);
        assert_eq!(
            config.profile_dir_for("abc"),
            PathBuf::from("profiles").join("abc")
        );
    }

    fn lookup<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_string())
        }
    }

    #[test]
    fn an_explicit_egress_proxy_wins_over_the_container_proxy() {
        let vars = lookup(&[
            (EGRESS_PROXY_ENV, "http://explicit:8788"),
            ("HTTP_PROXY", "http://task-proxy:3128"),
        ]);
        assert_eq!(
            resolve_egress_proxy_from(vars).as_deref(),
            Some("http://explicit:8788")
        );
    }

    #[test]
    fn the_container_proxy_is_used_when_nothing_explicit_is_set() {
        let vars = lookup(&[("HTTPS_PROXY", "http://task-proxy:3128")]);
        assert_eq!(
            resolve_egress_proxy_from(vars).as_deref(),
            Some("http://task-proxy:3128")
        );
    }

    #[test]
    fn https_wins_over_http_and_blank_values_are_skipped() {
        let vars = lookup(&[("HTTPS_PROXY", "   "), ("HTTP_PROXY", "http://plain:3128")]);
        assert_eq!(
            resolve_egress_proxy_from(vars).as_deref(),
            Some("http://plain:3128")
        );
    }

    #[test]
    fn no_proxy_variables_resolves_to_none() {
        assert_eq!(resolve_egress_proxy_from(lookup(&[])), None);
    }

    #[test]
    fn unparsable_environment_values_fall_back() {
        std::env::set_var("UC_MCP_TEST_BAD", "not-a-number");
        assert_eq!(env_usize("UC_MCP_TEST_BAD"), None);
        assert_eq!(env_u64("UC_MCP_TEST_BAD"), None);
        std::env::remove_var("UC_MCP_TEST_BAD");
    }
}
