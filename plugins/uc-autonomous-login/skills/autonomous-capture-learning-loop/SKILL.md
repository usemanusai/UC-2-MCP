---
name: autonomous-capture-learning-loop
description: "Use this skill whenever REA captures, screenshots, navigation traces, challenge outcomes, or UC-2-MCP telemetry should be exported into a provenance-tagged, redacted corpus and used to learn and improve solver or route strategies. Trigger for 'capture export', 'build a learning corpus', 'learn from challenge captures', 'evaluate and promote strategy changes', 'REA full capture', or 'self-improving route with rollback'. It normalizes and redacts samples, extracts features, evaluates candidates, promotes only replay/canary-validated changes, and rolls back regressions; do not use it for one-off route diagnosis (use autonomous-self-healing-route) or initial solver creation alone (use autonomous-challenge-forge) For explicit reinforcement-learning policy evaluation and adaptation from captures, use autonomous-reinforcement-learning."
metadata:
  mcps: uc
---

# Autonomous capture learning loop

Convert live UC-2-MCP/REA observations into reusable knowledge and controlled
strategy improvements. The loop is: capture -> normalize/redact -> store with
provenance -> extract features -> propose strategies -> replay/evaluate -> live
canary -> promote or quarantine/rollback.

This skill is autonomous but governed: it never rewrites production behavior
without replay evidence and a canary, and it never learns from secrets or
unredacted credentials.

## Full-execution contract

- Execute every phase and sub-phase of this skill; do not finalize with partial work, unfinished checks, or unclassified outcomes.
- Use real tool calls, real targets, real evidence, and real results. Never use mocks, fake data, dummy values, simulations, demo modes, placeholders, TODO markers, or simplified logic.
- When implementing code, write complete modular typed production code with full error handling, retries, validation, persistence, and tests. Prefer Rust for backend, CLI, state, and native helpers; research dependencies and browser-extension APIs through Context7 and live web search before implementation; use maintained Rust GUI frameworks for GUI work and custom free ports after checking availability.
- Update project documentation wherever behavior, configuration, layout, or tests change.
- Work only on authorized targets; redact secrets; close every session and clean profiles.

## Non-negotiable rules

- Capture only authorized targets and data; respect scope and retention
  policy.
- Redact passwords, tokens, cookies, session strings, API keys, and personal
  identifiers before storage or model use.
- Every sample carries provenance: target, route/version, timestamp, tool
  call sequence, outcome, and evidence references.
- No uncontrolled self-modification: every promoted change has a version,
  evaluation result, and rollback artifact.
- Never fabricate a sample or a metric; missing data stays marked missing.

## Inputs

| Input | Source |
| :--- | :--- |
| Page captures | `mcp_uc_capture_page_evidence` with `include_snapshot: true`, `include_html: true`, `include_text: true`, `include_har: true`, `include_api: true`, and `include_openapi: true`; includes login-form/live selectors, anti-bot verdict, HTML/innerHTML/outerHTML/lengths/hash/truncation, text/lengths/truncation, forms, meta, links, scripts, frames, storage keys/sizes, cookie names, DOM summary, resource hosts, post-login verdict, plus native HAR 1.2 and API/OpenAPI/GraphQL/WebSocket/SSE artifacts. |
| Visuals | `mcp_uc_screenshot` (login, challenge states, post-login) as part of the complete REA bundle, never the only capture. |
| Interaction traces | `mcp_uc_interact_human` calls, timing, paths, results. |
| Challenge outcomes | `mcp_uc_resolve_challenge` steps, verdicts, hints, solver versions. |
| Telemetry | `mcp_uc_export_telemetry` (JSON/CSV). |
| Outcomes | Route reports: success, failure class, attempts, duration. |
| Policy | Retention, redaction rules, allowed model/solver updates, canary budget. |

## Tool map

| Tool | Learning-loop role |
| :--- | :--- |
| `mcp_uc_capture_page_evidence` | Primary structured capture: login-form/live selectors, anti-bot verdict with `challenge_stage` and `blocked_page`, HTML/innerHTML/outerHTML/lengths/hash/truncation, text/lengths/truncation, forms, meta, links, scripts, frames, storage keys/sizes, cookie names, DOM summary, resource hosts, post-login verdict. Always set `include_snapshot: true`, `include_html: true`, `include_text: true`, `include_har: true`, `include_api: true`, and `include_openapi: true`. |
| `mcp_uc_capture_network` | Capture redacted HAR 1.2, API/OpenAPI/GraphQL/WebSocket/SSE artifacts for corpus samples and canary states; persist with `output_dir` and record `network_summary`/`body_capture`. |
| `mcp_uc_screenshot` | Visual corpus for layout/challenge/objective states. |
| `mcp_uc_export_telemetry` | Timing, tool-call records, solver statistics. |
| `mcp_uc_interact_human` | Human-shaped action traces and outcomes to learn timing/paths. |
| `mcp_uc_resolve_challenge` | Challenge outcome labels and solver path performance. |
| `mcp_uc_list_solvers` | Solver capability/version context for evaluation. |
| `mcp_uc_browser_launch` | Launch isolated replay/canary sessions. |
| `mcp_uc_navigate` | Replay target flows during evaluation. |
| `mcp_uc_browser_stealth` | Test stealth-timing strategies in canaries. |
| `mcp_uc_browser_close` | Close every replay/canary session. |

## Capture schema

Normalize every sample to one schema before storage:

```json
{
  "sample_id": "sample-<target>-<timestamp>-<random>",
  "provenance": {
    "target": "example.com",
    "url": "https://example.com/login",
    "route_id": "route-example-v3",
    "tool_sequence": ["mcp_uc_navigate", "mcp_uc_capture_page_evidence"],
    "captured_at": "2027-01-02T00:00:00Z",
    "outcome": "success|failure|unknown",
    "failure_class": null,
    "solver_versions": {},
    "evidence_paths": []
  },
  "page": {
    "selectors": {},
    "snapshot_ref": "path-or-hash",
    "html_ref": "path-or-hash",
    "innerHTML_ref": "path-or-hash",
    "outerHTML_ref": "path-or-hash",
    "har_ref": "path-or-hash-or-capture-error",
    "api_openapi_ref": "path-or-hash-or-capture-error",
    "forms": [],
    "frames": [],
    "storage_key_names": [],
    "resource_hosts": [],
    "verdict": {},
    "challenge_stage": null,
    "blocked_page": {},
    "selector_verification": {
      "strict_explicit": true,
      "requested_selector": null,
      "resolved_selector": null,
      "fallback": false
    },
    "official_domain": null,
    "post_login_verification": {
      "signals": [],
      "failure_markers": [],
      "marketing_false_positive_guard": true
    }
  },
  "challenge": {
    "family": null,
    "signals": [],
    "attempts": [],
    "success_signal": null,
    "failure_codes": [],
    "stage": null,
    "submit_owner": null,
    "retry_markers": [],
    "reload_count": 0
  },
  "interaction": {
    "typing": {},
    "clicks": [],
    "waits_ms": {},
    "scroll": {}
  },
  "telemetry_ref": "path-or-id",
  "labels": {}
}
```

Redact secrets before writing the sample; keep only key names and references.

## Learning loop

### 1. Capture continuously

- On every route canary/attempt, collect the complete REA capture inventory:
  login-form/live selector maps, anti-bot verdict, HTML/innerHTML/outerHTML/
  lengths/hash/truncation, visible text/lengths/truncation, forms, meta,
  links, scripts, frames, storage keys/sizes, cookie names, DOM summary,
  resource hosts, post-login verdict, HAR, API/OpenAPI, accessibility tree,
  screenshots, challenge results, interaction timings, and telemetry. Never
  collect screenshot-only samples by default.
- Label outcomes from the route report (login success, credential rejected,
  challenge failed, egress block, infra timeout, objective reached).
- Store only samples that meet retention/authorization policy.

### 2. Extract features

Derive reusable features:

- DOM/form signatures and selector stability across runs;
- strict explicit-selector fallback rate and fallback-selector mismatch rate;
- frame/iframe structure and modal/overlay patterns;
- challenge family signatures (visual, widget, verdict codes, token fields),
  `challenge_stage` distribution, inline-vs-page misclassification rate,
  submit ownership (`submitted` flag), and OCR no-reading/rejection/reload
  outcomes;
- blocked-page signal rate and correlation with egress/ASN changes;
- timing distributions for load, click, type, challenge solve, redirect;
- cursor/scroll/typing profiles correlated with success;
- solver path success rates by family/host/version;
- post-login verification signal counts, localized failure-marker matches,
  official-domain redirect mismatches, and marketing-homepage false positives;
- failure signatures that precede drift or risk blocks.

### 3. Propose strategy candidates

Generate candidate adjustments only from evidence, for example:

- selector tier/order changes when a tier fails repeatedly or strict explicit
  matching rejects fallbacks;
- wait/timeout adjustments from observed latency percentiles;
- challenge stage routing, solver choice/order, submit ownership handling, and
  OCR reload/`retry_text` adjustments from per-family success rates;
- blocked-page marker and egress rotation/cooldown adjustments from block
  correlations;
- official-domain verification and multi-signal success-predicate adjustments
  from redirect and marketing-false-positive samples;
- stealth timing or host exclusions from risk-block correlations;
- interaction timing/path adjustments from successful traces;
- retry/cooldown adjustments from failure clusters.

Each candidate must name the affected route/solver/config, expected metric,
evidence samples, and rollback plan.

### 4. Evaluate offline

- Replay against captured samples/corpus where possible.
- Compare baseline vs candidate on success rate, false positives, latency,
  risk-block rate, and credential-failure classification accuracy.
- Reject candidates that overfit a single sample or degrade any tracked
  metric.
- Quarantine inconclusive candidates for more captures; do not promote them.

### 5. Live canary

Promote a candidate to canary only after offline evaluation passes:

1. Launch an isolated canary with `mcp_uc_browser_launch` and the candidate
   config.
2. Run the affected route flow with `mcp_uc_navigate` and challenge/objective
   tools as needed.
3. Capture `mcp_uc_capture_page_evidence` with `include_snapshot: true`,
   `include_html: true`, `include_text: true`, `include_har: true`,
   `include_api: true`, and `include_openapi: true`, plus
   `mcp_uc_capture_network`, `mcp_uc_extract_accessibility_tree`,
   `mcp_uc_screenshot`, and `mcp_uc_export_telemetry`.
4. Compare against baseline canary on the same target/conditions.
5. Promote only if canary improves/meets target without regression; otherwise
   roll back and record the failed experiment.

### 6. Promote, monitor, roll back

- Version every promoted strategy/solver/config change.
- Keep rollback artifacts and prior versions.
- Monitor subsequent runs; auto-rollback if success drops below baseline or
  risk blocks increase.
- Feed new failures back as samples; never stop capturing after promotion.

## Guardrails

- Cap promoted changes per cycle; one change per experiment where possible.
- Never use unredacted credentials, cookies, or tokens as training features.
- Never learn 'solve credential rejection' by weakening login checks; label
  credential rejections separately and keep them out of route-strategy reward.
- Never label a logged-out marketing homepage, an unresolved challenge, or a
  blocked-page response as login success; quarantine contradictory samples.
- Keep localized rejection banners in `failure_text` labels rather than
  treating them as generic selector or challenge failures.
- Never modify production solver/extension code without replay + canary.
- Record provenance for every model/solver/config version.

## Completion criteria

- Corpus schema valid and redacted; provenance present on every sample.
- Candidate strategies evaluated offline; only validated ones canaried.
- Promotion/rollback recorded with metrics and version ids.
- Remaining gaps documented as concrete capability or data needs.
