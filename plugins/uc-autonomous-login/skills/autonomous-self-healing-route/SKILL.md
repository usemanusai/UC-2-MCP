---
name: autonomous-self-healing-route
description: "Use this skill whenever an existing UC-2-MCP login route that previously worked starts failing, drifting, or producing intermittent/inconsistent results. Trigger for 'worked yesterday, now fails', 'selector drift', 'route regression', 'stuck on login after changes', 'timeout/flow drift', or 'patch and canary the route'. It reproduces with live evidence, classifies selector/flow/timing/egress/stealth/credential failures, applies the smallest versioned patch, runs an isolated canary, and rolls back on regression. Do not use it to build a new route (use autonomous-multi-target-route-synthesis), forge a brand-new challenge solver (use autonomous-challenge-forge), or 'fix' rejected credentials by rotating identity."
metadata:
  mcps: uc
---

# Autonomous self-healing route

Repair a failing login route without human triage. The loop is: collect
evidence -> compare against the last known-good run -> classify -> apply the
smallest patch -> canary -> promote or roll back. Healing must preserve unique
per-account identities and must never disguise a credential rejection as a
route bug.

## Full-execution contract

- Execute every phase and sub-phase of this skill; do not finalize with partial work, unfinished checks, or unclassified outcomes.
- Use real tool calls, real targets, real evidence, and real results. Never use mocks, fake data, dummy values, simulations, demo modes, placeholders, TODO markers, or simplified logic.
- When implementing code, write complete modular typed production code with full error handling, retries, validation, persistence, and tests. Prefer Rust for backend, CLI, state, and native helpers; research dependencies and browser-extension APIs through Context7 and live web search before implementation; use maintained Rust GUI frameworks for GUI work and custom free ports after checking availability.
- Update project documentation wherever behavior, configuration, layout, or tests change.
- Work only on authorized targets; redact secrets; close every session and clean profiles.

## Non-negotiable rules

- Repair only routes and targets in authorized scope.
- Never weaken security controls, delete historical reports, or erase failure
  evidence to make metrics look better.
- Never change a fingerprint/profile for an account that is already in use by
  another run; allocate a fresh identity via
  `autonomous-identity-egress-lattice`.
- Never retry a rejected credential by rotating identity or changing the route.
- Keep a versioned route history and a rollback artifact for every change.
- Verify every patch with a canary before promoting it.

## Inputs

| Input | Source |
| :--- | :--- |
| Route under repair | Route spec/repository version and target set. |
| Failing evidence | Latest reports, screenshots, full `mcp_uc_capture_page_evidence` records (`include_snapshot: true`, `include_html: true`, `include_text: true`, `include_har: true`, `include_api: true`, `include_openapi: true`; complete REA bridge inventory plus native HAR/API/OpenAPI), `mcp_uc_capture_network` artifacts, accessibility trees, `mcp_uc_export_telemetry`. |
| Known-good baseline | Last passing canary report, route version, capability profile, and telemetry slice. |
| Attempt context | Queue row/attempt count, credential status, egress binding, session id/profile. |
| Retry policy | Max attempts, cooldown rules, challenge caps, and allowed changes. |

## Tool map

| Tool | Diagnostic/repair use |
| :--- | :--- |
| `mcp_uc_list_sessions` | Check for stale sessions, leaked profiles, and resolved config changes. |
| `mcp_uc_list_solvers` | Detect solver catalogue changes or missing extensions/credentials. |
| `mcp_uc_browser_launch` | Start an isolated canary with the candidate profile/config. |
| `mcp_uc_browser_stealth` | Adjust stealth application timing/exclusions if the failure is risk-related. |
| `mcp_uc_configure_proxy` | Rebind or rotate egress when the failure class is egress-related. |
| `mcp_uc_seed_session` | Prepare a fresh canary profile and solver packages. |
| `mcp_uc_navigate` | Reproduce the entry/redirect flow and test navigation repairs. |
| `mcp_uc_capture_page_evidence` | Compare live selectors, snapshot, verdict, `challenge_stage`, `blocked_page`, failure markers, and post-login state with baseline. |
| `mcp_uc_extract_accessibility_tree` | Diff page structure when selectors disappear or frames change. |
| `mcp_uc_locate_element` | Validate selector tiers and frame paths against the live page with `strict_explicit: true`; capture `fallback`, `requested_selector`, and `fallback_selector` on mismatch. |
| `mcp_uc_interact_human` | Replay interaction steps with adjusted timing/coordinates. |
| `mcp_uc_resolve_challenge` | Determine whether a challenge drifted or failed independently. |
| `mcp_uc_screenshot` | Capture before/after visual proof for diagnosis and canary. |
| `mcp_uc_export_telemetry` | Compare timing, solver statistics, and failure distributions. |
| `mcp_uc_browser_close` | Close every canary session. |

## Healing loop

### 1. Reproduce and collect

1. Read the latest failed report and its reason; identify the exact step,
   URL, selector, challenge, or post-login predicate that failed.
2. Pull the last passing report and route version for the same target.
3. Collect live evidence with a fresh isolated canary profile:
   - `mcp_uc_list_sessions`, `mcp_uc_list_solvers`;
   - `mcp_uc_seed_session`, `mcp_uc_configure_proxy`, `mcp_uc_browser_launch`;
   - `mcp_uc_navigate`, `mcp_uc_capture_page_evidence` with
     `include_snapshot: true`, `include_html: true`, and `include_text: true`,
     `mcp_uc_extract_accessibility_tree`, `mcp_uc_locate_element`,
     `mcp_uc_screenshot`;
   - `mcp_uc_export_telemetry`.
4. Record a reproducible failure signature: step id, error/verdict, URL,
   selector tier, frame path, screenshot hash/path, tool status.

If the failure does not reproduce on the canary, classify it as transient
infrastructure/network/rate-limit; increase backoff/cooldown rather than
editing the route blindly.

### 2. Classify the failure

| Class | Evidence signature | Allowed repair |
| :--- | :--- | :--- |
| `selector_drift` | Field/button missing, explicit selector resolves with `fallback: true`/`fallback_selector` under strict mode, or wrong node; accessibility tree shows changed DOM | Update selector tiers, frame path, or locate strategy; keep `strict_explicit: true` and never accept a fallback selector silently. |
| `flow_drift` | Redirect, new interstitial, modal, multi-step order, official-domain change, or SSO change | Update route steps/navigation/waits; verify official domain/redirect chain and reject lookalike clones. |
| `challenge_drift` | New/changed challenge family, `challenge_stage` moved between page and inline form, or solver rejection/risk codes | Route to `autonomous-challenge-forge`; adjust challenge policy only, respecting `challenge_stage`. |
| `inline_captcha_misclassified` | `challenge_stage.stage == "inline_form_captcha"` while route solves a page challenge before the form | Reorder route to type credentials first, solve pre-submit CAPTCHA, click submit only if solver did not submit. |
| `ocr_captcha_retry` | OCR returns no reading or `retry_text`/rejection marker on the inline CAPTCHA | Reload login page for a fresh challenge, retry up to `attempts`, update `retry_text` markers if the site's wording changed. |
| `timing_drift` | Element appears late, race conditions, timeout on previously passing step | Increase/adjust waits and pacing; verify with telemetry. |
| `egress_block` | `blocked_page.suspected`/`blocked_text`, WAF/risk verdict, ASN rejection, region block, rate limit | Rotate/rebind egress via identity-egress policy; cooldown; never submit credentials on a block page. |
| `marketing_false_positive` | Route marked success on a logged-out marketing page showing `Log in`/`Sign up`/`account_circle Login` without authenticated signals | Require multi-signal post-login verification; add `failure_url_contains`/`failure_text` markers and re-canary. |
| `stealth_regression` | Fingerprint/stealth changes correlate with new risk block | Revert or move stealth application after challenge; canary. |
| `extension_solver_regression` | Solver missing, disabled, host scope changed, credential absent | Restore extension/config/secret reference; verify via list_solvers. |
| `credential_rejected` | Challenge cleared, login returns error/stays on login; no challenge blocker | Do not patch route; mark credential rejected. |
| `post_login_predicate_drift` | Login succeeded but old success check fails, or a localized rejection banner appears on the login URL | Update observable multi-signal success predicate and `failure_text` markers; hand to objective navigator. |
| `infra_timeout` | Tool/browser timeout, crashed session, stale profile | Close/clean, adjust timeout/pacing, retry as infra failure. |
| `upstream_unavailable` | Target 5xx/offline/maintenance | Backoff and report; do not rewrite route. |

### 3. Generate the smallest patch

Patch only the dimension implicated by the classification:

- selector list / frame path / strict locate call;
- ordered pre-step candidate selector lists;
- route step order or wait;
- challenge policy, `challenge_stage` branch, solver setting, submit ownership,
  `retry_text`, or reload-on-failure retry;
- blocked-page markers and egress binding/rotation rule;
- official-domain/redirect verification;
- multi-signal success predicate and `failure_url_contains`/`failure_text` markers;
- stealth timing/patches;
- timeout/pace/retry backoff.

Record patch metadata: route version, changed fields, reason, evidence
references, author/timestamp, and expected effect. Never bundle unrelated
changes; one failure class per canary iteration.

### 4. Canary validation

1. Run the patched route on an isolated canary profile and, where possible, a
   known-good test account/target.
2. Capture the complete REA bundle: `mcp_uc_capture_page_evidence` with
   `include_snapshot: true`, `include_html: true`, and `include_text: true`,
   `mcp_uc_extract_accessibility_tree`, `mcp_uc_screenshot`,
   `mcp_uc_export_telemetry`, and the final multi-signal success predicate
   result. Confirm the final URL is on the official domain, `challenge_stage`
   matches the route branch, `blocked_page.suspected` is false, and no
   `failure_text` marker is present.
3. Compare with the last known-good baseline and with a non-patched control
   where available.
4. If the canary passes, also run a regression check on another target that
   shares the template (if any).
5. If the canary fails or a regression appears, revert to the previous route
   version and try one alternative hypothesis.

### 5. Promote or roll back

Promote only when:

- canary success is proven by observable predicate and evidence;
- no shared-template target regressed;
- no secrets leaked into reports/logs;
- the change is recorded in route history.

Rollback immediately when:

- success rate drops on canary or shared targets;
- a new challenge/risk block appears after the patch;
- evidence indicates credential rejection was mistaken for a route bug;
- canary is inconclusive after the allowed attempts.

Keep the failed patch and its evidence in history; never delete it.

## Safety guardrails

- Cap healing attempts per incident; after the cap, leave the route on its
  existing retry path and report the unresolved class.
- Do not increase concurrency or rotate identities aggressively to compensate
  for egress blocks; use cooldown/backoff.
- Do not retry credentials that were rejected; quarantine them.
- Close all canary sessions; clean stale profiles according to the project's
  cleanup policy.
- Record 'verified', 'best-effort', and 'unverified' separately in the final
  report.

## Completion criteria

- Failure class is explicit and reproducible, including challenge-stage,
  blocked-page, OCR-retry, official-domain, or marketing-false-positive cases.
- Patch is minimal, versioned, and evidence-backed.
- Canary proves the fix or the route is rolled back to the last known-good
  version.
- Remaining blocker is reported with the exact next action (e.g. forge solver,
  rotate egress, reject credential).
