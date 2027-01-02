//! Browser session registry.
//!
//! MCP calls are independent JSON-RPC messages, so a launched Chrome instance
//! has to outlive the `tools/call` that started it. Every launch registers a
//! [`BrowserSession`]; every other tool resolves one by id, or falls back to the
//! most recently launched session so a worker can drive a single browser without
//! threading an id through every call.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use rand::rngs::StdRng;
use serde::Serialize;
use tokio::sync::{Mutex, RwLock};

use uc_browser::{Browser, CdpSession, DeviceFingerprint};
use uc_personas::Persona;

use crate::error::{ToolResult, UcMcpError};
use crate::network_capture::NetworkRecorder;

/// One live Chrome instance and the CDP page attached to it.
pub struct BrowserSession {
    /// Registry key returned to the caller.
    pub id: String,
    /// Chrome process handle.
    pub browser: Browser,
    /// Attached page session; every interaction goes through it.
    pub cdp: CdpSession,
    /// Behavioural persona driving cursor and keystroke timing.
    pub persona: Persona,
    /// Isolated device fingerprint for this profile.
    pub fingerprint: DeviceFingerprint,
    /// Effective stealth payload configuration for this session.
    pub fingerprint_config: uc_browser::stealth::StealthConfig,
    /// Whether the device fingerprint payload was installed for new documents.
    pub fingerprint_applied: bool,
    /// Deterministic RNG seeded per session so runs are reproducible.
    pub rng: StdRng,
    /// URL the session was launched against.
    pub target_url: String,
    /// Isolated profile directory.
    pub profile_dir: PathBuf,
    /// Profile name inside that directory.
    pub profile_directory: String,
    /// Egress proxy the browser was launched through.
    pub egress_proxy: Option<String>,
    /// Whether the stealth payload was registered for new documents.
    pub stealth_installed: bool,
    /// DevTools script identifier for that registration.
    pub stealth_script_id: Option<String>,
    /// Launch timestamp.
    pub launched_at: DateTime<Utc>,
    /// Number of tool calls served by this session.
    pub calls: u64,
    /// Session-wide CDP network recorder (HAR/API/OpenAPI source).
    pub network: NetworkRecorder,
}

impl BrowserSession {
    /// Debugging port Chrome is listening on.
    pub fn port(&self) -> u16 {
        self.browser.port()
    }

    /// Chrome root process id.
    pub fn pid(&self) -> u32 {
        self.browser.pid()
    }

    /// Snapshot for `mcp_uc_list_sessions`.
    pub fn summary(&self) -> SessionSummary {
        SessionSummary {
            session_id: self.id.clone(),
            target_url: self.target_url.clone(),
            debug_port: self.port(),
            pid: self.pid(),
            profile_dir: self.profile_dir.display().to_string(),
            profile_directory: self.profile_directory.clone(),
            egress_proxy: self.egress_proxy.as_deref().map(crate::redact::redact_url),
            stealth_installed: self.stealth_installed,
            persona: self.persona.temperament.clone(),
            fingerprint: self.fingerprint.clone(),
            launched_at: self.launched_at.to_rfc3339(),
            calls: self.calls,
        }
    }
}

/// Serialisable view of a session.
#[derive(Debug, Clone, Serialize)]
pub struct SessionSummary {
    /// Registry key.
    pub session_id: String,
    /// Launch URL.
    pub target_url: String,
    /// DevTools port.
    pub debug_port: u16,
    /// Chrome root process id.
    pub pid: u32,
    /// Profile directory on disk.
    pub profile_dir: String,
    /// Profile name inside that directory.
    pub profile_directory: String,
    /// Egress proxy in use.
    pub egress_proxy: Option<String>,
    /// Whether stealth was registered for new documents.
    pub stealth_installed: bool,
    /// Persona temperament label.
    pub persona: String,
    /// Isolated device fingerprint for this profile.
    pub fingerprint: DeviceFingerprint,
    /// RFC 3339 launch timestamp.
    pub launched_at: String,
    /// Tool calls served.
    pub calls: u64,
}

/// Validate a caller-supplied session id.
///
/// The id becomes a directory name under the profile root, so it must be a
/// single safe path component rather than an arbitrary string.
pub fn validate_session_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("session_id must not be empty".to_string());
    }
    if trimmed.len() > 64 {
        return Err("session_id must be at most 64 characters".to_string());
    }
    if trimmed == "." || trimmed == ".." {
        return Err("session_id must not be '.' or '..'".to_string());
    }
    if !trimmed
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        return Err(
            "session_id may contain only ASCII letters, digits, '-', '_', and '.'".to_string(),
        );
    }
    Ok(trimmed.to_string())
}

/// Validate a Chrome profile directory name inside a user-data directory.
pub fn validate_profile_directory(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("profile_directory must not be empty".to_string());
    }
    if trimmed == "." || trimmed == ".." {
        return Err("profile_directory must not be '.' or '..'".to_string());
    }
    if trimmed.contains(['/', '\\', '\0']) {
        return Err("profile_directory must be a single directory name".to_string());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("profile_directory must not contain control characters".to_string());
    }
    Ok(trimmed.to_string())
}

/// Shared handle to one session.
pub type SessionHandle = Arc<Mutex<BrowserSession>>;

/// Registry of live sessions.
pub struct SessionRegistry {
    sessions: RwLock<HashMap<String, SessionHandle>>,
    last: RwLock<Option<String>>,
    max_sessions: usize,
}

impl SessionRegistry {
    /// Build an empty registry with a concurrency ceiling.
    pub fn new(max_sessions: usize) -> Self {
        SessionRegistry {
            sessions: RwLock::new(HashMap::new()),
            last: RwLock::new(None),
            max_sessions: max_sessions.max(1),
        }
    }

    /// Configured ceiling.
    pub fn max_sessions(&self) -> usize {
        self.max_sessions
    }

    /// Number of live sessions.
    pub async fn len(&self) -> usize {
        self.sessions.read().await.len()
    }

    /// Whether the registry is empty.
    pub async fn is_empty(&self) -> bool {
        self.sessions.read().await.is_empty()
    }

    /// Whether a session with this id is already registered.
    pub async fn contains(&self, id: &str) -> bool {
        self.sessions.read().await.contains_key(id)
    }

    /// Register a session, refusing duplicates and when the ceiling is reached.
    pub async fn insert(&self, session: BrowserSession) -> ToolResult<SessionHandle> {
        let id = session.id.clone();
        let handle = Arc::new(Mutex::new(session));
        let mut sessions = self.sessions.write().await;
        if sessions.contains_key(&id) {
            return Err(UcMcpError::InvalidArgument(format!(
                "session id '{id}' is already registered"
            )));
        }
        if sessions.len() >= self.max_sessions {
            return Err(UcMcpError::SessionLimit {
                limit: self.max_sessions,
            });
        }
        sessions.insert(id.clone(), Arc::clone(&handle));
        *self.last.write().await = Some(id);
        Ok(handle)
    }

    /// Resolve a session by id, or the most recent one when `id` is `None`.
    pub async fn resolve(&self, id: Option<&str>) -> ToolResult<SessionHandle> {
        let sessions = self.sessions.read().await;
        if let Some(id) = id {
            return sessions
                .get(id)
                .cloned()
                .ok_or_else(|| UcMcpError::UnknownSession(id.to_string()));
        }
        let last = self.last.read().await.clone();
        match last {
            Some(id) => sessions
                .get(&id)
                .cloned()
                .ok_or_else(|| UcMcpError::UnknownSession(id)),
            None => Err(UcMcpError::NoSession),
        }
    }

    /// Remove a session from the registry.
    pub async fn remove(&self, id: &str) -> Option<SessionHandle> {
        let mut sessions = self.sessions.write().await;
        let removed = sessions.remove(id);
        if removed.is_some() {
            let mut last = self.last.write().await;
            if last.as_deref() == Some(id) {
                *last = sessions.keys().next().cloned();
            }
        }
        removed
    }

    /// Remove and return every session.
    pub async fn drain(&self) -> Vec<SessionHandle> {
        let mut sessions = self.sessions.write().await;
        let drained: Vec<SessionHandle> = sessions.drain().map(|(_, value)| value).collect();
        *self.last.write().await = None;
        drained
    }

    /// Summaries for every live session, newest first.
    pub async fn summaries(&self) -> Vec<SessionSummary> {
        let sessions = self.sessions.read().await;
        let mut handles: Vec<SessionHandle> = sessions.values().cloned().collect();
        drop(sessions);
        let mut summaries = Vec::with_capacity(handles.len());
        for handle in handles.drain(..) {
            let session = handle.lock().await;
            summaries.push(session.summary());
        }
        summaries.sort_by(|left, right| right.launched_at.cmp(&left.launched_at));
        summaries
    }

    /// Kill every browser and clear the registry.
    pub async fn shutdown_all(&self) -> usize {
        let drained = self.drain().await;
        let mut killed = 0;
        for handle in drained {
            let mut session = handle.lock().await;
            if session.browser.kill() {
                killed += 1;
            }
        }
        killed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_empty_registry_reports_no_session() {
        let registry = SessionRegistry::new(2);
        assert!(registry.is_empty().await);
        match registry.resolve(None).await {
            Err(UcMcpError::NoSession) => {}
            Err(other) => panic!("expected NoSession, got {other}"),
            Ok(_) => panic!("expected NoSession, got a session handle"),
        }
    }

    #[test]
    fn session_ids_must_be_single_safe_path_components() {
        assert_eq!(validate_session_id(" uc-abc_1.2 ").unwrap(), "uc-abc_1.2");
        for bad in [
            "",
            "  ",
            ".",
            "..",
            "../escape",
            "a/b",
            "a\\b",
            "a b",
            "a\0b",
        ] {
            assert!(validate_session_id(bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn profile_directories_must_be_single_safe_names() {
        assert_eq!(validate_profile_directory(" Default ").unwrap(), "Default");
        for bad in ["", "  ", ".", "..", "a/b", "a\\b", "a\0b", "a\nb"] {
            assert!(validate_profile_directory(bad).is_err(), "accepted {bad:?}");
        }
    }

    #[tokio::test]
    async fn an_unknown_id_is_a_caller_error() {
        let registry = SessionRegistry::new(2);
        match registry.resolve(Some("nope")).await {
            Err(error) => {
                assert!(error.is_caller_error());
                assert!(matches!(error, UcMcpError::UnknownSession(_)));
            }
            Ok(_) => panic!("expected UnknownSession"),
        }
    }
}
