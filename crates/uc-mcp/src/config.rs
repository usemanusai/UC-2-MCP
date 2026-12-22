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
            egress_proxy: std::env::var(EGRESS_PROXY_ENV)
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()),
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

    #[test]
    fn unparsable_environment_values_fall_back() {
        std::env::set_var("UC_MCP_TEST_BAD", "not-a-number");
        assert_eq!(env_usize("UC_MCP_TEST_BAD"), None);
        assert_eq!(env_u64("UC_MCP_TEST_BAD"), None);
        std::env::remove_var("UC_MCP_TEST_BAD");
    }
}
