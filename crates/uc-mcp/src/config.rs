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

/// Point `HOME` at a directory Chrome can write to.
///
/// Chrome keeps its crash database and XDG state under `HOME`. ARTEX mounts a
/// 128 MB tmpfs at `/home/exec` that is owned by root, so a container running as
/// the image's unprivileged uid cannot create those directories: Chrome aborts
/// with `chrome_crashpad_handler: --database is required` before it ever opens
/// its DevTools port, and the launch surfaces only as a port timeout.
///
/// The profile root is always writable because every session creates its
/// profile there, so it is the fallback. Returns the directory that replaced
/// `HOME`, or `None` when `HOME` was already usable.
///
/// Call this before the async runtime starts: it mutates the process
/// environment, which is only sound while the process is single-threaded.
pub fn ensure_writable_home(profile_root: &Path) -> Option<PathBuf> {
    let current = std::env::var_os("HOME").map(PathBuf::from);
    if let Some(home) = &current {
        if is_writable_dir(home) {
            return None;
        }
    }

    let fallback = profile_root.join("home");
    if !is_writable_dir(&fallback) {
        tracing::warn!(
            "[uc-mcp] neither HOME ({}) nor {} is writable; Chrome may fail to start",
            current
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "unset".to_string()),
            fallback.display()
        );
        return None;
    }

    std::env::set_var("HOME", &fallback);
    Some(fallback)
}

/// Whether `path` can be created and written to.
fn is_writable_dir(path: &Path) -> bool {
    if std::fs::create_dir_all(path).is_err() {
        return false;
    }
    let probe = path.join(".uc-mcp-write-probe");
    match std::fs::create_dir(&probe) {
        Ok(()) => {
            let _ = std::fs::remove_dir(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Hosts that must never be reached through the task's egress proxy.
const LOOPBACK_HOSTS: [&str; 2] = ["127.0.0.1", "localhost"];

/// Add loopback to `NO_PROXY` so the DevTools client bypasses the egress proxy.
///
/// ARTEX exports `HTTP_PROXY`/`HTTPS_PROXY` into the MCP container and reqwest
/// honours them by default — including for the DevTools endpoint on
/// `127.0.0.1`, which then fails with `cdp error in connect: HTTP error: 500`.
/// Chrome bypasses loopback implicitly; the CDP client needs `NO_PROXY` to do
/// the same. Returns the value written, or `None` when it already covered
/// loopback.
///
/// Call this before the async runtime starts: it mutates the process
/// environment, which is only sound while the process is single-threaded.
pub fn ensure_loopback_no_proxy() -> Option<String> {
    let current = std::env::var("NO_PROXY")
        .or_else(|_| std::env::var("no_proxy"))
        .unwrap_or_default();
    let value = extend_no_proxy(&current)?;
    std::env::set_var("NO_PROXY", &value);
    std::env::set_var("no_proxy", &value);
    Some(value)
}

/// Append any missing loopback host to a `NO_PROXY` value.
///
/// Returns `None` when the value already covers loopback, so the caller can
/// skip rewriting the environment.
pub fn extend_no_proxy(current: &str) -> Option<String> {
    let mut entries: Vec<String> = current
        .split(',')
        .map(|entry| entry.trim().to_string())
        .filter(|entry| !entry.is_empty())
        .collect();

    let missing: Vec<&str> = LOOPBACK_HOSTS
        .iter()
        .copied()
        .filter(|host| !entries.iter().any(|entry| entry == host))
        .collect();
    if missing.is_empty() {
        return None;
    }

    entries.extend(missing.into_iter().map(str::to_string));
    Some(entries.join(","))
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

    #[test]
    fn a_writable_directory_passes_the_write_probe() {
        let root = std::env::temp_dir().join(format!("uc-mcp-probe-{}", std::process::id()));
        assert!(is_writable_dir(&root));
        assert!(root.is_dir());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_path_under_a_regular_file_is_not_writable() {
        let file = std::env::temp_dir().join(format!("uc-mcp-file-{}", std::process::id()));
        std::fs::write(&file, b"x").expect("write probe file");
        assert!(!is_writable_dir(&file.join("child")));
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn a_writable_home_is_left_alone() {
        let home = std::env::temp_dir().join(format!("uc-mcp-home-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("create home");
        let previous = std::env::var_os("HOME");
        std::env::set_var("HOME", &home);

        let profiles = home.join("profiles");
        assert_eq!(ensure_writable_home(&profiles), None);
        assert_eq!(
            std::env::var_os("HOME"),
            Some(home.clone().into_os_string())
        );
        assert!(!profiles.join("home").exists());

        match previous {
            Some(value) => std::env::set_var("HOME", value),
            None => std::env::remove_var("HOME"),
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn loopback_is_added_to_an_empty_no_proxy() {
        assert_eq!(extend_no_proxy("").as_deref(), Some("127.0.0.1,localhost"));
    }

    #[test]
    fn existing_no_proxy_entries_are_preserved() {
        assert_eq!(
            extend_no_proxy("internal.svc, 127.0.0.1").as_deref(),
            Some("internal.svc,127.0.0.1,localhost")
        );
    }

    #[test]
    fn a_no_proxy_that_already_covers_loopback_is_left_alone() {
        assert_eq!(extend_no_proxy("localhost,127.0.0.1"), None);
        assert_eq!(extend_no_proxy("127.0.0.1,localhost,internal.svc"), None);
    }
}
