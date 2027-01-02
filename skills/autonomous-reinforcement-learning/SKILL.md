---
name: autonomous-reinforcement-learning
description: "Use this skill whenever captured web navigation, exploration, challenge, and REA data should be exported into a learning corpus and used to autonomously learn, evaluate, and adapt solver selection, challenge parameters, interaction timing, stealth, retry, and egress policies for new or existing CAPTCHAs. Requires real captured data, deterministic mathematical evaluation, replay, live canary, promotion, rollback, and provenance For a general capture-to-corpus learning loop without explicit reinforcement-learning policy evaluation, use autonomous-capture-learning-loop."
metadata:
  mcps: uc
---

# Autonomous reinforcement learning from captures

Use real captured navigation/exploration/challenge data to improve challenge
handling and route policies autonomously. The skill is a governed learning
loop, not an uncontrolled self-modifying script:

corpus -> validation/redaction -> feature extraction -> reward and metric
definition -> policy candidates -> offline replay evaluation -> live canary ->
promotion or rollback -> continuous capture.

Every adjustment must be traceable to real samples, evaluated mathematically
and logically, tested on a real target, and reversible. Never use fake data,
mocks, simulated outcomes, dummy values, placeholders, or simplified logic.

## Full-execution contract

- Execute every phase and sub-phase; do not stop at a design or partial loop.
- Train/evaluate only on real captured samples and real live canary results.
  If there are not enough real samples for a decision, collect more real
  captures or report the exact data gap; never fabricate samples or metrics.
- When implementing the learning engine, replay harness, policy store, or
  evaluator, write complete production code. Prefer Rust for the engine, CLI,
  state store, and evaluation harness. Research dependencies through Context7
  and live web search before implementation. Use custom free ports after
  checking availability; never use common default ports.
- Keep policies versioned, deterministic where required, inspectable, and
  reversible. Never allow unbounded self-modification of production solvers.
- Redact secrets before any sample enters the corpus or a model/evaluator.
- Update project documentation for every schema, policy field, flag, metric,
  and behavior change.

## Inputs

| Input | Source |
| :--- | :--- |
| Capture corpus | `autonomous-rea-full-capture` bundle: raw evidence, login-form/live selectors, anti-bot verdicts, HTML/innerHTML/outerHTML snapshots, text/forms/meta/links/scripts/frames/storage/cookie names/DOM summary/resource hosts/post-login verdict, HAR, API/OpenAPI, screenshots, accessibility trees, telemetry, navigation graph. |
| Challenge outcomes | `mcp_uc_resolve_challenge` results: paths, solver, verdict/codes, hints, slider geometry/drags/traces, success signals. |
| Route outcomes | Reports from route synthesis/self-healing/scheduler: success, failure class, attempts, durations, credential rejections. |
| Solver catalogue | `mcp_uc_list_solvers`: capabilities, versions, host scopes, priority, secret requirements. |
| Policy constraints | Allowed changes, attempt caps, cooldown rules, canary budget, statistical thresholds, rollback rules. |
| Target access | Authorized test target/account for live canary. |

## UC-2-MCP tool map

| Tool | Learning-loop role |
| :--- | :--- |
| `mcp_uc_capture_page_evidence` | Collect complete REA bridge evidence for corpus samples and canary verification; set `include_snapshot: true`, `include_html: true`, `include_text: true`, `include_har: true`, `include_api: true`, and `include_openapi: true`. |
| `mcp_uc_capture_network` | Capture redacted HAR 1.2 and API/OpenAPI/GraphQL/WebSocket/SSE artifacts for corpus samples and canary verification. |
| `mcp_uc_screenshot` | Visual samples and canary proof. |
| `mcp_uc_export_telemetry` | Tool-call/solver statistics for features, reward, and evaluation. |
| `mcp_uc_resolve_challenge` | Collect challenge outcomes and test candidate solver policies live. |
| `mcp_uc_list_solvers` | Resolve solver capabilities/versions/priority and verify candidate availability. |
| `mcp_uc_autonomous_captcha_extension_forge` | In-forge learning loop for a discovered CAPTCHA family: `action: "sample"` records real observations into `knowledge/samples.jsonl` (outcome, verdict class, timing, arithmetic check, reward, visual-signature cluster, linked OCR reading), `action: "evaluate"` replays policy candidates over the real samples and writes `knowledge/replay.json`, `action: "trial"` records live canary trials and promotes a policy only when its offline gate passed and its trials are proven (~8/10). |
| `mcp_uc_browser_launch` | Launch isolated replay/canary sessions with candidate configuration. |
| `mcp_uc_browser_stealth` | Test stealth timing/exclusion policies. |
| `mcp_uc_configure_proxy` | Test egress/rotation policies and record binding. |
| `mcp_uc_navigate` | Replay flows and reach challenge/objective states. |
| `mcp_uc_interact_human` | Replay interaction paths/timings and collect traces. |
| `mcp_uc_seed_session` | Prepare isolated profiles for replay/canary. |
| `mcp_uc_list_sessions` | Verify session identity and detect leaks. |
| `mcp_uc_browser_close` | Close replay/canary sessions and clean profiles. |

## Data model and corpus contract

Every sample must carry real provenance and complete fields. Store missing
fields explicitly as unavailable with the proving tool output; never fill them
with fabricated values.

| Field group | Required fields |
| :--- | :--- |
| Identity | sample id, capture id, target, URL, route version, timestamp, session/profile reference, egress reference, solver versions. |
| Challenge | family, widget signatures, DOM/iframe evidence, visual evidence reference, attempt sequence, solver path, settings, verdict/codes, hint, success signal, failure class. |
| Interaction | action sequence, selector tiers/frame paths, coordinates, pointer path profile, typing profile, scroll profile, waits, durations. |
| State | page evidence reference, login-form/live selector maps, anti-bot verdict, `html`/`innerHTML`/`outerHTML` references, text/forms/meta/links/scripts/frames/storage/cookie names/DOM summary/resource hosts/post-login references, HAR reference, API/OpenAPI reference, accessibility reference, screenshot references, post-challenge state, post-login/objective state. |
| Telemetry | tool-call sequence, latencies, retries, errors, solver statistics. |
| Labels | outcome, failure class, credential-rejection flag, risk-block flag, objective result, data-quality flags. |
| Redaction | redaction policy version and redacted field paths/categories; no secret values. |

Corpus validation must reject samples with missing provenance, unredacted
secrets, contradictory labels, or outcomes not backed by tool evidence.

## Feature extraction

Extract deterministic, inspectable features from real samples:

- challenge family and variant signature (widget structure, DOM markers,
  iframe/frame path, verdict-code vocabulary, token fields), plus
  `challenge_stage`, stage-misclassification rate, solver submit ownership,
  and OCR no-reading/rejection/reload outcomes;
- visual/geometry features (widget bounds, target geometry, image dimensions,
  drag residual/piece tracking, verify code history);
- selector stability across captures and selector tiers, strict
  explicit-selector fallback rate, and fallback-selector mismatch rate;
- timing distributions (navigation, selector wait, challenge solve, verify,
  redirect, per-tool latency);
- interaction profile (pointer path type, WPM, pause lengths, scroll steps);
- solver-path performance by family, host, extension version, and settings;
- stealth/egress context (fingerprint patch timing, headless mode, egress
  class/binding, ASN/risk observations, `blocked_page` signal rate);
- post-login verification quality (signal count, official-domain redirect
  mismatches, localized `failure_text` matches, marketing-homepage false
  positives);
- failure signatures (timeouts, rejected verdicts, risk codes, credential
  rejections, unsupported families).

Credential rejections are not challenge-strategy failures. Label them
separately and exclude them from solver reward; they must not reward identity
rotation or route weakening.

## Reward and metrics

Define reward per real attempt from observable outcomes, with deterministic
tie-breaking:

- success signal proven by tool output: positive reward;
- verified solve with correct token/verdict: full success reward;
- failure/rejection/risk/infra error: negative penalty proportional to
  failure class severity;
- latency and retry count: bounded penalty;
- risk-block or identity/egress violation: strong penalty;
- credential rejection: separate outcome class, excluded from challenge policy
  reward;
- false success (marketing homepage, unresolved challenge, blocked page, or
  wrong-domain redirect labeled as login success): strong penalty and invalid
  sample for success-policy training;
- unsupported/fabricated data: invalid sample, excluded from training.

Track at minimum: success rate, verified solve rate, mean/percentile latency,
retry count, risk-block rate, credential-rejection classification accuracy,
challenge-stage accuracy, OCR retry success rate, false-success rate,
regression rate, and sample coverage. Use confidence intervals or lower
confidence bounds for comparisons; do not promote a candidate on a single
lucky attempt or tiny sample.

## Policy space

Represent a policy as a versioned, inspectable configuration document covering
only dimensions supported by real evidence:

- solver selection order and per-family eligibility;
- challenge-stage routing (page challenge vs inline form CAPTCHA vs
  post-submit challenge), solver submit-ownership handling, and OCR
  reload/`retry_text` policy;
- solver settings (priority, attempts, timeouts, refresh policy, drag mode or
  extension storage values);
- strict explicit-selector policy, ordered pre-step candidate lists, and
  multi-signal success/failure-marker predicates;
- stealth timing and host exclusions;
- pointer/typing/scroll timing profiles;
- challenge retry/refresh/cooldown rules;
- egress class/binding and identity rotation policy within allowed bounds;
- route wait/timeout parameters.

Policies must be deterministic given the same observed context unless an
explicit bounded exploration policy is configured with a seed, budget, and
audit trail. No unbounded randomization and no silent production edits.

## Learning loop

### Phase 1 - Corpus assembly and validation

1. Ingest capture bundles and route/challenge outcomes from real runs.
2. Verify provenance, redaction, label consistency, and completeness.
3. Deduplicate samples by real source identity and attempt context.
4. Partition into training/evaluation sets without leaking the same attempt
   across sets. Record split policy and sample counts.

### Phase 2 - Feature and baseline computation

1. Extract features from the validated corpus.
2. Compute baseline policy metrics on the evaluation set and recent live runs.
3. Record baseline version, sample counts, confidence intervals, and failure
   distribution.

### Phase 3 - Candidate generation

1. Generate bounded candidate policies from observed failure clusters and
   per-family/per-host performance differences.
2. For each candidate, record the affected policy dimensions, expected metric
   movement, supporting sample ids, risk assessment, and rollback target.
3. Prefer the smallest change that addresses the observed gap. Do not combine
   unrelated changes in one candidate.

### Phase 4 - Offline replay evaluation

1. Replay candidates against real captured samples using the replay harness
   and deterministic evaluators; do not simulate outcomes.
2. Compare baseline vs candidate on success/verified rate, latency, retries,
   risk blocks, credential-rejection classification, and regression checks.
3. Apply statistical and logical gates: minimum real sample count, confidence
   bound improvement, no tracked-metric regression beyond configured tolerance,
   no overfitting to one host/family, no unresolved redaction/data-quality
   issues.
4. Quarantine inconclusive or failing candidates with their metrics; do not
   promote them.

### Phase 5 - Live canary

1. Prepare an isolated profile/egress through `mcp_uc_seed_session`,
   `mcp_uc_configure_proxy`, `mcp_uc_browser_launch`, `mcp_uc_list_sessions`.
2. Replay the affected route/challenge against the real authorized target with
   the candidate policy.
3. Collect `mcp_uc_resolve_challenge`, `mcp_uc_capture_page_evidence`,
   `mcp_uc_screenshot`, and `mcp_uc_export_telemetry` results.
4. Compare canary outcomes against the baseline under matched conditions.
5. If the canary fails or regresses, stop, roll back, and record the failed
   experiment with evidence.

### Phase 6 - Promotion, monitoring, and rollback

1. Promote only candidates that pass offline gates and live canary.
2. Write a new policy version with metrics, evidence references, approver
   context (autonomous decision record), and rollback pointer.
3. Update the route/solver configuration or solver registry as appropriate
   through the project's existing mechanism.
4. Monitor subsequent real runs; auto-rollback if success drops below baseline,
   risk blocks increase, credential rejections are misclassified, or
   unexpected failures appear.
5. Keep previous versions and rollback artifacts; never delete experiment
   history or failure evidence.

### Phase 7 - Continuous capture

1. Continue collecting real samples after promotion.
2. Re-evaluate policies when distribution shifts, new challenge families
   appear, solver versions change, or failure clusters grow.
3. Feed new challenge evidence to `autonomous-challenge-forge` and
   `autonomous-captcha-extension-forge` when no policy change can solve an
   unsupported family. In the extension forge the same loop runs in the
   workspace: `knowledge/samples.jsonl`, `knowledge/visuals.json` (dHash/aHash
   clusters over every screenshot), `knowledge/policies.json`,
   `knowledge/replay.json` and `trials.jsonl`, driven by the forge tool's
   `sample`, `evaluate` and `trial` actions.

## Failure taxonomy

| Condition | Required response |
| :--- | :--- |
| Insufficient real samples | Collect more real captures; do not fabricate data or promote. |
| Unredacted secret in corpus | Quarantine sample, fix redaction, re-ingest, report affected paths without values. |
| Contradictory labels or missing provenance | Reject sample; record data-quality failure. |
| Candidate overfits one host/family | Reject or narrow scope; collect broader real samples. |
| Offline pass, canary fail | Roll back; record failed candidate and evidence. |
| Regression after promotion | Auto-rollback to prior version; preserve experiment record. |
| Credential rejection mislabeled as challenge failure | Reclassify; exclude from solver reward; fix labeler. |
| Inline form CAPTCHA mislabeled as page challenge | Reclassify by `challenge_stage`; fix stage-routing features and labeler. |
| OCR unreadable/misread or solver did not submit | Label as OCR/submit-ownership outcome; do not reward credential rejection or fake success. |
| Marketing homepage or wrong-domain redirect labeled success | Mark false success; penalize, quarantine, and require multi-signal official-domain verification. |
| Unsupported new challenge family | Hand to challenge/extension forging; do not force a policy change. |
| Egress/risk block | Apply cooldown/rotation policy; do not reward aggressive retries. |

## Completion criteria

The learning cycle is complete only when:

- corpus validation and redaction are proven on real captured data;
- baseline and candidate metrics are computed with real sample counts and
  confidence bounds;
- candidate policies were evaluated offline and through a real live canary;
- promoted policy has a version, provenance, metrics, and rollback pointer;
- rejected candidates and failed canaries remain recorded with evidence;
- no fake data, mocks, placeholders, or simplified evaluation logic exist;
- documentation, configuration, and tests match the implemented loop.
