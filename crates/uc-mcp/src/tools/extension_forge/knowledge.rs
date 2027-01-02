//! Reinforcement-learning knowledge base: real samples recorded by the
//! discovering AI.
//!
//! Every sample is one real observation of the family: what the solver did,
//! what the page answered, how long it took, what the arithmetic check said,
//! what the OCR judges read, and which visual screenshot signature it belongs
//! to. Nothing is synthesised: a sample needs a real outcome, and an image
//! that cannot be decoded is rejected instead of being replaced by a made-up
//! fingerprint.
//!
//! Records are appended to `knowledge/samples.jsonl`; the visual map at
//! `knowledge/visuals.json` is updated in the same call.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{ToolResult, UcMcpError};

use super::ocr::{latest_reading_for_image, summarize_reading};
use super::rl::{check_math, classify_verdict, compute_reward, ForgeOutcome, VerdictClass};
use super::visual::{fingerprint_file, VisualFingerprint, VisualMap};
use super::workspace::{now_rfc3339, ForgeWorkspace};

/// Sample id prefix.
pub const SAMPLE_ID_PREFIX: &str = "sample-";

/// One real observation recorded into the RL corpus.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct ForgeSampleInput {
    /// What really happened: `solved`, `rejected`, `wrong_answer`, `risk_block`,
    /// `expired`, `no_reading`, `infra_error`, `credential_rejection` or
    /// `false_success`.
    pub outcome: String,
    /// Screenshot of the challenge instance (absolute, or relative to the
    /// workspace). Fingerprinted into the visual-signature map.
    #[serde(default)]
    pub screenshot: Option<String>,
    /// Page URL the sample was observed on (redacted before storage).
    #[serde(default)]
    pub url: Option<String>,
    /// Host of the page; derived from `url` when omitted.
    #[serde(default)]
    pub host: Option<String>,
    /// The challenge prompt/instruction shown to the solver.
    #[serde(default)]
    pub prompt: Option<String>,
    /// The raw verdict code or message the page returned.
    #[serde(default)]
    pub verdict: Option<String>,
    /// Explicit verdict code (used ahead of `verdict` when both are given).
    #[serde(default)]
    pub verdict_code: Option<String>,
    /// Arithmetic expression for a math CAPTCHA; extracted from `prompt` when
    /// omitted.
    #[serde(default)]
    pub math_expression: Option<String>,
    /// The answer the solver produced.
    #[serde(default)]
    pub answer: Option<String>,
    /// The answer the challenge expected, when known.
    #[serde(default)]
    pub expected_answer: Option<String>,
    /// Time from challenge appearance to solve, in milliseconds.
    #[serde(default)]
    pub solve_ms: Option<u64>,
    /// Time spent capturing the challenge, in milliseconds.
    #[serde(default)]
    pub capture_ms: Option<u64>,
    /// Time spent verifying the answer, in milliseconds.
    #[serde(default)]
    pub verify_ms: Option<u64>,
    /// Total wall time of the attempt, in milliseconds.
    #[serde(default)]
    pub total_ms: Option<u64>,
    /// Attempts spent on this instance.
    #[serde(default)]
    pub attempts: Option<u32>,
    /// Retries spent on this instance.
    #[serde(default)]
    pub retries: Option<u32>,
    /// Policy the attempt ran under; defaults to the session's promoted policy
    /// or `policy-default`.
    #[serde(default)]
    pub policy_id: Option<String>,
    /// OCR reading id to link; defaults to the latest reading for the same
    /// screenshot.
    #[serde(default)]
    pub ocr_reading_id: Option<String>,
    /// `page_challenge`, `inline_form_captcha`, `post_submit_challenge`, ...
    #[serde(default)]
    pub challenge_stage: Option<String>,
    /// Which solver path produced the answer (`ocr`, `extension`, `vision`,
    /// `in_dom`, ...).
    #[serde(default)]
    pub solver_path: Option<String>,
    /// Free-form notes (redacted before storage).
    #[serde(default)]
    pub notes: Option<String>,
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

/// Next sample number for the workspace.
pub fn next_sample_number(workspace: &ForgeWorkspace) -> u64 {
    workspace
        .read_jsonl(&workspace.samples_path())
        .map(|records| {
            records
                .iter()
                .filter_map(|record| record.get("id").and_then(Value::as_str))
                .filter_map(|id| id.strip_prefix(SAMPLE_ID_PREFIX))
                .filter_map(|digits| digits.parse::<u64>().ok())
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0)
        + 1
}

/// Load every recorded sample.
pub fn load_samples(workspace: &ForgeWorkspace) -> ToolResult<Vec<Value>> {
    workspace.read_jsonl(&workspace.samples_path())
}

/// Record one real sample into the corpus and the visual map.
pub fn record_sample(
    workspace: &ForgeWorkspace,
    session: &super::workspace::ForgeSession,
    input: &ForgeSampleInput,
) -> ToolResult<Value> {
    workspace.create_dirs()?;
    let outcome = ForgeOutcome::parse(&input.outcome).ok_or_else(|| {
        UcMcpError::InvalidArgument(format!(
            "outcome '{}' is not a known outcome; use one of {}",
            input.outcome,
            ForgeOutcome::all()
                .iter()
                .map(|outcome| outcome.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))
    })?;
    let at = now_rfc3339();
    let sample_id = format!("{SAMPLE_ID_PREFIX}{:04}", next_sample_number(workspace));

    let mut quality_flags: Vec<String> = Vec::new();

    // Screenshot and visual signature.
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
        let fingerprint_value = fingerprint_file(&path)?;
        screenshot_relative = Some(workspace.relative(&path));
        fingerprint = Some(fingerprint_value);
    } else {
        quality_flags.push("missing_visual".to_string());
    }

    // OCR reading linked by id or by the same screenshot.
    let reading_record = if let Some(id) = input
        .ocr_reading_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let record = super::ocr::reading_by_id(workspace, id)?;
        if record.is_none() {
            return Err(UcMcpError::InvalidArgument(format!(
                "ocr_reading_id '{id}' is not recorded in {}",
                workspace.readings_path().display()
            )));
        }
        record
    } else {
        latest_reading_for_image(
            workspace,
            fingerprint.as_ref().map(|value| value.sha256.as_str()),
            screenshot_relative.as_deref(),
        )?
    };
    let ocr_summary = reading_record.as_ref().map(summarize_reading);
    if ocr_summary.is_none() {
        quality_flags.push("missing_ocr_reading".to_string());
    }

    // Verdict classification.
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
    if outcome.solved()
        && matches!(
            verdict_class,
            VerdictClass::RiskBlock | VerdictClass::WrongAnswer
        )
    {
        quality_flags.push("verdict_contradicts_outcome".to_string());
    }
    if !outcome.solved()
        && verdict_class == VerdictClass::Success
        && !matches!(outcome, ForgeOutcome::FalseSuccess)
    {
        quality_flags.push("verdict_reports_success_but_outcome_did_not".to_string());
    }

    // Arithmetic check.
    let math = check_math(
        input.prompt.as_deref(),
        input.math_expression.as_deref(),
        input.answer.as_deref(),
        input.expected_answer.as_deref(),
    );

    let retries = input.retries.unwrap_or(0);
    let reward = compute_reward(
        outcome,
        verdict_class,
        math.correct,
        input.solve_ms,
        retries,
    );

    let url = input
        .url
        .as_deref()
        .map(crate::redact::redact_url)
        .filter(|value| !value.is_empty());
    let host = input
        .host
        .as_deref()
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
        .or_else(|| url.as_deref().and_then(host_from_url));

    // Visual cluster map.
    let mut cluster_id: Option<String> = None;
    let mut cluster_created = false;
    if let Some(fingerprint_value) = &fingerprint {
        let mut map = VisualMap::load(&workspace.visuals_path())?;
        let (id, created) = map.assign(
            fingerprint_value,
            &sample_id,
            screenshot_relative.as_deref().unwrap_or(""),
            outcome.as_str(),
            outcome.solved(),
            &at,
        );
        map.save(&workspace.visuals_path())?;
        cluster_id = Some(id);
        cluster_created = created;
    }

    let policy_id = input
        .policy_id
        .clone()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| session.promoted_policy.clone())
        .unwrap_or_else(|| "policy-default".to_string());

    let mut visual = fingerprint_value_to_json(fingerprint.as_ref());
    if let (Some(value), Some(cluster)) = (visual.as_object_mut(), &cluster_id) {
        value.insert("cluster".to_string(), json!(cluster));
    }

    let valid_for_training = !outcome.invalid_for_training();
    if outcome == ForgeOutcome::CredentialRejection {
        quality_flags.push("credential_rejection_excluded_from_reward".to_string());
    }
    if outcome == ForgeOutcome::FalseSuccess {
        quality_flags.push("false_success_invalid_for_training".to_string());
    }

    let sample = json!({
        "id": sample_id,
        "at": at,
        "slug": session.slug,
        "family": session.family,
        "url": url,
        "host": host,
        "outcome": outcome.as_str(),
        "solved": outcome.solved(),
        "verdict": if verdict_text.is_empty() { Value::Null } else { json!(verdict_text) },
        "verdict_class": verdict_class.as_str(),
        "challenge_stage": input.challenge_stage,
        "solver_path": input.solver_path,
        "prompt": input.prompt.as_deref().map(crate::redact::redact_text),
        "answer": input.answer,
        "expected_answer": input.expected_answer,
        "math": math.to_json(),
        "timing": {
            "capture_ms": input.capture_ms,
            "solve_ms": input.solve_ms,
            "verify_ms": input.verify_ms,
            "total_ms": input.total_ms,
            "attempts": input.attempts,
            "retries": input.retries,
        },
        "ocr": ocr_summary,
        "screenshot": screenshot_relative,
        "visual": visual,
        "visual_cluster": cluster_id,
        "policy_id": policy_id,
        "reward": reward.to_json(),
        "valid_for_training": valid_for_training,
        "quality_flags": quality_flags,
        "notes": input.notes.as_deref().map(crate::redact::redact_text),
        "redaction": "v1",
    });

    workspace.append_jsonl(&workspace.samples_path(), &sample)?;

    let mut updated = session.clone();
    updated.samples += 1;
    updated.updated_at = at;
    workspace.save_session(&updated)?;

    let mut result = sample;
    if let Some(object) = result.as_object_mut() {
        object.insert("cluster_created".to_string(), json!(cluster_created));
        object.insert("recorded".to_string(), json!(true));
    }
    Ok(result)
}

fn fingerprint_value_to_json(fingerprint: Option<&VisualFingerprint>) -> Value {
    match fingerprint {
        Some(value) => value.to_json(),
        None => Value::Null,
    }
}

/// Summary of the knowledge base for `status` and `trigger` responses.
pub fn knowledge_summary(workspace: &ForgeWorkspace) -> ToolResult<Value> {
    let samples = load_samples(workspace)?;
    let mut outcomes: BTreeMap<String, u64> = BTreeMap::new();
    let mut solved = 0u64;
    let mut valid = 0u64;
    let mut rewards: Vec<f64> = Vec::new();
    let mut solve_times: Vec<f64> = Vec::new();
    let mut math_checked = 0u64;
    let mut math_correct = 0u64;
    let mut clusters_seen: BTreeMap<String, u64> = BTreeMap::new();
    for sample in &samples {
        let outcome = sample
            .get("outcome")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        *outcomes.entry(outcome.clone()).or_insert(0) += 1;
        if outcome == "solved" {
            solved += 1;
        }
        if sample.get("valid_for_training").and_then(Value::as_bool) == Some(true) {
            valid += 1;
        }
        if let Some(reward) = sample.pointer("/reward/reward").and_then(Value::as_f64) {
            rewards.push(reward);
        }
        if let Some(ms) = sample.pointer("/timing/solve_ms").and_then(Value::as_u64) {
            solve_times.push(ms as f64);
        }
        if let Some(correct) = sample.pointer("/math/correct").and_then(Value::as_bool) {
            math_checked += 1;
            if correct {
                math_correct += 1;
            }
        }
        if let Some(cluster) = sample.get("visual_cluster").and_then(Value::as_str) {
            *clusters_seen.entry(cluster.to_string()).or_insert(0) += 1;
        }
    }
    let visuals = VisualMap::load(&workspace.visuals_path())?;
    Ok(json!({
        "samples": samples.len(),
        "valid_for_training": valid,
        "solved": solved,
        "outcomes": outcomes,
        "mean_reward": super::rl::mean(&rewards).map(super::rl::round4),
        "mean_solve_ms": super::rl::mean(&solve_times).map(super::rl::round4),
        "math_checked": math_checked,
        "math_correct": math_correct,
        "math_accuracy": if math_checked > 0 { Some(super::rl::round4(math_correct as f64 / math_checked as f64)) } else { None },
        "visual_clusters_seen": clusters_seen.len(),
        "visuals": visuals.summary(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::extension_forge::workspace::{now_rfc3339, ForgeSession, ForgeWorkspace};

    fn session() -> ForgeSession {
        let at = now_rfc3339();
        ForgeSession {
            schema_version: 1,
            slug: "acme-widget".into(),
            family: "math_captcha".into(),
            family_source: "math".into(),
            canonical_kind: Some("math_captcha".into()),
            family_known: true,
            name: "Acme Widget".into(),
            version: "1.0.0".into(),
            description: "test".into(),
            host_patterns: vec![],
            capabilities: vec!["image_text".into()],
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

    fn png_fixture() -> Vec<u8> {
        super::super::visual::tests::encode_png(24, 24, &vec![90u8; 24 * 24 * 4])
    }

    #[test]
    fn a_solved_math_sample_records_reward_math_visual_and_cluster() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("ws"));
        workspace.create_dirs().unwrap();
        let mut current = session();
        workspace.save_session(&current).unwrap();
        let shot = workspace.screenshots_dir().join("challenge.png");
        std::fs::write(&shot, png_fixture()).unwrap();

        let input = ForgeSampleInput {
            outcome: "solved".into(),
            screenshot: Some("evidence/screenshots/challenge.png".into()),
            url: Some("https://example.com/login?next=/home".into()),
            host: None,
            prompt: Some("Solve: 7 + 5 = ?".into()),
            verdict: Some("T001".into()),
            verdict_code: None,
            math_expression: None,
            answer: Some("12".into()),
            expected_answer: None,
            solve_ms: Some(1500),
            capture_ms: Some(120),
            verify_ms: Some(300),
            total_ms: Some(2000),
            attempts: Some(1),
            retries: Some(0),
            policy_id: None,
            ocr_reading_id: None,
            challenge_stage: Some("inline_form_captcha".into()),
            solver_path: Some("ocr".into()),
            notes: Some("solved on the first try".into()),
        };
        let sample = record_sample(&workspace, &current, &input).unwrap();
        assert_eq!(sample["id"], "sample-0001");
        assert_eq!(sample["outcome"], "solved");
        assert_eq!(sample["solved"], true);
        assert_eq!(sample["host"], "example.com");
        assert_eq!(sample["math"]["computed"], 12);
        assert_eq!(sample["math"]["correct"], true);
        assert_eq!(sample["reward"]["reward"], 0.995);
        assert_eq!(sample["valid_for_training"], true);
        assert_eq!(sample["visual"]["width"], 24);
        assert_eq!(sample["visual_cluster"], "visual-0001");
        assert_eq!(sample["cluster_created"], true);
        assert!(sample["quality_flags"]
            .as_array()
            .unwrap()
            .iter()
            .any(|flag| flag == "missing_ocr_reading"));
        current.samples += 1;
        let summary = knowledge_summary(&workspace).unwrap();
        assert_eq!(summary["samples"], 1);
        assert_eq!(summary["solved"], 1);
        assert_eq!(summary["math_checked"], 1);
        assert_eq!(summary["math_accuracy"], 1.0);
        assert_eq!(summary["visual_clusters_seen"], 1);
        assert_eq!(summary["visuals"]["clusters"], 1);
    }

    #[test]
    fn wrong_risk_excluded_and_false_success_samples_get_their_rewards() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("ws"));
        workspace.create_dirs().unwrap();
        let current = session();
        workspace.save_session(&current).unwrap();

        let base = |outcome: &str, verdict: Option<&str>, answer: Option<&str>| ForgeSampleInput {
            outcome: outcome.into(),
            screenshot: None,
            url: Some("https://example.com/form".into()),
            host: None,
            prompt: Some("4 x 6 = ?".into()),
            verdict: verdict.map(str::to_string),
            verdict_code: None,
            math_expression: None,
            answer: answer.map(str::to_string),
            expected_answer: None,
            solve_ms: Some(800),
            capture_ms: None,
            verify_ms: None,
            total_ms: None,
            attempts: None,
            retries: None,
            policy_id: None,
            ocr_reading_id: None,
            challenge_stage: None,
            solver_path: None,
            notes: None,
        };

        let wrong = record_sample(
            &workspace,
            &current,
            &base("wrong_answer", Some("F015"), Some("25")),
        )
        .unwrap();
        assert_eq!(wrong["math"]["computed"], 24);
        assert_eq!(wrong["math"]["correct"], false);
        assert_eq!(wrong["reward"]["reward"], -0.5);
        assert_eq!(wrong["verdict_class"], "wrong_answer");

        let risk = record_sample(
            &workspace,
            &current,
            &base(
                "risk_block",
                Some("F024 automated input detected"),
                Some("24"),
            ),
        )
        .unwrap();
        assert_eq!(risk["verdict_class"], "risk_block");
        assert_eq!(risk["reward"]["reward"], -1.0);

        let credential = record_sample(
            &workspace,
            &current,
            &base("credential_rejection", Some("wrong password"), None),
        )
        .unwrap();
        assert_eq!(credential["reward"]["reward"], Value::Null);
        assert_eq!(credential["reward"]["excluded"], true);
        assert_eq!(credential["valid_for_training"], false);

        let false_success = record_sample(
            &workspace,
            &current,
            &base("false_success", Some("verified"), Some("24")),
        )
        .unwrap();
        assert_eq!(false_success["reward"]["reward"], -1.0);
        assert_eq!(false_success["valid_for_training"], false);
        assert!(false_success["quality_flags"]
            .as_array()
            .unwrap()
            .iter()
            .any(|flag| flag == "false_success_invalid_for_training"));

        let contradiction = record_sample(
            &workspace,
            &current,
            &base("solved", Some("F015"), Some("24")),
        )
        .unwrap();
        assert_eq!(contradiction["reward"]["contradiction_penalty"], 0.5);
        assert!(contradiction["quality_flags"]
            .as_array()
            .unwrap()
            .iter()
            .any(|flag| flag == "verdict_contradicts_outcome"));

        let summary = knowledge_summary(&workspace).unwrap();
        assert_eq!(summary["samples"], 5);
        assert_eq!(summary["valid_for_training"], 3);
        assert_eq!(summary["solved"], 1);
        assert_eq!(summary["math_checked"], 4);
        assert_eq!(summary["math_correct"], 3);
    }

    #[test]
    fn an_unknown_outcome_or_missing_screenshot_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("ws"));
        workspace.create_dirs().unwrap();
        let current = session();
        workspace.save_session(&current).unwrap();
        let mut input = ForgeSampleInput {
            outcome: "teleported".into(),
            screenshot: None,
            url: None,
            host: None,
            prompt: None,
            verdict: None,
            verdict_code: None,
            math_expression: None,
            answer: None,
            expected_answer: None,
            solve_ms: None,
            capture_ms: None,
            verify_ms: None,
            total_ms: None,
            attempts: None,
            retries: None,
            policy_id: None,
            ocr_reading_id: None,
            challenge_stage: None,
            solver_path: None,
            notes: None,
        };
        let error = record_sample(&workspace, &current, &input).unwrap_err();
        assert!(
            error.to_string().contains("outcome 'teleported'"),
            "{error}"
        );
        input.outcome = "solved".into();
        input.screenshot = Some("nope.png".into());
        let error = record_sample(&workspace, &current, &input).unwrap_err();
        assert!(error.to_string().contains("does not exist"), "{error}");
        input.screenshot = None;
        input.ocr_reading_id = Some("ocr-9999".into());
        let error = record_sample(&workspace, &current, &input).unwrap_err();
        assert!(error.to_string().contains("ocr-9999"), "{error}");
    }

    #[test]
    fn hosts_parse_from_urls_and_validation() {
        assert_eq!(
            host_from_url("https://login.example.com:8443/path"),
            Some("login.example.com".into())
        );
        assert_eq!(
            host_from_url("user:pass@example.com/x"),
            Some("example.com".into())
        );
        assert_eq!(host_from_url(""), None);
        assert_eq!(
            host_from_url("https://Example.COM/login"),
            Some("example.com".into())
        );
    }
}
