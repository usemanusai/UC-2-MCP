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

/// Environment variable overriding the forge workspace root.
pub const FORGE_ROOT_ENV: &str = "UC_MCP_FORGE_ROOT";

/// Default ARTEX recording proxy, matching the compose service name.
pub const DEFAULT_EGRESS_PROXY: &str = "socks5://172.17.0.1:40001";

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
    /// Root directory holding the extension-forge workspaces (evidence, OCR
    /// readings, RL knowledge, trials and the AI-authored extension).
    pub forge_root: PathBuf,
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
        let profile_root = std::env::var_os(PROFILE_ROOT_ENV)
            .map(PathBuf::from)
            .unwrap_or_else(|| data_dir.join("uc-mcp-profiles"));
        let forge_root = std::env::var_os(FORGE_ROOT_ENV)
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                profile_root
                    .parent()
                    .map(|parent| parent.join("uc-mcp-forge"))
                    .unwrap_or_else(|| profile_root.join("uc-mcp-forge"))
            });
        ServerConfig {
            settings_path: std::env::var_os(SETTINGS_PATH_ENV).map(PathBuf::from),
            egress_proxy: resolve_egress_proxy(),
            telemetry_db: std::env::var_os(TELEMETRY_DB_ENV)
                .map(PathBuf::from)
                .unwrap_or_else(|| data_dir.join("uc-mcp-telemetry.sqlite")),
            profile_root,
            forge_root,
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
///
/// This is deliberately independent of `UC_CAPTCHA_STATS_PATH`: overriding the
/// statistics document must not move the telemetry database or profile root.
pub fn default_data_dir() -> PathBuf {
    if let Some(path) = std::env::var_os("UC_DATA_DIR") {
        return PathBuf::from(path);
    }
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("LOCALAPPDATA"))
            .map(PathBuf::from)
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
            })
    };
    base.unwrap_or_else(|| PathBuf::from(".")).join("uc")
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

/// Settings cipher that accepts both readable JSON and UC-2's encrypted envelope.
///
/// The GUI writes the document encrypted with the host-bound key from
/// `uc_core::secure_string`; tests and hand-written files use plain JSON.
/// `decrypt_string` already returns non-base64 input verbatim, but checking for
/// JSON first keeps plain files readable even when the host fingerprint is
/// unavailable.
struct RuntimeSettingsCipher;

impl uc_core::settings::SettingsCipher for RuntimeSettingsCipher {
    fn encrypt(&self, plain: &str) -> Result<String, String> {
        Ok(plain.to_string())
    }

    fn decrypt(&self, stored: &str) -> Result<String, String> {
        if serde_json::from_str::<serde_json::Value>(stored).is_ok() {
            return Ok(stored.to_string());
        }
        uc_core::secure_string::decrypt_string(stored).map_err(|error| error.to_string())
    }
}

/// Apply the UC-2 settings document at `path` to the process environment.
///
/// The document is the same one the UC-2 GUI writes. Only the fields that map
/// onto this server's runtime are applied, and only when the corresponding
/// environment variable is unset, so explicit configuration always wins.
pub fn apply_settings_file(path: &Path) -> Result<Vec<String>, String> {
    if !path.is_file() {
        return Err(format!(
            "UC_SETTINGS_PATH points at {} which is not a file",
            path.display()
        ));
    }
    let loaded =
        uc_core::settings::load_document(path, &RuntimeSettingsCipher).map_err(|error| {
            format!(
                "could not read settings document {}: {error}",
                path.display()
            )
        })?;
    if loaded.origin == uc_core::settings::SettingsOrigin::Defaults {
        return Err(format!(
            "settings document {} is empty or unreadable",
            path.display()
        ));
    }
    let settings = uc_core::settings::GuiSettings::from_document(&loaded.document);
    let mut applied = Vec::new();
    apply_gui_settings(&settings, &mut |name, value| {
        if std::env::var_os(name).is_none() && !value.trim().is_empty() {
            std::env::set_var(name, value.trim());
            applied.push(name.to_string());
        }
    });
    if settings.proxy_enabled && !settings.proxy_list_path.trim().is_empty() {
        let list_path = PathBuf::from(settings.proxy_list_path.trim());
        match std::fs::read_to_string(&list_path) {
            Ok(text) => {
                let proxies: Vec<String> = text
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty() && !line.starts_with('#'))
                    .map(str::to_string)
                    .collect();
                if !proxies.is_empty() {
                    let mode = if settings.dynamic_proxy_enabled {
                        uc_core::proxy::RotationMode::Rotating
                    } else {
                        uc_core::proxy::RotationMode::Static
                    };
                    let accepted = uc_core::proxy::ProxyRotator::global().load(&proxies, mode);
                    applied.push(format!("proxy_list:{accepted}"));
                }
            }
            Err(error) => {
                tracing::warn!(
                    "[uc-mcp] settings proxy_list_path {} could not be read: {error}",
                    list_path.display()
                );
            }
        }
    }
    Ok(applied)
}

/// Apply the settings fields that map onto runtime environment variables.
pub fn apply_gui_settings(
    settings: &uc_core::settings::GuiSettings,
    set_env: &mut dyn FnMut(&str, &str),
) {
    if let Some(key) = settings
        .openrouter_keys
        .split(|ch: char| ch == ',' || ch == ';' || ch.is_whitespace())
        .map(str::trim)
        .find(|key| !key.is_empty())
    {
        set_env("OPENROUTER_API_KEY", key);
    }
    if !settings.claude_proxy_url.trim().is_empty() {
        set_env("ANTHROPIC_BASE_URL", settings.claude_proxy_url.trim());
    }
    if !settings.claude_proxy_model.trim().is_empty() {
        set_env("CLAUDE_PROXY_MODEL", settings.claude_proxy_model.trim());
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
    fn settings_cipher_accepts_plain_json_and_encrypted_documents() {
        use uc_core::settings::SettingsCipher;
        let plain = r#"{"openrouter_keys":"key-a"}"#;
        assert_eq!(RuntimeSettingsCipher.decrypt(plain).unwrap(), plain);
        if let Ok(encrypted) = uc_core::secure_string::encrypt_string(plain) {
            assert_eq!(RuntimeSettingsCipher.decrypt(&encrypted).unwrap(), plain);
        }
    }

    #[test]
    fn defaults_match_the_documented_contract() {
        let config = ServerConfig {
            settings_path: None,
            egress_proxy: None,
            telemetry_db: PathBuf::from("t.sqlite"),
            profile_root: PathBuf::from("profiles"),
            forge_root: PathBuf::from("forge"),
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

    #[test]
    fn gui_settings_map_onto_runtime_environment_names() {
        let settings = uc_core::settings::GuiSettings {
            openrouter_keys: "  sk-one, sk-two  ".to_string(),
            claude_proxy_url: "http://localhost:9999".to_string(),
            claude_proxy_model: "model-x".to_string(),
            ..Default::default()
        };
        let mut applied = Vec::new();
        apply_gui_settings(&settings, &mut |name, value| {
            applied.push((name.to_string(), value.to_string()));
        });
        assert_eq!(
            applied,
            vec![
                ("OPENROUTER_API_KEY".to_string(), "sk-one".to_string()),
                (
                    "ANTHROPIC_BASE_URL".to_string(),
                    "http://localhost:9999".to_string()
                ),
                ("CLAUDE_PROXY_MODEL".to_string(), "model-x".to_string()),
            ]
        );
    }

    #[test]
    fn a_missing_settings_document_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.json");
        assert!(apply_settings_file(&missing).is_err());
    }

    #[test]
    fn a_plain_settings_document_is_applied() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(
            &path,
            r#"{"var_openrouter_keys":"sk-from-settings","var_claude_proxy_url":"http://localhost:9999","var_claude_proxy_model":"model-from-settings"}"#,
        )
        .unwrap();
        let previous = [
            ("OPENROUTER_API_KEY", std::env::var_os("OPENROUTER_API_KEY")),
            ("ANTHROPIC_BASE_URL", std::env::var_os("ANTHROPIC_BASE_URL")),
            ("CLAUDE_PROXY_MODEL", std::env::var_os("CLAUDE_PROXY_MODEL")),
        ];
        for (name, _) in &previous {
            std::env::remove_var(name);
        }
        let applied = apply_settings_file(&path).expect("settings applied");
        assert!(applied.contains(&"OPENROUTER_API_KEY".to_string()));
        assert_eq!(
            std::env::var("OPENROUTER_API_KEY").as_deref(),
            Ok("sk-from-settings")
        );
        assert_eq!(
            std::env::var("ANTHROPIC_BASE_URL").as_deref(),
            Ok("http://localhost:9999")
        );
        for (name, value) in previous {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}
