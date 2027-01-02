//! Live canary trial ledger and the ~8/10 proof gate.
//!
//! The extension is admitted to the solver catalogue only after it has been
//! run against the real challenge and proven: at least [`MIN_TRIALS`] live
//! trials for the current extension version with a success rate of at least
//! [`MIN_SUCCESS_RATE`] (8 of 10). Trials are real observations recorded by
//! the discovering AI: each one names the outcome, the verdict code, the
//! timing and optionally the screenshot. A trial whose verdict contradicts its
//! outcome is rejected outright, so the ledger cannot be gamed with
//! inconsistent labels.

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{ToolResult, UcMcpError};

use super::policy::{PolicyStore, DEFAULT_POLICY_ID};
use super::rl::{classify_verdict, wilson_lower, VerdictClass};
use super::visual::{fingerprint_file, VisualFingerprint};
use super::workspace::{now_rfc3339, ForgeWorkspace};

/// Trial id prefix.
pub const TRIAL_ID_PREFIX: &str = "trial-";
/// Minimum live trials before the gate can pass.
pub const MIN_TRIALS: u64 = 10;
/// Minimum live success rate before the gate can pass (~8/10).
pub const MIN_SUCCESS_RATE: f64 = 0.8;
/// Two-sided 95% normal quantile for the Wilson lower bound.
pub const WILSON_Z: f64 = 1.96;

/// One live canary trial recorded by the discovering AI.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct ForgeTrialInput {
    /// Whether the challenge was really solved on this live attempt.
    pub success: bool,
    /// The raw verdict code or message the page returned.
    #[serde(default)]
    pub verdict: Option<String>,
    /// Explicit verdict code (used ahead of `verdict` when both are given).
    #[serde(default)]
    pub verdict_code: Option<String>,
    /// Time from challenge appearance to solve, in milliseconds.
    #[serde(default)]
    pub solve_ms: Option<u64>,
    /// Total wall time of the attempt, in milliseconds.
    #[serde(default)]
    pub total_ms: Option<u64>,
    /// Screenshot of the trial instance (absolute, or relative to the
    /// workspace).
    #[serde(default)]
    pub screenshot: Option<String>,
    /// The text the OCR tier or vision model read for this trial.
    #[serde(default)]
    pub ocr_text: Option<String>,
    /// Policy the trial ran under; defaults to the session's promoted policy
    /// or the baseline policy.
    #[serde(default)]
    pub policy_id: Option<String>,
    /// Page URL the trial ran on (redacted before storage).
    #[serde(default)]
    pub url: Option<String>,
    /// Attempt number on this target.
    #[serde(default)]
    pub attempt: Option<u32>,
    /// Free-form notes (redacted before storage).
    #[serde(default)]
    pub notes: Option<String>,
}

/// Load the trial ledger.
pub fn load_trials(workspace: &ForgeWorkspace) -> ToolResult<Vec<Value>> {
    workspace.read_jsonl(&workspace.trials_path())
}

fn next_trial_number(workspace: &ForgeWorkspace) -> u64 {
    workspace
        .read_jsonl(&workspace.trials_path())
        .map(|records| {
            records
                .iter()
                .filter_map(|record| record.get("id").and_then(Value::as_str))
                .filter_map(|id| id.strip_prefix(TRIAL_ID_PREFIX))
                .filter_map(|digits| digits.parse::<u64>().ok())
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0)
        + 1
}

/// Minimal number of additional consecutive successes needed to reach the
/// gate from `successes` out of `total`.
pub fn successes_needed_to_prove(successes: u64, total: u64) -> u64 {
    let mut additional = 0u64;
    loop {
        let next_successes = successes + additional;
        let next_total = total + additional;
        if next_total >= MIN_TRIALS
            && (next_successes as f64) / (next_total as f64) >= MIN_SUCCESS_RATE - 1e-9
        {
            return additional;
        }
        additional += 1;
        if additional > 10_000 {
            return additional;
        }
    }
}

/// Trial statistics and the gate verdict for one version and optional policy.
pub fn trial_gate(trials: &[Value], version: &str, policy_id: Option<&str>) -> Value {
    let mut total = 0u64;
    let mut successes = 0u64;
    let mut solve_times: Vec<f64> = Vec::new();
    for trial in trials {
        if trial.get("version").and_then(Value::as_str) != Some(version) {
            continue;
        }
        if let Some(policy) = policy_id {
            if trial.get("policy_id").and_then(Value::as_str) != Some(policy) {
                continue;
            }
        }
        total += 1;
        if trial.get("success").and_then(Value::as_bool) == Some(true) {
            successes += 1;
        }
        if let Some(ms) = trial.get("solve_ms").and_then(Value::as_u64) {
            solve_times.push(ms as f64);
        }
    }
    let success_rate = if total > 0 {
        successes as f64 / total as f64
    } else {
        0.0
    };
    let proven = total >= MIN_TRIALS && success_rate >= MIN_SUCCESS_RATE - 1e-9;
    let mean_solve_ms = super::rl::mean(&solve_times).map(super::rl::round4);
    json!({
        "version": version,
        "policy_id": policy_id,
        "trials": total,
        "successes": successes,
        "failures": total - successes,
        "success_rate": super::rl::round4(success_rate),
        "wilson_lower": wilson_lower(successes, total, WILSON_Z).map(super::rl::round4),
        "mean_solve_ms": mean_solve_ms,
        "gate": {
            "min_trials": MIN_TRIALS,
            "min_success_rate": MIN_SUCCESS_RATE,
            "proven": proven,
            "trials_needed": MIN_TRIALS.saturating_sub(total),
            "successes_needed_in_a_row": successes_needed_to_prove(successes, total),
            "reason": if proven {
                "the extension solved the real challenge in enough live trials to enter the catalogue".to_string()
            } else if total < MIN_TRIALS {
                format!("{} more live trial(s) needed ({} of {MIN_TRIALS} recorded)", MIN_TRIALS - total, total)
            } else {
                format!("success rate {:.1}% is below the {:.0}% gate ({} of {total} solved)", success_rate * 100.0, MIN_SUCCESS_RATE * 100.0, successes)
            },
        },
    })
}

fn host_from_url(url: &str) -> Option<String> {
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let host = authority.split(':').next().unwrap_or("").trim();
    if host.is_empty() {
        None
    } else {
        Some(host.to_ascii_lowercase())
    }
}

/// Record one live trial, update the policy promotion state and return the
/// trial with its statistics.
pub fn record_trial(
    workspace: &ForgeWorkspace,
    session: &mut super::workspace::ForgeSession,
    input: &ForgeTrialInput,
) -> ToolResult<Value> {
    workspace.create_dirs()?;
    let at = now_rfc3339();

    let verdict_text = input
        .verdict_code
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            input
                .verdict
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
        .unwrap_or("");
    let verdict_class = classify_verdict(verdict_text);
    if input.success
        && matches!(
            verdict_class,
            VerdictClass::WrongAnswer | VerdictClass::RiskBlock
        )
    {
        return Err(UcMcpError::InvalidArgument(format!(
            "contradictory trial: success=true but the verdict {verdict_text:?} is a {} class; record the real outcome",
            verdict_class.as_str()
        )));
    }
    if !input.success && verdict_class == VerdictClass::Success {
        return Err(UcMcpError::InvalidArgument(format!(
            "contradictory trial: success=false but the verdict {verdict_text:?} is a success class; record the real outcome"
        )));
    }

    let mut screenshot_relative: Option<String> = None;
    let mut fingerprint: Option<VisualFingerprint> = None;
    if let Some(raw) = input
        .screenshot
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let path = workspace.resolve_path(raw);
        if !path.is_file() {
            return Err(UcMcpError::InvalidArgument(format!(
                "screenshot '{raw}' does not exist at {}",
                path.display()
            )));
        }
        let value = fingerprint_file(&path)?;
        screenshot_relative = Some(workspace.relative(&path));
        fingerprint = Some(value);
    }

    let mut store = PolicyStore::load(&workspace.policies_path())?;
    store.ensure_default(&at);
    let policy_id = input
        .policy_id
        .clone()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| session.promoted_policy.clone())
        .or_else(|| store.policies.first().map(|policy| policy.id.clone()))
        .unwrap_or_else(|| DEFAULT_POLICY_ID.to_string());
    if store.find(&policy_id).is_none() {
        return Err(UcMcpError::InvalidArgument(format!(
            "unknown policy '{policy_id}'; create it with action \"evaluate\" first or omit policy_id"
        )));
    }

    let url = input
        .url
        .as_deref()
        .map(crate::redact::redact_url)
        .filter(|value| !value.is_empty());
    let host = url.as_deref().and_then(host_from_url);
    let trial_id = format!("{TRIAL_ID_PREFIX}{:04}", next_trial_number(workspace));
    let trial = json!({
        "id": trial_id,
        "at": at,
        "slug": session.slug,
        "version": session.version,
        "policy_id": policy_id,
        "success": input.success,
        "verdict": if verdict_text.is_empty() { Value::Null } else { json!(verdict_text) },
        "verdict_class": verdict_class.as_str(),
        "solve_ms": input.solve_ms,
        "total_ms": input.total_ms,
        "attempt": input.attempt,
        "url": url,
        "host": host,
        "screenshot": screenshot_relative,
        "visual": fingerprint.as_ref().map(VisualFingerprint::to_json),
        "ocr_text": input.ocr_text.as_deref().map(crate::redact::redact_text),
        "notes": input.notes.as_deref().map(crate::redact::redact_text),
        "consistent": true,
    });
    workspace.append_jsonl(&workspace.trials_path(), &trial)?;

    session.trials += 1;
    let trials = load_trials(workspace)?;
    super::policy::refresh_policy_promotion(&mut store, &trials, session, &at);
    store.save(&workspace.policies_path())?;
    session.updated_at = at;
    workspace.save_session(session)?;

    let overall = trial_gate(&trials, &session.version, None);
    let policy_stats = trial_gate(&trials, &session.version, Some(&policy_id));
    let policy = store.find(&policy_id).map(|policy| {
        json!({
            "id": policy.id,
            "status": policy.status,
            "offline_gate_passed": policy.offline_gate.as_ref().and_then(|gate| gate.get("passed")).cloned().unwrap_or(Value::Bool(false)),
            "trials": policy_stats.clone(),
            "rollback_to": policy.rollback_to,
        })
    });
    Ok(json!({
        "recorded": true,
        "trial": trial,
        "stats": overall,
        "policy": policy,
        "promoted_policy": session.promoted_policy,
        "note": overall["gate"]["reason"],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::extension_forge::workspace::{ForgeSession, ForgeWorkspace};

    fn session() -> ForgeSession {
        let at = now_rfc3339();
        ForgeSession {
            schema_version: 1,
            slug: "acme-widget".into(),
            family: "image_grid".into(),
            family_source: "image_grid".into(),
            canonical_kind: Some("image_grid".into()),
            family_known: true,
            name: "Acme Widget".into(),
            version: "1.0.0".into(),
            description: "test".into(),
            host_patterns: vec![],
            capabilities: vec!["image_grid".into()],
            secret_fields: vec![],
            priority: None,
            status: "triggered".into(),
            skill_sha256: "0".repeat(64),
            created_at: at.clone(),
            updated_at: at,
            evidence: None,
            ocr_runs: 0,
            samples: 0,
            trials: 0,
            policies: 0,
            promoted_policy: None,
            validation: None,
            package: None,
            registration: None,
            events: Vec::new(),
        }
    }

    fn input(success: bool, verdict: Option<&str>) -> ForgeTrialInput {
        ForgeTrialInput {
            success,
            verdict: verdict.map(str::to_string),
            verdict_code: None,
            solve_ms: Some(1200),
            total_ms: Some(1800),
            screenshot: None,
            ocr_text: None,
            policy_id: None,
            url: Some("https://example.com/login".into()),
            attempt: Some(1),
            notes: None,
        }
    }

    #[test]
    fn the_gate_needs_ten_trials_and_eight_successes() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("ws"));
        workspace.create_dirs().unwrap();
        let mut current = session();
        workspace.save_session(&current).unwrap();
        let at = now_rfc3339();
        let mut store = PolicyStore::load(&workspace.policies_path()).unwrap();
        store.ensure_default(&at);
        if let Some(baseline) = store.find_mut(DEFAULT_POLICY_ID) {
            baseline.status = "canary".to_string();
            baseline.offline_gate = Some(json!({"passed": true, "reasons": []}));
        }
        store.save(&workspace.policies_path()).unwrap();

        for index in 0..9 {
            let result =
                record_trial(&workspace, &mut current, &input(true, Some("T001"))).unwrap();
            assert_eq!(result["stats"]["gate"]["proven"], false);
            assert_eq!(result["stats"]["gate"]["trials_needed"], 9 - index);
        }
        let tenth = record_trial(&workspace, &mut current, &input(true, Some("T001"))).unwrap();
        assert_eq!(tenth["stats"]["trials"], 10);
        assert_eq!(tenth["stats"]["successes"], 10);
        assert_eq!(tenth["stats"]["gate"]["proven"], true);
        assert_eq!(tenth["stats"]["gate"]["trials_needed"], 0);
        assert_eq!(tenth["stats"]["gate"]["successes_needed_in_a_row"], 0);
        assert_eq!(tenth["promoted_policy"], "policy-default");
        assert_eq!(tenth["policy"]["status"], "promoted");
        assert_eq!(current.trials, 10);

        let stored = PolicyStore::load(&workspace.policies_path()).unwrap();
        assert_eq!(stored.promoted.as_deref(), Some("policy-default"));
        assert_eq!(stored.find("policy-default").unwrap().status, "promoted");
        let trials = load_trials(&workspace).unwrap();
        assert_eq!(trials.len(), 10);
        assert_eq!(trials[0]["id"], "trial-0001");
        assert_eq!(trials[9]["id"], "trial-0010");
        assert_eq!(trials[0]["version"], "1.0.0");
    }

    #[test]
    fn seven_of_ten_does_not_prove_and_reports_the_remaining_successes() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("ws"));
        workspace.create_dirs().unwrap();
        let mut current = session();
        workspace.save_session(&current).unwrap();
        for index in 0..10 {
            let success = index < 7;
            record_trial(
                &workspace,
                &mut current,
                &input(success, Some(if success { "T001" } else { "F015" })),
            )
            .unwrap();
        }
        let trials = load_trials(&workspace).unwrap();
        let stats = trial_gate(&trials, "1.0.0", None);
        assert_eq!(stats["trials"], 10);
        assert_eq!(stats["successes"], 7);
        assert_eq!(stats["gate"]["proven"], false);
        assert_eq!(stats["gate"]["successes_needed_in_a_row"], 5);
        assert!(stats["gate"]["reason"].as_str().unwrap().contains("70.0%"));
        assert_eq!(current.promoted_policy, None);
    }

    #[test]
    fn contradictory_trials_and_unknown_policies_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("ws"));
        workspace.create_dirs().unwrap();
        let mut current = session();
        workspace.save_session(&current).unwrap();

        let error = record_trial(&workspace, &mut current, &input(true, Some("F015"))).unwrap_err();
        assert!(error.to_string().contains("contradictory trial"), "{error}");
        let error =
            record_trial(&workspace, &mut current, &input(false, Some("T001"))).unwrap_err();
        assert!(error.to_string().contains("contradictory trial"), "{error}");
        let mut unknown = input(true, Some("T001"));
        unknown.policy_id = Some("policy-9999".into());
        let error = record_trial(&workspace, &mut current, &unknown).unwrap_err();
        assert!(error.to_string().contains("unknown policy"), "{error}");
        let mut missing_shot = input(true, Some("T001"));
        missing_shot.screenshot = Some("nope.png".into());
        let error = record_trial(&workspace, &mut current, &missing_shot).unwrap_err();
        assert!(error.to_string().contains("does not exist"), "{error}");
        assert!(load_trials(&workspace).unwrap().is_empty());
    }

    #[test]
    fn a_trial_with_a_screenshot_records_its_visual_fingerprint() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("ws"));
        workspace.create_dirs().unwrap();
        let mut current = session();
        workspace.save_session(&current).unwrap();
        let shot = workspace.screenshots_dir().join("trial.png");
        std::fs::write(
            &shot,
            super::super::visual::tests::encode_png(20, 20, &vec![40u8; 20 * 20 * 4]),
        )
        .unwrap();
        let mut trial = input(true, Some("T001"));
        trial.screenshot = Some("evidence/screenshots/trial.png".into());
        trial.ocr_text = Some("K7XQ2".into());
        let result = record_trial(&workspace, &mut current, &trial).unwrap();
        assert_eq!(
            result["trial"]["screenshot"],
            "evidence/screenshots/trial.png"
        );
        assert_eq!(result["trial"]["visual"]["width"], 20);
        assert_eq!(result["trial"]["ocr_text"], "K7XQ2");
        assert_eq!(result["trial"]["host"], "example.com");
    }
}
