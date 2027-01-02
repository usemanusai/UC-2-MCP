//! Reinforcement-learning primitives for the forge knowledge base.
//!
//! Every number the forge learns is computed from a real observation with a
//! deterministic rule:
//!
//! * **Outcome** — what really happened on the target (`solved`, `rejected`,
//!   `wrong_answer`, `risk_block`, `expired`, `no_reading`, `infra_error`,
//!   `credential_rejection`, `false_success`).
//! * **Verdict class** — what the page's verdict code or message says, mapped
//!   onto the same outcome vocabulary (`T001` pass, `F015` wrong position,
//!   `F001`/`F024` risk block, and the keyword families for widgets that do not
//!   publish codes).
//! * **Arithmetic check** — the prompt's arithmetic expression is evaluated
//!   with `uc_captcha::puzzle::evaluate_arithmetic` and compared with the
//!   recorded answer and expected answer.
//! * **Reward** — the bounded scalar from the RL skill's reward definition:
//!   verified solve `+1.0`, rejected/wrong `-0.5`, risk block `-1.0`,
//!   expired/no-reading `-0.25`, infra error `-0.1`, false success `-1.0`,
//!   with bounded latency and retry penalties and a penalty for an arithmetic
//!   or verdict contradiction. Credential rejections are an identity outcome
//!   and are excluded from the solver reward.
//! * **Statistics** — mean, percentiles and the Wilson score lower bound so a
//!   candidate is never promoted on a single lucky attempt.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use uc_captcha::ocr::normalize_captcha_text;
use uc_captcha::puzzle::{evaluate_arithmetic, extract_arithmetic_expression};

/// What really happened on one recorded attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForgeOutcome {
    /// The challenge cleared and the success signal was proven.
    Solved,
    /// The answer was submitted and the page rejected it.
    Rejected,
    /// The verdict named a wrong answer or wrong position.
    WrongAnswer,
    /// The page reported a risk block or automation detection.
    RiskBlock,
    /// The challenge instance expired or timed out.
    Expired,
    /// No OCR or vision reading was produced.
    NoReading,
    /// A network, server or infrastructure failure interrupted the attempt.
    InfraError,
    /// The login credentials were rejected; excluded from solver reward.
    CredentialRejection,
    /// Success was claimed without a real success signal; invalid for training.
    FalseSuccess,
}

impl ForgeOutcome {
    /// Parse the caller's outcome token, accepting the common aliases.
    pub fn parse(raw: &str) -> Option<Self> {
        let key = raw.trim().to_ascii_lowercase().replace([' ', '-'], "_");
        match key.as_str() {
            "solved" | "verified" | "success" | "cleared" | "passed" => Some(ForgeOutcome::Solved),
            "rejected" => Some(ForgeOutcome::Rejected),
            "wrong_answer" | "wrong" | "incorrect" | "mismatch" => Some(ForgeOutcome::WrongAnswer),
            "risk_block" | "risk" | "blocked" | "automation_block" => Some(ForgeOutcome::RiskBlock),
            "expired" | "timeout" | "timed_out" | "stale" => Some(ForgeOutcome::Expired),
            "no_reading" | "unreadable" | "empty" | "no_text" => Some(ForgeOutcome::NoReading),
            "infra_error" | "infra" | "error" | "network_error" | "server_error" => {
                Some(ForgeOutcome::InfraError)
            }
            "credential_rejection" | "credential_rejected" | "bad_credentials" => {
                Some(ForgeOutcome::CredentialRejection)
            }
            "false_success" | "fake_success" => Some(ForgeOutcome::FalseSuccess),
            _ => None,
        }
    }

    /// Stable token.
    pub fn as_str(self) -> &'static str {
        match self {
            ForgeOutcome::Solved => "solved",
            ForgeOutcome::Rejected => "rejected",
            ForgeOutcome::WrongAnswer => "wrong_answer",
            ForgeOutcome::RiskBlock => "risk_block",
            ForgeOutcome::Expired => "expired",
            ForgeOutcome::NoReading => "no_reading",
            ForgeOutcome::InfraError => "infra_error",
            ForgeOutcome::CredentialRejection => "credential_rejection",
            ForgeOutcome::FalseSuccess => "false_success",
        }
    }

    /// Every outcome token, in documentation order.
    pub fn all() -> &'static [ForgeOutcome] {
        &[
            ForgeOutcome::Solved,
            ForgeOutcome::Rejected,
            ForgeOutcome::WrongAnswer,
            ForgeOutcome::RiskBlock,
            ForgeOutcome::Expired,
            ForgeOutcome::NoReading,
            ForgeOutcome::InfraError,
            ForgeOutcome::CredentialRejection,
            ForgeOutcome::FalseSuccess,
        ]
    }

    /// Whether the attempt cleared the challenge.
    pub fn solved(self) -> bool {
        matches!(self, ForgeOutcome::Solved)
    }

    /// Whether the outcome is excluded from the solver reward.
    pub fn excluded_from_reward(self) -> bool {
        matches!(self, ForgeOutcome::CredentialRejection)
    }

    /// Whether the sample is invalid for success-policy training.
    pub fn invalid_for_training(self) -> bool {
        matches!(
            self,
            ForgeOutcome::CredentialRejection | ForgeOutcome::FalseSuccess
        )
    }
}

/// What a verdict code or message says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerdictClass {
    /// The verdict reports a pass.
    Success,
    /// The verdict reports a wrong answer or position.
    WrongAnswer,
    /// The verdict reports a risk block or automation detection.
    RiskBlock,
    /// The verdict reports an expired or timed-out instance.
    Expired,
    /// The verdict reports no reading.
    NoReading,
    /// The verdict reports an infrastructure failure.
    InfraError,
    /// The verdict carries no known signal.
    Unknown,
}

impl VerdictClass {
    /// Stable token.
    pub fn as_str(self) -> &'static str {
        match self {
            VerdictClass::Success => "success",
            VerdictClass::WrongAnswer => "wrong_answer",
            VerdictClass::RiskBlock => "risk_block",
            VerdictClass::Expired => "expired",
            VerdictClass::NoReading => "no_reading",
            VerdictClass::InfraError => "infra_error",
            VerdictClass::Unknown => "unknown",
        }
    }

    /// Parse a stored token back into the enum.
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "success" => VerdictClass::Success,
            "wrong_answer" => VerdictClass::WrongAnswer,
            "risk_block" => VerdictClass::RiskBlock,
            "expired" => VerdictClass::Expired,
            "no_reading" => VerdictClass::NoReading,
            "infra_error" => VerdictClass::InfraError,
            _ => VerdictClass::Unknown,
        }
    }
}

/// Risk-block codes the catalogue's slider/verify vocabulary publishes.
const RISK_CODES: [&str; 2] = ["f001", "f024"];
/// Wrong-answer codes.
const WRONG_CODES: [&str; 1] = ["f015"];
/// Success codes.
const SUCCESS_CODES: [&str; 1] = ["t001"];

/// Classify one verdict code or message.
///
/// Exact codes win first (`T001` pass, `F015` wrong position, `F001`/`F024`
/// risk block), then the keyword families for widgets that publish prose
/// instead of codes. Risk, wrong, expiry, no-reading and infrastructure
/// keywords are tested before success so "not accepted" never reads as a pass.
pub fn classify_verdict(verdict: &str) -> VerdictClass {
    let text = verdict.trim().to_ascii_lowercase();
    if text.is_empty() {
        return VerdictClass::Unknown;
    }
    let compact: String = text
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect();
    if SUCCESS_CODES.contains(&compact.as_str()) {
        return VerdictClass::Success;
    }
    if WRONG_CODES.contains(&compact.as_str()) {
        return VerdictClass::WrongAnswer;
    }
    if RISK_CODES.contains(&compact.as_str()) {
        return VerdictClass::RiskBlock;
    }
    let contains_any = |needles: &[&str]| needles.iter().any(|needle| text.contains(needle));
    if contains_any(&[
        "f001",
        "f024",
        "risk",
        "blocked",
        "automation detected",
        "automated input",
        "denied",
        "forbidden",
        "banned",
        "captcha failed",
        "challenge failed",
    ]) {
        return VerdictClass::RiskBlock;
    }
    if contains_any(&[
        "f015",
        "wrong",
        "incorrect",
        "rejected",
        "invalid answer",
        "not accepted",
        "unsuccessful",
        "mismatch",
        "try again",
        "not correct",
    ]) {
        return VerdictClass::WrongAnswer;
    }
    if contains_any(&["expired", "timeout", "timed out", "stale", "too late"]) {
        return VerdictClass::Expired;
    }
    if contains_any(&[
        "no reading",
        "unreadable",
        "empty",
        "not recognized",
        "no text",
        "no answer",
    ]) {
        return VerdictClass::NoReading;
    }
    if contains_any(&[
        "infra",
        "network",
        "connection",
        "server error",
        "unavailable",
        "http error",
        "5xx",
    ]) {
        return VerdictClass::InfraError;
    }
    if contains_any(&[
        "t001", "verified", "success", "solved", "cleared", "passed", "accepted",
    ]) {
        return VerdictClass::Success;
    }
    VerdictClass::Unknown
}

/// The deterministic arithmetic check recorded on a sample.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MathCheck {
    /// The arithmetic expression that was evaluated, when one was found.
    pub expression: Option<String>,
    /// What the existing evaluator computed for the expression.
    pub computed: Option<i64>,
    /// The expected numeric answer, when it parsed as an integer.
    pub expected: Option<i64>,
    /// The answer the solver produced.
    pub answer: Option<String>,
    /// Whether the answer is mathematically correct; `None` when nothing could
    /// be checked.
    pub correct: Option<bool>,
    /// Why the check reached its verdict.
    pub reason: String,
}

impl MathCheck {
    /// JSON form.
    pub fn to_json(&self) -> Value {
        json!({
            "expression": self.expression,
            "computed": self.computed,
            "expected": self.expected,
            "answer": self.answer,
            "correct": self.correct,
            "reason": self.reason,
        })
    }
}

fn normalize_answer_text(value: &str) -> String {
    normalize_captcha_text(value).to_ascii_lowercase()
}

/// Verify the arithmetic (or plain text) answer of one sample.
///
/// The expression comes from the explicit `math_expression` or is pulled out
/// of the challenge prompt by `uc_captcha::puzzle::extract_arithmetic_expression`
/// and evaluated with `uc_captcha::puzzle::evaluate_arithmetic`; the result is
/// compared with the recorded answer and the expected answer.
pub fn check_math(
    prompt: Option<&str>,
    expression: Option<&str>,
    answer: Option<&str>,
    expected_answer: Option<&str>,
) -> MathCheck {
    let expression = expression
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| prompt.and_then(extract_arithmetic_expression));
    let computed = expression.as_deref().and_then(evaluate_arithmetic);
    let answer = answer
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let expected_raw = expected_answer
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let parse_int = |value: &str| value.trim().parse::<i64>().ok();
    let expected = expected_raw.as_deref().and_then(parse_int);
    let mut correct = None;
    let mut reason: String;

    match (&expected_raw, &answer) {
        (Some(expected_text), Some(answer_text)) => {
            let ok = match (parse_int(answer_text), parse_int(expected_text)) {
                (Some(given), Some(wanted)) => given == wanted,
                _ => normalize_answer_text(answer_text) == normalize_answer_text(expected_text),
            };
            correct = Some(ok);
            reason = format!(
                "answer {answer_text:?} {} expected {expected_text:?}",
                if ok { "matches" } else { "differs from" }
            );
            if let (Some(value), Some(wanted)) = (computed, parse_int(expected_text)) {
                if value != wanted {
                    correct = Some(false);
                    reason = format!("{reason}; the expression evaluates to {value}, not {wanted}");
                }
            }
        }
        (Some(expected_text), None) => {
            if let (Some(value), Some(wanted)) = (computed, parse_int(expected_text)) {
                let ok = value == wanted;
                correct = Some(ok);
                reason = format!(
                    "expression evaluates to {value}; expected {wanted} ({})",
                    if ok { "consistent" } else { "inconsistent" }
                );
            } else {
                reason = "expected answer recorded but no answer to compare".to_string();
            }
        }
        (None, Some(answer_text)) => {
            if let Some(value) = computed {
                let ok = match parse_int(answer_text) {
                    Some(given) => given == value,
                    None => normalize_answer_text(answer_text) == value.to_string(),
                };
                correct = Some(ok);
                reason = format!(
                    "expression evaluates to {value}; answer {answer_text:?} {}",
                    if ok { "matches" } else { "differs" }
                );
            } else if expression.is_some() {
                reason = "expression could not be evaluated".to_string();
            } else {
                reason = "no arithmetic expression found in the prompt".to_string();
            }
        }
        (None, None) => {
            if expression.is_some() {
                reason = "arithmetic expression found but no answer recorded".to_string();
            } else {
                reason = "no arithmetic expression or expected answer recorded".to_string();
            }
        }
    }

    MathCheck {
        expression,
        computed,
        expected,
        answer,
        correct,
        reason,
    }
}

/// The bounded reward and its components for one sample.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RewardBreakdown {
    /// Final reward, or `None` when the outcome is excluded from solver reward.
    pub reward: Option<f64>,
    /// Base reward for the outcome class.
    pub base: f64,
    /// Latency penalty (solved samples only).
    pub latency_penalty: f64,
    /// Retry penalty (solved samples only).
    pub retry_penalty: f64,
    /// Penalty for a solved sample whose arithmetic check failed.
    pub math_penalty: f64,
    /// Penalty for a solved sample whose verdict is a block or wrong answer.
    pub contradiction_penalty: f64,
    /// Whether the outcome is excluded from solver reward.
    pub excluded: bool,
    /// Why it is excluded.
    pub excluded_reason: Option<String>,
    /// The formula, recorded on every sample so the rule is inspectable.
    pub formula: String,
}

/// The reward formula recorded on every sample.
pub const REWARD_FORMULA: &str = "reward = base - latency_penalty - retry_penalty - math_penalty - contradiction_penalty (clamped to [-1, 1]); base: solved=+1.0, rejected/wrong_answer=-0.5, risk_block=-1.0, expired/no_reading=-0.25, infra_error=-0.1, false_success=-1.0; latency_penalty = min(0.2, solve_ms / 60000 * 0.2) on solved samples; retry_penalty = min(0.1, retries * 0.05) on solved samples; math_penalty = 0.5 when solved with a failed arithmetic check; contradiction_penalty = 0.5 when solved but the verdict class is risk_block or wrong_answer; credential_rejection is excluded from solver reward";

/// Compute the deterministic reward for one sample.
pub fn compute_reward(
    outcome: ForgeOutcome,
    verdict_class: VerdictClass,
    math_correct: Option<bool>,
    solve_ms: Option<u64>,
    retries: u32,
) -> RewardBreakdown {
    if outcome.excluded_from_reward() {
        return RewardBreakdown {
            reward: None,
            base: 0.0,
            latency_penalty: 0.0,
            retry_penalty: 0.0,
            math_penalty: 0.0,
            contradiction_penalty: 0.0,
            excluded: true,
            excluded_reason: Some(
                "credential rejection is an identity outcome, excluded from solver reward"
                    .to_string(),
            ),
            formula: REWARD_FORMULA.to_string(),
        };
    }
    let base = match outcome {
        ForgeOutcome::Solved => 1.0,
        ForgeOutcome::Rejected | ForgeOutcome::WrongAnswer => -0.5,
        ForgeOutcome::RiskBlock => -1.0,
        ForgeOutcome::Expired | ForgeOutcome::NoReading => -0.25,
        ForgeOutcome::InfraError => -0.1,
        ForgeOutcome::FalseSuccess => -1.0,
        ForgeOutcome::CredentialRejection => unreachable!("excluded above"),
    };
    let solved = outcome.solved();
    let latency_penalty = if solved {
        ((solve_ms.unwrap_or(0) as f64) / 60_000.0 * 0.2).min(0.2)
    } else {
        0.0
    };
    let retry_penalty = if solved {
        (retries as f64 * 0.05).min(0.1)
    } else {
        0.0
    };
    let math_penalty = if solved && math_correct == Some(false) {
        0.5
    } else {
        0.0
    };
    let contradiction_penalty = if solved
        && matches!(
            verdict_class,
            VerdictClass::RiskBlock | VerdictClass::WrongAnswer
        ) {
        0.5
    } else {
        0.0
    };
    let reward = (base - latency_penalty - retry_penalty - math_penalty - contradiction_penalty)
        .clamp(-1.0, 1.0);
    RewardBreakdown {
        reward: Some(round4(reward)),
        base,
        latency_penalty: round4(latency_penalty),
        retry_penalty: round4(retry_penalty),
        math_penalty,
        contradiction_penalty,
        excluded: false,
        excluded_reason: None,
        formula: REWARD_FORMULA.to_string(),
    }
}

impl RewardBreakdown {
    /// JSON form.
    pub fn to_json(&self) -> Value {
        json!({
            "reward": self.reward,
            "base": self.base,
            "latency_penalty": self.latency_penalty,
            "retry_penalty": self.retry_penalty,
            "math_penalty": self.math_penalty,
            "contradiction_penalty": self.contradiction_penalty,
            "excluded": self.excluded,
            "excluded_reason": self.excluded_reason,
            "formula": self.formula,
        })
    }
}

/// Arithmetic mean of a non-empty slice.
pub fn mean(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    Some(values.iter().sum::<f64>() / values.len() as f64)
}

/// Nearest-rank percentile (`p` in `0.0..=1.0`) of an unsorted slice.
pub fn percentile(values: &[f64], p: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|left, right| left.total_cmp(right));
    let rank = ((p.clamp(0.0, 1.0) * (sorted.len() - 1) as f64).round()) as usize;
    sorted.get(rank).copied()
}

/// Wilson score lower bound of a binomial proportion at confidence `z`
/// (1.96 for 95%).
pub fn wilson_lower(successes: u64, total: u64, z: f64) -> Option<f64> {
    if total == 0 {
        return None;
    }
    let n = total as f64;
    let p = successes as f64 / n;
    let z2 = z * z;
    let denominator = 1.0 + z2 / n;
    let centre = p + z2 / (2.0 * n);
    let margin = z * ((p * (1.0 - p) / n) + z2 / (4.0 * n * n)).sqrt();
    Some(((centre - margin) / denominator).clamp(0.0, 1.0))
}

/// Round to four decimals for stable JSON.
pub fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcome_tokens_parse_with_aliases_and_reject_unknown() {
        assert_eq!(ForgeOutcome::parse("solved"), Some(ForgeOutcome::Solved));
        assert_eq!(ForgeOutcome::parse("verified"), Some(ForgeOutcome::Solved));
        assert_eq!(
            ForgeOutcome::parse("wrong-answer"),
            Some(ForgeOutcome::WrongAnswer)
        );
        assert_eq!(
            ForgeOutcome::parse("credential_rejection"),
            Some(ForgeOutcome::CredentialRejection)
        );
        assert_eq!(ForgeOutcome::parse("not a real outcome"), None);
        assert_eq!(ForgeOutcome::all().len(), 9);
        assert!(ForgeOutcome::FalseSuccess.invalid_for_training());
        assert!(ForgeOutcome::CredentialRejection.excluded_from_reward());
    }

    #[test]
    fn verdict_codes_and_keywords_classify_deterministically() {
        assert_eq!(classify_verdict("T001"), VerdictClass::Success);
        assert_eq!(classify_verdict("code T001 pass"), VerdictClass::Success);
        assert_eq!(classify_verdict("F015"), VerdictClass::WrongAnswer);
        assert_eq!(
            classify_verdict("f015 wrong position"),
            VerdictClass::WrongAnswer
        );
        assert_eq!(classify_verdict("F001"), VerdictClass::RiskBlock);
        assert_eq!(
            classify_verdict("F024 automated input detected"),
            VerdictClass::RiskBlock
        );
        assert_eq!(classify_verdict("widget verified"), VerdictClass::Success);
        assert_eq!(
            classify_verdict("answer rejected"),
            VerdictClass::WrongAnswer
        );
        assert_eq!(classify_verdict("not accepted"), VerdictClass::WrongAnswer);
        assert_eq!(classify_verdict("challenge expired"), VerdictClass::Expired);
        assert_eq!(classify_verdict("no reading"), VerdictClass::NoReading);
        assert_eq!(
            classify_verdict("network error 502"),
            VerdictClass::InfraError
        );
        assert_eq!(classify_verdict(""), VerdictClass::Unknown);
        assert_eq!(classify_verdict("something else"), VerdictClass::Unknown);
        assert_eq!(
            VerdictClass::parse(classify_verdict("T001").as_str()),
            VerdictClass::Success
        );
    }

    #[test]
    fn arithmetic_checks_use_the_existing_evaluator() {
        let check = check_math(Some("What is 7 + 5?"), None, Some("12"), None);
        assert_eq!(check.expression.as_deref(), Some("7 + 5"));
        assert_eq!(check.computed, Some(12));
        assert_eq!(check.correct, Some(true));

        let wrong = check_math(Some("8 x 3 = ?"), None, Some("25"), None);
        assert_eq!(wrong.computed, Some(24));
        assert_eq!(wrong.correct, Some(false));

        let expected = check_math(None, Some("9 - 4"), Some("5"), Some("5"));
        assert_eq!(expected.correct, Some(true));
        assert_eq!(expected.expected, Some(5));

        let contradiction = check_math(None, Some("2 + 2"), Some("4"), Some("5"));
        assert_eq!(contradiction.correct, Some(false));

        let text = check_math(None, None, Some("K7XQ2"), Some("k7xq2"));
        assert_eq!(text.correct, Some(true));

        let unchecked = check_math(None, None, None, None);
        assert_eq!(unchecked.correct, None);
    }

    #[test]
    fn rewards_follow_the_documented_formula() {
        let solved = compute_reward(
            ForgeOutcome::Solved,
            VerdictClass::Success,
            None,
            Some(0),
            0,
        );
        assert_eq!(solved.reward, Some(1.0));

        let slow = compute_reward(
            ForgeOutcome::Solved,
            VerdictClass::Success,
            None,
            Some(120_000),
            3,
        );
        assert_eq!(slow.latency_penalty, 0.2);
        assert_eq!(slow.retry_penalty, 0.1);
        assert_eq!(slow.reward, Some(0.7));

        let wrong_math = compute_reward(
            ForgeOutcome::Solved,
            VerdictClass::Success,
            Some(false),
            Some(0),
            0,
        );
        assert_eq!(wrong_math.math_penalty, 0.5);
        assert_eq!(wrong_math.reward, Some(0.5));

        let contradiction = compute_reward(
            ForgeOutcome::Solved,
            VerdictClass::RiskBlock,
            None,
            Some(0),
            0,
        );
        assert_eq!(contradiction.contradiction_penalty, 0.5);
        assert_eq!(contradiction.reward, Some(0.5));

        assert_eq!(
            compute_reward(
                ForgeOutcome::WrongAnswer,
                VerdictClass::WrongAnswer,
                None,
                None,
                0
            )
            .reward,
            Some(-0.5)
        );
        assert_eq!(
            compute_reward(
                ForgeOutcome::RiskBlock,
                VerdictClass::RiskBlock,
                None,
                None,
                0
            )
            .reward,
            Some(-1.0)
        );
        assert_eq!(
            compute_reward(
                ForgeOutcome::NoReading,
                VerdictClass::NoReading,
                None,
                None,
                0
            )
            .reward,
            Some(-0.25)
        );
        assert_eq!(
            compute_reward(
                ForgeOutcome::InfraError,
                VerdictClass::InfraError,
                None,
                None,
                0
            )
            .reward,
            Some(-0.1)
        );
        assert_eq!(
            compute_reward(
                ForgeOutcome::FalseSuccess,
                VerdictClass::Success,
                None,
                None,
                0
            )
            .reward,
            Some(-1.0)
        );
        let excluded = compute_reward(
            ForgeOutcome::CredentialRejection,
            VerdictClass::WrongAnswer,
            None,
            None,
            0,
        );
        assert_eq!(excluded.reward, None);
        assert!(excluded.excluded);
    }

    #[test]
    fn statistics_are_deterministic() {
        assert_eq!(mean(&[1.0, 2.0, 6.0]), Some(3.0));
        assert_eq!(mean(&[]), None);
        assert_eq!(percentile(&[10.0, 40.0, 20.0, 30.0], 0.5), Some(30.0));
        assert_eq!(percentile(&[10.0, 40.0, 20.0, 30.0], 0.9), Some(40.0));
        let lower = wilson_lower(8, 10, 1.96).unwrap();
        assert!(lower > 0.4 && lower < 0.8, "{lower}");
        assert_eq!(wilson_lower(0, 0, 1.96), None);
        assert!(wilson_lower(10, 10, 1.96).unwrap() > 0.6);
    }
}
