//! Reinforcement-learning policy candidates and offline replay evaluation.
//!
//! A policy is a versioned, inspectable configuration document: the OCR gate
//! (`min_votes`, `min_share`, `min_score`, whether a reading is required), the
//! arithmetic gate, the timing profile, the interaction profile and the verdict
//! codes. Nothing about it is hidden in code.
//!
//! `evaluate` replays every candidate over the real samples in the knowledge
//! base and computes the deterministic metrics the RL skill asks for:
//! precision, recall, accuracy, the Wilson lower bound of precision, success
//! rate, timing distribution, arithmetic accuracy and visual-cluster coverage.
//! A candidate that clears the offline gate becomes `canary`; only a candidate
//! whose own live trials also clear the ~8/10 trial gate becomes `promoted`,
//! superseding the previous policy while keeping a rollback pointer to it.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{ToolResult, UcMcpError};

use super::knowledge::load_samples;
use super::rl::{mean, percentile, round4, wilson_lower, VerdictClass};
use super::workspace::{now_rfc3339, ForgeSession, ForgeWorkspace};

/// Policy store schema version.
pub const POLICY_SCHEMA_VERSION: u32 = 1;
/// The baseline policy id.
pub const DEFAULT_POLICY_ID: &str = "policy-default";
/// Candidate policy id prefix.
pub const POLICY_ID_PREFIX: &str = "policy-";
/// Minimum valid samples before a candidate can pass the offline gate.
pub const MIN_REPLAY_SAMPLES: usize = 5;
/// Minimum precision (accepted and solved / accepted).
pub const MIN_PRECISION: f64 = 0.8;
/// Minimum recall (accepted and solved / solved).
pub const MIN_RECALL: f64 = 0.5;
/// Minimum arithmetic accuracy when arithmetic samples exist.
pub const MIN_MATH_ACCURACY: f64 = 0.9;
/// How far recall may drop below the baseline before it counts as a
/// regression.
pub const RECALL_REGRESSION_TOLERANCE: f64 = 0.05;
/// Two-sided 95% normal quantile for the Wilson lower bound.
pub const WILSON_Z: f64 = 1.96;

/// OCR acceptance gate of a policy.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OcrGate {
    /// Whether a sample must carry an accepted OCR reading to pass.
    pub require_reading: bool,
    /// Minimum number of judges that must back the reading.
    pub min_votes: u32,
    /// Minimum panel confidence share behind the reading.
    pub min_share: f64,
    /// Minimum reading score.
    pub min_score: f64,
}

/// Arithmetic gate of a policy.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MathGate {
    /// Whether a sample whose arithmetic check failed is rejected.
    pub require_correct: bool,
}

/// Timing profile of a policy.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimingPolicy {
    /// Deadline for one challenge attempt, in milliseconds.
    pub solve_timeout_ms: u64,
    /// Settle delay after the challenge appears, in milliseconds.
    pub settle_ms: u64,
    /// Poll interval while waiting for the verify response, in milliseconds.
    pub poll_ms: u64,
}

/// Interaction profile of a policy.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InteractionPolicy {
    /// Pointer model (`human` or `synthetic`).
    pub pointer: String,
    /// Click order (`row_major` or `column_major`).
    pub click_order: String,
    /// Submit ownership (`click` or `enter`).
    pub submit: String,
}

/// Verdict-code vocabulary of a policy.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerdictPolicy {
    /// Codes that mean a pass.
    pub success_codes: Vec<String>,
    /// Codes that mean a risk block.
    pub risk_codes: Vec<String>,
    /// Codes that mean a wrong answer.
    pub wrong_codes: Vec<String>,
}

/// The complete inspectable parameters of one policy.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyParams {
    /// OCR acceptance gate.
    pub ocr: OcrGate,
    /// Arithmetic gate.
    pub math: MathGate,
    /// Timing profile.
    pub timing: TimingPolicy,
    /// Interaction profile.
    pub interaction: InteractionPolicy,
    /// Verdict-code vocabulary.
    pub verdict: VerdictPolicy,
}

impl Default for PolicyParams {
    fn default() -> Self {
        PolicyParams {
            ocr: OcrGate {
                require_reading: true,
                min_votes: 2,
                min_share: 0.85,
                min_score: 0.62,
            },
            math: MathGate {
                require_correct: true,
            },
            timing: TimingPolicy {
                solve_timeout_ms: 30_000,
                settle_ms: 400,
                poll_ms: 250,
            },
            interaction: InteractionPolicy {
                pointer: "human".to_string(),
                click_order: "row_major".to_string(),
                submit: "click".to_string(),
            },
            verdict: VerdictPolicy {
                success_codes: vec!["T001".to_string()],
                risk_codes: vec!["F001".to_string(), "F024".to_string()],
                wrong_codes: vec!["F015".to_string()],
            },
        }
    }
}

/// Deep-merge a partial parameter document over the defaults and validate it.
pub fn merge_params(base: &PolicyParams, patch: Option<&Value>) -> ToolResult<PolicyParams> {
    let mut document = serde_json::to_value(base)?;
    if let Some(patch) = patch {
        let Some(patch_object) = patch.as_object() else {
            return Err(UcMcpError::InvalidArgument(
                "policy.params must be a JSON object".to_string(),
            ));
        };
        let target = document
            .as_object_mut()
            .expect("PolicyParams serialises to an object");
        merge_objects(target, patch_object, "params")?;
    }
    serde_json::from_value::<PolicyParams>(document).map_err(|error| {
        UcMcpError::InvalidArgument(format!(
            "policy.params is not a valid policy document: {error}"
        ))
    })
}

fn merge_objects(
    target: &mut serde_json::Map<String, Value>,
    patch: &serde_json::Map<String, Value>,
    path: &str,
) -> ToolResult<()> {
    for (key, value) in patch {
        match target.get_mut(key) {
            Some(Value::Object(child)) => {
                let Some(patch_child) = value.as_object() else {
                    return Err(UcMcpError::InvalidArgument(format!(
                        "policy {path}.{key} must be an object"
                    )));
                };
                merge_objects(child, patch_child, &format!("{path}.{key}"))?;
            }
            Some(slot) => {
                *slot = value.clone();
            }
            None => {
                return Err(UcMcpError::InvalidArgument(format!(
                    "unknown policy parameter {path}.{key}; known parameters: ocr, math, timing, interaction, verdict"
                )));
            }
        }
    }
    Ok(())
}

/// One policy candidate with its status and evaluation results.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForgePolicy {
    /// Policy id.
    pub id: String,
    /// Human name.
    pub name: String,
    /// What the candidate changes.
    #[serde(default)]
    pub description: String,
    /// `candidate`, `canary`, `quarantined`, `promoted`, `superseded` or
    /// `rolled_back`.
    pub status: String,
    /// The policy parameters.
    pub params: PolicyParams,
    /// Policy this candidate was derived from.
    #[serde(default)]
    pub parent: Option<String>,
    /// Created timestamp.
    pub created_at: String,
    /// Updated timestamp.
    pub updated_at: String,
    /// Last replay metrics.
    #[serde(default)]
    pub metrics: Option<Value>,
    /// Last offline gate result.
    #[serde(default)]
    pub offline_gate: Option<Value>,
    /// Live trial statistics for this policy.
    #[serde(default)]
    pub trials: Option<Value>,
    /// The policy to roll back to.
    #[serde(default)]
    pub rollback_to: Option<String>,
}

impl ForgePolicy {
    /// JSON form for the tool.
    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

/// The policy store persisted at `knowledge/policies.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyStore {
    /// Schema version.
    pub schema_version: u32,
    /// Policies in creation order.
    #[serde(default)]
    pub policies: Vec<ForgePolicy>,
    /// The currently promoted policy id.
    #[serde(default)]
    pub promoted: Option<String>,
    /// Last update timestamp.
    #[serde(default)]
    pub updated_at: String,
}

impl Default for PolicyStore {
    fn default() -> Self {
        PolicyStore {
            schema_version: POLICY_SCHEMA_VERSION,
            policies: Vec::new(),
            promoted: None,
            updated_at: String::new(),
        }
    }
}

impl PolicyStore {
    /// Load the store, returning an empty one when the file does not exist.
    pub fn load(path: &std::path::Path) -> ToolResult<Self> {
        if !path.exists() {
            return Ok(PolicyStore::default());
        }
        let raw = std::fs::read_to_string(path).map_err(|error| UcMcpError::io_at(path, error))?;
        let mut store: PolicyStore = serde_json::from_str(&raw)?;
        if store.schema_version == 0 {
            store.schema_version = POLICY_SCHEMA_VERSION;
        }
        Ok(store)
    }

    /// Persist the store atomically.
    pub fn save(&self, path: &std::path::Path) -> ToolResult<()> {
        let parent = path.parent().unwrap_or_else(|| std::path::Path::new("."));
        std::fs::create_dir_all(parent).map_err(|error| UcMcpError::io_at(parent, error))?;
        let body = format!("{}\n", serde_json::to_string_pretty(self)?);
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, body.as_bytes())
            .map_err(|error| UcMcpError::io_at(&temporary, error))?;
        std::fs::rename(&temporary, path).map_err(|error| UcMcpError::io_at(path, error))
    }

    /// Find a policy by id.
    pub fn find(&self, id: &str) -> Option<&ForgePolicy> {
        self.policies.iter().find(|policy| policy.id == id)
    }

    /// Find a policy mutably by id.
    pub fn find_mut(&mut self, id: &str) -> Option<&mut ForgePolicy> {
        self.policies.iter_mut().find(|policy| policy.id == id)
    }

    fn next_number(&self) -> u32 {
        self.policies
            .iter()
            .filter_map(|policy| policy.id.strip_prefix(POLICY_ID_PREFIX))
            .filter_map(|suffix| suffix.parse::<u32>().ok())
            .max()
            .unwrap_or(0)
            + 1
    }

    /// Make sure the baseline policy exists so replay always has a reference.
    pub fn ensure_default(&mut self, at: &str) -> &ForgePolicy {
        if self.find(DEFAULT_POLICY_ID).is_none() {
            self.policies.insert(
                0,
                ForgePolicy {
                    id: DEFAULT_POLICY_ID.to_string(),
                    name: "default".to_string(),
                    description: "Baseline policy: the shipped OCR gate (at least 2 judges, 0.85 share, 0.62 score), arithmetic check required, the slider verdict-code vocabulary".to_string(),
                    status: "candidate".to_string(),
                    params: PolicyParams::default(),
                    parent: None,
                    created_at: at.to_string(),
                    updated_at: at.to_string(),
                    metrics: None,
                    offline_gate: None,
                    trials: None,
                    rollback_to: None,
                },
            );
            self.updated_at = at.to_string();
        }
        self.find(DEFAULT_POLICY_ID).expect("inserted above")
    }
}

/// Caller input for creating or updating a policy candidate.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct ForgePolicyInput {
    /// Existing candidate id to update; omit to create a new candidate.
    #[serde(default)]
    pub id: Option<String>,
    /// Human name.
    #[serde(default)]
    pub name: Option<String>,
    /// What the candidate changes and which failure cluster it addresses.
    #[serde(default)]
    pub description: Option<String>,
    /// Partial parameter document merged over the policy's current parameters.
    #[serde(default)]
    pub params: Option<Value>,
    /// Policy this candidate was derived from.
    #[serde(default)]
    pub parent: Option<String>,
}

/// Create or update one policy candidate.
pub fn create_or_update_policy(
    workspace: &ForgeWorkspace,
    session: &mut ForgeSession,
    input: &ForgePolicyInput,
) -> ToolResult<ForgePolicy> {
    workspace.create_dirs()?;
    let at = now_rfc3339();
    let mut store = PolicyStore::load(&workspace.policies_path())?;
    store.ensure_default(&at);

    let existing_id = input
        .id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let policy = if let Some(id) = existing_id {
        let Some(existing) = store.find_mut(id) else {
            return Err(UcMcpError::InvalidArgument(format!(
                "policy '{id}' does not exist; omit id to create a candidate"
            )));
        };
        if matches!(existing.status.as_str(), "promoted" | "superseded") {
            return Err(UcMcpError::InvalidArgument(format!(
                "policy '{id}' is {} and immutable; create a new candidate with a new parameter document instead",
                existing.status
            )));
        }
        if let Some(name) = input
            .name
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            existing.name = name.to_string();
        }
        if let Some(description) = input
            .description
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            existing.description = description.to_string();
        }
        if let Some(parent) = input
            .parent
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            existing.parent = Some(parent.to_string());
        }
        if let Some(patch) = input.params.as_ref() {
            let base = existing.params.clone();
            existing.params = merge_params(&base, Some(patch))?;
        }
        existing.status = "candidate".to_string();
        existing.metrics = None;
        existing.offline_gate = None;
        existing.trials = None;
        existing.updated_at = at.clone();
        existing.clone()
    } else {
        let number = store.next_number();
        let id = format!("{POLICY_ID_PREFIX}{number:04}");
        let params = merge_params(&PolicyParams::default(), input.params.as_ref())?;
        let policy = ForgePolicy {
            id: id.clone(),
            name: input
                .name
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| id.clone()),
            description: input
                .description
                .as_deref()
                .map(str::trim)
                .map(str::to_string)
                .unwrap_or_default(),
            status: "candidate".to_string(),
            params,
            parent: input
                .parent
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .or_else(|| Some(DEFAULT_POLICY_ID.to_string())),
            created_at: at.clone(),
            updated_at: at.clone(),
            metrics: None,
            offline_gate: None,
            trials: None,
            rollback_to: None,
        };
        store.policies.push(policy.clone());
        policy
    };
    store.updated_at = at.clone();
    store.save(&workspace.policies_path())?;
    session.policies = store.policies.len() as u64;
    session.updated_at = at;
    Ok(policy)
}

fn verdict_gate_rejects(policy: &ForgePolicy, sample: &Value) -> bool {
    let raw = sample
        .get("verdict")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let class = VerdictClass::parse(
        sample
            .get("verdict_class")
            .and_then(Value::as_str)
            .unwrap_or("unknown"),
    );
    if !raw.is_empty() {
        if policy
            .params
            .verdict
            .risk_codes
            .iter()
            .any(|code| raw.contains(&code.to_ascii_lowercase()))
        {
            return true;
        }
        if policy
            .params
            .verdict
            .wrong_codes
            .iter()
            .any(|code| raw.contains(&code.to_ascii_lowercase()))
        {
            return true;
        }
        if policy
            .params
            .verdict
            .success_codes
            .iter()
            .any(|code| raw.contains(&code.to_ascii_lowercase()))
        {
            return false;
        }
    }
    matches!(class, VerdictClass::RiskBlock | VerdictClass::WrongAnswer)
}

fn ocr_gate_accepts(policy: &ForgePolicy, sample: &Value) -> bool {
    if !policy.params.ocr.require_reading {
        return true;
    }
    let Some(ocr) = sample.get("ocr").filter(|value| !value.is_null()) else {
        return false;
    };
    if ocr.get("accepted").and_then(Value::as_bool) != Some(true) {
        return false;
    }
    let votes = ocr.get("votes").and_then(Value::as_u64).unwrap_or(0) as u32;
    let share = ocr.get("share").and_then(Value::as_f64).unwrap_or(0.0);
    let score = ocr.get("score").and_then(Value::as_f64).unwrap_or(0.0);
    votes >= policy.params.ocr.min_votes
        && share >= policy.params.ocr.min_share
        && score >= policy.params.ocr.min_score
}

fn math_gate_accepts(policy: &ForgePolicy, sample: &Value) -> bool {
    if !policy.params.math.require_correct {
        return true;
    }
    sample.pointer("/math/correct").and_then(Value::as_bool) != Some(false)
}

/// Replay one policy over the real samples and return its metrics.
pub fn replay_policy(policy: &ForgePolicy, samples: &[Value]) -> Value {
    let mut scoped = 0u64;
    let mut accepted = 0u64;
    let mut solved = 0u64;
    let mut true_positive = 0u64;
    let mut false_positive = 0u64;
    let mut false_negative = 0u64;
    let mut true_negative = 0u64;
    let mut rejected_by_ocr = 0u64;
    let mut rejected_by_math = 0u64;
    let mut rejected_by_verdict = 0u64;
    let mut risk_blocks = 0u64;
    let mut math_samples = 0u64;
    let mut math_correct = 0u64;
    let mut solve_times: Vec<f64> = Vec::new();
    let mut ocr_votes: Vec<f64> = Vec::new();
    let mut ocr_shares: Vec<f64> = Vec::new();
    let mut clusters: BTreeSet<String> = BTreeSet::new();
    let mut accepted_clusters: BTreeSet<String> = BTreeSet::new();
    let mut outcomes: BTreeMap<String, u64> = BTreeMap::new();

    for sample in samples {
        if sample.get("valid_for_training").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        scoped += 1;
        let outcome = sample
            .get("outcome")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        *outcomes.entry(outcome.clone()).or_insert(0) += 1;
        if outcome == "risk_block" {
            risk_blocks += 1;
        }
        if let Some(cluster) = sample.get("visual_cluster").and_then(Value::as_str) {
            clusters.insert(cluster.to_string());
        }
        if let Some(correct) = sample.pointer("/math/correct").and_then(Value::as_bool) {
            math_samples += 1;
            if correct {
                math_correct += 1;
            }
        }
        if let Some(ocr) = sample.get("ocr").filter(|value| !value.is_null()) {
            if let Some(votes) = ocr.get("votes").and_then(Value::as_f64) {
                ocr_votes.push(votes);
            }
            if let Some(share) = ocr.get("share").and_then(Value::as_f64) {
                ocr_shares.push(share);
            }
        }
        let ocr_ok = ocr_gate_accepts(policy, sample);
        let math_ok = math_gate_accepts(policy, sample);
        let verdict_ok = !verdict_gate_rejects(policy, sample);
        if !ocr_ok {
            rejected_by_ocr += 1;
        }
        if !math_ok {
            rejected_by_math += 1;
        }
        if !verdict_ok {
            rejected_by_verdict += 1;
        }
        let accept = ocr_ok && math_ok && verdict_ok;
        let actual_solved = sample.get("solved").and_then(Value::as_bool) == Some(true);
        if actual_solved {
            solved += 1;
        }
        match (accept, actual_solved) {
            (true, true) => true_positive += 1,
            (true, false) => false_positive += 1,
            (false, true) => false_negative += 1,
            (false, false) => true_negative += 1,
        }
        if accept {
            accepted += 1;
            if let Some(cluster) = sample.get("visual_cluster").and_then(Value::as_str) {
                accepted_clusters.insert(cluster.to_string());
            }
            if let Some(ms) = sample.pointer("/timing/solve_ms").and_then(Value::as_u64) {
                solve_times.push(ms as f64);
            }
        }
    }

    let precision = if true_positive + false_positive > 0 {
        Some(true_positive as f64 / (true_positive + false_positive) as f64)
    } else {
        None
    };
    let recall = if true_positive + false_negative > 0 {
        Some(true_positive as f64 / (true_positive + false_negative) as f64)
    } else {
        None
    };
    let accuracy = if scoped > 0 {
        Some((true_positive + true_negative) as f64 / scoped as f64)
    } else {
        None
    };
    json!({
        "samples": scoped,
        "accepted": accepted,
        "solved": solved,
        "true_positive": true_positive,
        "false_positive": false_positive,
        "false_negative": false_negative,
        "true_negative": true_negative,
        "precision": precision.map(round4),
        "recall": recall.map(round4),
        "accuracy": accuracy.map(round4),
        "precision_wilson_lower": if true_positive + false_positive > 0 {
            wilson_lower(true_positive, true_positive + false_positive, WILSON_Z).map(round4)
        } else {
            None
        },
        "success_rate": if scoped > 0 { Some(round4(solved as f64 / scoped as f64)) } else { None },
        "accepted_success_rate": if accepted > 0 { Some(round4(true_positive as f64 / accepted as f64)) } else { None },
        "mean_solve_ms": mean(&solve_times).map(round4),
        "p50_solve_ms": percentile(&solve_times, 0.5).map(round4),
        "p90_solve_ms": percentile(&solve_times, 0.9).map(round4),
        "mean_ocr_votes": mean(&ocr_votes).map(round4),
        "mean_ocr_share": mean(&ocr_shares).map(round4),
        "math_samples": math_samples,
        "math_correct": math_correct,
        "math_accuracy": if math_samples > 0 { Some(round4(math_correct as f64 / math_samples as f64)) } else { None },
        "risk_blocks": risk_blocks,
        "rejected_by_ocr": rejected_by_ocr,
        "rejected_by_math": rejected_by_math,
        "rejected_by_verdict": rejected_by_verdict,
        "visual_clusters": clusters.len(),
        "visual_clusters_covered": accepted_clusters.len(),
        "outcomes": outcomes,
    })
}

/// Apply the offline promotion gate to one candidate's metrics.
pub fn offline_gate(metrics: &Value, baseline: Option<&Value>) -> Value {
    let mut reasons: Vec<String> = Vec::new();
    let samples = metrics["samples"].as_u64().unwrap_or(0) as usize;
    if samples < MIN_REPLAY_SAMPLES {
        reasons.push(format!(
            "insufficient real samples: {samples} of {MIN_REPLAY_SAMPLES} required"
        ));
    }
    match metrics["precision"].as_f64() {
        Some(precision) if precision >= MIN_PRECISION => {}
        Some(precision) => reasons.push(format!(
            "precision {precision:.3} is below {MIN_PRECISION:.2}"
        )),
        None => reasons.push("no accepted samples: precision is undefined".to_string()),
    }
    match metrics["recall"].as_f64() {
        Some(recall) if recall >= MIN_RECALL => {}
        Some(recall) => reasons.push(format!("recall {recall:.3} is below {MIN_RECALL:.2}")),
        None => reasons.push("no solved samples: recall is undefined".to_string()),
    }
    if let Some(accuracy) = metrics["math_accuracy"].as_f64() {
        if accuracy < MIN_MATH_ACCURACY {
            reasons.push(format!(
                "arithmetic accuracy {accuracy:.3} is below {MIN_MATH_ACCURACY:.2}"
            ));
        }
    }
    if let (Some(baseline), Some(candidate_recall)) = (baseline, metrics["recall"].as_f64()) {
        if let Some(baseline_recall) = baseline["recall"].as_f64() {
            if candidate_recall + RECALL_REGRESSION_TOLERANCE < baseline_recall {
                reasons.push(format!(
                    "recall {candidate_recall:.3} regresses below the baseline {baseline_recall:.3} by more than {RECALL_REGRESSION_TOLERANCE:.2}"
                ));
            }
        }
    }
    json!({
        "passed": reasons.is_empty(),
        "reasons": reasons,
        "thresholds": {
            "min_samples": MIN_REPLAY_SAMPLES,
            "min_precision": MIN_PRECISION,
            "min_recall": MIN_RECALL,
            "min_math_accuracy": MIN_MATH_ACCURACY,
            "recall_regression_tolerance": RECALL_REGRESSION_TOLERANCE,
        },
    })
}

/// Promote policies whose offline gate passed and whose own live trials
/// passed the ~8/10 trial gate, superseding the previous promoted policy.
pub fn refresh_policy_promotion(
    store: &mut PolicyStore,
    trials: &[Value],
    session: &mut ForgeSession,
    at: &str,
) -> bool {
    let mut changed = false;
    for index in 0..store.policies.len() {
        let id = store.policies[index].id.clone();
        let stats = super::trials::trial_gate(trials, &session.version, Some(&id));
        store.policies[index].trials = Some(stats.clone());
        let offline_passed = store.policies[index]
            .offline_gate
            .as_ref()
            .and_then(|gate| gate.get("passed"))
            .and_then(Value::as_bool)
            == Some(true);
        let proven = stats["gate"]["proven"].as_bool() == Some(true);
        let status = store.policies[index].status.clone();
        if offline_passed
            && proven
            && matches!(status.as_str(), "candidate" | "canary" | "quarantined")
            && store.promoted.as_deref() != Some(id.as_str())
        {
            let previous = store.promoted.clone();
            if let Some(previous_id) = &previous {
                if let Some(previous_policy) = store.find_mut(previous_id) {
                    previous_policy.status = "superseded".to_string();
                    previous_policy.rollback_to = Some(id.clone());
                    previous_policy.updated_at = at.to_string();
                }
            }
            if let Some(policy) = store.find_mut(&id) {
                policy.status = "promoted".to_string();
                policy.rollback_to = previous.clone();
                policy.updated_at = at.to_string();
            }
            store.promoted = Some(id.clone());
            session.promoted_policy = Some(id);
            changed = true;
        }
    }
    if changed {
        store.updated_at = at.to_string();
    }
    changed
}

/// Replay every policy over the knowledge base, update statuses and gates,
/// promote policies whose live trials passed, and write `knowledge/replay.json`.
pub fn evaluate_policies(
    workspace: &ForgeWorkspace,
    session: &mut ForgeSession,
) -> ToolResult<Value> {
    workspace.create_dirs()?;
    let at = now_rfc3339();
    let samples = load_samples(workspace)?;
    let trials = workspace.read_jsonl(&workspace.trials_path())?;
    let mut store = PolicyStore::load(&workspace.policies_path())?;
    store.ensure_default(&at);

    let baseline_id = store
        .promoted
        .clone()
        .unwrap_or_else(|| DEFAULT_POLICY_ID.to_string());
    let baseline_metrics = store
        .find(&baseline_id)
        .map(|policy| replay_policy(policy, &samples));

    for index in 0..store.policies.len() {
        let metrics = replay_policy(&store.policies[index], &samples);
        let baseline = if store.policies[index].id == baseline_id {
            None
        } else {
            baseline_metrics.as_ref()
        };
        let gate = offline_gate(&metrics, baseline);
        let passed = gate["passed"].as_bool() == Some(true);
        let policy = &mut store.policies[index];
        policy.metrics = Some(metrics);
        policy.offline_gate = Some(gate);
        policy.updated_at = at.clone();
        if !matches!(policy.status.as_str(), "promoted" | "superseded") {
            policy.status = if passed {
                "canary".to_string()
            } else if policy
                .metrics
                .as_ref()
                .and_then(|value| value["samples"].as_u64())
                .unwrap_or(0)
                >= MIN_REPLAY_SAMPLES as u64
            {
                "quarantined".to_string()
            } else {
                "candidate".to_string()
            };
        }
    }

    refresh_policy_promotion(&mut store, &trials, session, &at);
    store.updated_at = at.clone();
    store.save(&workspace.policies_path())?;

    let replay = json!({
        "evaluated_at": at,
        "samples": samples.len(),
        "baseline": baseline_id,
        "promoted": store.promoted,
        "policies": store.policies.iter().map(|policy| json!({
            "id": policy.id,
            "name": policy.name,
            "status": policy.status,
            "parent": policy.parent,
            "rollback_to": policy.rollback_to,
            "metrics": policy.metrics,
            "offline_gate": policy.offline_gate,
            "trials": policy.trials,
        })).collect::<Vec<_>>(),
    });
    let replay_path = workspace.replay_path();
    std::fs::write(
        &replay_path,
        format!("{}\n", serde_json::to_string_pretty(&replay)?).as_bytes(),
    )
    .map_err(|error| UcMcpError::io_at(&replay_path, error))?;

    session.policies = store.policies.len() as u64;
    session.updated_at = at;
    Ok(replay)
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

    fn sample(
        id: &str,
        outcome: &str,
        votes: Option<u32>,
        share: Option<f64>,
        math_correct: Option<bool>,
        cluster: &str,
    ) -> Value {
        let solved = outcome == "solved";
        json!({
            "id": id,
            "outcome": outcome,
            "solved": solved,
            "valid_for_training": outcome != "credential_rejection" && outcome != "false_success",
            "verdict": if solved { "T001" } else { "F015" },
            "verdict_class": if solved { "success" } else { "wrong_answer" },
            "math": {"correct": math_correct},
            "timing": {"solve_ms": 1000},
            "ocr": votes.map(|votes| json!({"accepted": true, "votes": votes, "share": share.unwrap_or(0.9), "score": 0.95})),
            "visual_cluster": cluster,
        })
    }

    #[test]
    fn replay_metrics_count_true_false_positives_and_negatives() {
        let mut expired = sample(
            "s3",
            "expired",
            Some(9),
            Some(0.95),
            Some(true),
            "visual-0002",
        );
        expired["verdict"] = json!("challenge expired");
        expired["verdict_class"] = json!("expired");
        let samples = vec![
            sample(
                "s1",
                "solved",
                Some(11),
                Some(0.98),
                Some(true),
                "visual-0001",
            ),
            sample(
                "s2",
                "solved",
                Some(3),
                Some(0.9),
                Some(true),
                "visual-0001",
            ),
            expired,
            sample(
                "s4",
                "wrong_answer",
                Some(9),
                Some(0.95),
                Some(true),
                "visual-0002",
            ),
            sample(
                "s5",
                "solved",
                Some(1),
                Some(0.6),
                Some(true),
                "visual-0002",
            ),
            sample(
                "s6",
                "credential_rejection",
                Some(9),
                Some(0.95),
                None,
                "visual-0002",
            ),
        ];
        let policy = ForgePolicy {
            id: "policy-default".into(),
            name: "default".into(),
            description: String::new(),
            status: "candidate".into(),
            params: PolicyParams::default(),
            parent: None,
            created_at: String::new(),
            updated_at: String::new(),
            metrics: None,
            offline_gate: None,
            trials: None,
            rollback_to: None,
        };
        let metrics = replay_policy(&policy, &samples);
        assert_eq!(metrics["samples"], 5, "credential_rejection is excluded");
        assert_eq!(metrics["accepted"], 3);
        assert_eq!(metrics["solved"], 3);
        assert_eq!(metrics["true_positive"], 2);
        assert_eq!(
            metrics["false_positive"], 1,
            "the expired instance was accepted"
        );
        assert_eq!(
            metrics["false_negative"], 1,
            "the low-vote reading was rejected"
        );
        assert_eq!(
            metrics["true_negative"], 1,
            "the F015 wrong answer was rejected"
        );
        assert_eq!(metrics["precision"], 0.6667);
        assert_eq!(metrics["recall"], 0.6667);
        assert_eq!(metrics["rejected_by_ocr"], 1);
        assert_eq!(metrics["rejected_by_verdict"], 1);
        assert_eq!(metrics["visual_clusters"], 2);
        assert_eq!(metrics["visual_clusters_covered"], 2);
        assert_eq!(metrics["math_samples"], 5);
        assert_eq!(metrics["math_accuracy"], 1.0);
        assert!(metrics["precision_wilson_lower"].as_f64().unwrap() < 0.6667);

        let gate = offline_gate(&metrics, None);
        assert_eq!(gate["passed"], false);
        let reasons = gate["reasons"].as_array().unwrap();
        assert!(reasons
            .iter()
            .any(|reason| reason.as_str().unwrap().contains("precision")));
        assert!(!reasons
            .iter()
            .any(|reason| reason.as_str().unwrap().contains("recall")));
    }

    #[test]
    fn a_clean_policy_passes_the_offline_gate_and_a_stricter_one_quarantines() {
        let mut samples = Vec::new();
        for index in 0..6 {
            samples.push(sample(
                &format!("s{index}"),
                "solved",
                Some(10),
                Some(0.95),
                Some(true),
                "visual-0001",
            ));
        }
        samples.push(sample(
            "s6",
            "wrong_answer",
            Some(1),
            Some(0.4),
            Some(true),
            "visual-0001",
        ));
        let default_policy = ForgePolicy {
            id: DEFAULT_POLICY_ID.into(),
            name: "default".into(),
            description: String::new(),
            status: "candidate".into(),
            params: PolicyParams::default(),
            parent: None,
            created_at: String::new(),
            updated_at: String::new(),
            metrics: None,
            offline_gate: None,
            trials: None,
            rollback_to: None,
        };
        let metrics = replay_policy(&default_policy, &samples);
        assert_eq!(metrics["samples"], 7);
        assert_eq!(metrics["accepted"], 6);
        assert_eq!(metrics["true_positive"], 6);
        assert_eq!(metrics["false_positive"], 0);
        assert_eq!(metrics["recall"], 1.0);
        assert_eq!(metrics["precision"], 1.0);
        let gate = offline_gate(&metrics, None);
        assert_eq!(gate["passed"], true, "{gate}");

        let mut strict = default_policy.clone();
        strict.params.ocr.min_votes = 12;
        let strict_metrics = replay_policy(&strict, &samples);
        assert_eq!(strict_metrics["accepted"], 0);
        assert_eq!(strict_metrics["recall"], 0.0);
        let strict_gate = offline_gate(&strict_metrics, Some(&metrics));
        assert_eq!(strict_gate["passed"], false);
        assert!(strict_gate["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| reason.as_str().unwrap().contains("recall")));
    }

    #[test]
    fn a_policy_that_ignores_math_fails_the_arithmetic_gate() {
        let mut samples = Vec::new();
        for index in 0..6 {
            let math = if index < 2 { Some(false) } else { Some(true) };
            samples.push(sample(
                &format!("s{index}"),
                "solved",
                Some(10),
                Some(0.95),
                math,
                "visual-0001",
            ));
        }
        let policy = ForgePolicy {
            id: "policy-0001".into(),
            name: "no-math-gate".into(),
            description: String::new(),
            status: "candidate".into(),
            params: PolicyParams {
                math: MathGate {
                    require_correct: false,
                },
                ..PolicyParams::default()
            },
            parent: None,
            created_at: String::new(),
            updated_at: String::new(),
            metrics: None,
            offline_gate: None,
            trials: None,
            rollback_to: None,
        };
        let metrics = replay_policy(&policy, &samples);
        assert_eq!(metrics["math_accuracy"], 0.6667);
        assert_eq!(metrics["accepted"], 6);
        let gate = offline_gate(&metrics, None);
        assert_eq!(gate["passed"], false);
        assert!(gate["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| reason.as_str().unwrap().contains("arithmetic accuracy")));
    }

    #[test]
    fn policy_creation_merges_partial_params_and_rejects_unknown_keys() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("ws"));
        workspace.create_dirs().unwrap();
        let mut current = session();
        workspace.save_session(&current).unwrap();

        let created = create_or_update_policy(
            &workspace,
            &mut current,
            &ForgePolicyInput {
                id: None,
                name: Some("strict-panel".into()),
                description: Some("requires a full panel".into()),
                params: Some(json!({"ocr": {"min_votes": 9}})),
                parent: None,
            },
        )
        .unwrap();
        assert_eq!(created.id, "policy-0001");
        assert_eq!(created.status, "candidate");
        assert_eq!(created.params.ocr.min_votes, 9);
        assert_eq!(created.params.ocr.min_share, 0.85);
        assert!(created.params.math.require_correct);
        assert_eq!(created.parent.as_deref(), Some(DEFAULT_POLICY_ID));

        let updated = create_or_update_policy(
            &workspace,
            &mut current,
            &ForgePolicyInput {
                id: Some("policy-0001".into()),
                name: None,
                description: None,
                params: Some(json!({"timing": {"poll_ms": 100}})),
                parent: None,
            },
        )
        .unwrap();
        assert_eq!(updated.params.timing.poll_ms, 100);
        assert_eq!(updated.params.ocr.min_votes, 9);

        let error = create_or_update_policy(
            &workspace,
            &mut current,
            &ForgePolicyInput {
                id: None,
                name: None,
                description: None,
                params: Some(json!({"ocr": {"min_votes": 9, "telepathy": true}})),
                parent: None,
            },
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("unknown field")
                || error.to_string().contains("unknown policy parameter"),
            "{error}"
        );

        let error = create_or_update_policy(
            &workspace,
            &mut current,
            &ForgePolicyInput {
                id: None,
                name: None,
                description: None,
                params: Some(json!({"warp_speed": 9})),
                parent: None,
            },
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("unknown policy parameter"),
            "{error}"
        );

        let store = PolicyStore::load(&workspace.policies_path()).unwrap();
        assert_eq!(store.policies.len(), 2);
        assert_eq!(current.policies, 2);
    }

    #[test]
    fn evaluation_writes_replay_json_and_marks_clean_policies_canary() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = ForgeWorkspace::open(dir.path().join("ws"));
        workspace.create_dirs().unwrap();
        let mut current = session();
        workspace.save_session(&current).unwrap();
        for index in 0..6 {
            let record = sample(
                &format!("sample-{:04}", index + 1),
                "solved",
                Some(10),
                Some(0.95),
                Some(true),
                "visual-0001",
            );
            workspace
                .append_jsonl(&workspace.samples_path(), &record)
                .unwrap();
        }
        let replay = evaluate_policies(&workspace, &mut current).unwrap();
        assert_eq!(replay["baseline"], DEFAULT_POLICY_ID);
        let policy = &replay["policies"][0];
        assert_eq!(policy["status"], "canary");
        assert_eq!(policy["offline_gate"]["passed"], true);
        assert!(workspace.replay_path().is_file());
        let stored = PolicyStore::load(&workspace.policies_path()).unwrap();
        assert_eq!(stored.find(DEFAULT_POLICY_ID).unwrap().status, "canary");
        assert_eq!(stored.promoted, None);
    }
}
