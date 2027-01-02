---
name: autonomous-challenge-forge
description: "Use this skill whenever UC-2-MCP hits an unseen, unsupported, or repeatedly failing CAPTCHA/challenge during an authorized login automation: resolve_challenge returns unresolved, a widget/slider/verdict code keeps failing, a new challenge family appears, or the solver registry lacks coverage. Trigger for 'new captcha', 'solve_challenge fails', 'forge/adapt/register a solver', 'F-code/risk-block/verdict failure', or challenge replay/learning. It captures full evidence, classifies the family, builds or adapts a solver, replays and registers it, and keeps refresh/retry fallback; do not use it for ordinary route building, selector drift, or credential rejection after a challenge was cleared When the solution requires building and catalog-registering a new Google Chrome extension solver, use autonomous-captcha-extension-forge."
metadata:
  mcps: uc
---

# Autonomous challenge forge

Turn an unfamiliar or failing challenge into a known, tested solver path. The
loop is: detect -> preserve evidence -> classify -> check registry -> forge/adapt ->
replay -> register -> live canary -> fallback. It is designed for autonomous
agents: no human decides the challenge type or writes the first solver by hand.

Work only on authorized targets. Never claim a challenge is solved when the
page or token state does not prove it. Never print solver secrets or session
cookies.

## Full-execution contract

- Execute every phase and sub-phase of this skill; do not finalize with partial work, unfinished checks, or unclassified outcomes.
- Use real tool calls, real targets, real evidence, and real results. Never use mocks, fake data, dummy values, simulations, demo modes, placeholders, TODO markers, or simplified logic.
- When implementing code, write complete modular typed production code with full error handling, retries, validation, persistence, and tests. Prefer Rust for backend, CLI, state, and native helpers; research dependencies and browser-extension APIs through Context7 and live web search before implementation; use maintained Rust GUI frameworks for GUI work and custom free ports after checking availability.
- Update project documentation wherever behavior, configuration, layout, or tests change.
- Work only on authorized targets; redact secrets; close every session and clean profiles.

## Inputs

| Input | Source |
| :--- | :--- |
| Target/task context | Route run or `autonomous-multi-target-route-synthesis`. |
| Challenge evidence | `mcp_uc_capture_page_evidence`, `mcp_uc_screenshot`, `mcp_uc_extract_accessibility_tree`, `mcp_uc_export_telemetry`. |
| Resolver result | `mcp_uc_resolve_challenge` output: `resolved`, `resolved_by`, `steps`, `hint`, verdict/code fields. |
| Solver catalogue | `mcp_uc_list_solvers` output including capabilities, host scopes, required credentials, `uncovered_kinds`. |
| Retry policy | Route spec limits for challenge attempts, refresh, cooldown, and account preservation. |

## Tool map

| Tool | Use |
| :--- | :--- |
| `mcp_uc_list_solvers` | Check whether a solver already covers the family/host before forging anything. |
| `mcp_uc_resolve_challenge` | Attempt known paths, inspect per-step outcomes, hints, verdict codes, and success signals. |
| `mcp_uc_capture_page_evidence` | Capture selectors, snapshot, forms, storage keys, resource hosts, and passive anti-bot verdict. |
| `mcp_uc_screenshot` | Capture the challenge image/widget state before and after each action. |
| `mcp_uc_extract_accessibility_tree` | Inspect iframe/ignored node structure and interactive roles. |
| `mcp_uc_locate_element` | Resolve challenge host elements/frames; record selector tiers and frame paths. |
| `mcp_uc_interact_human` | Perform human-shaped clicks/drags/typing when a challenge path requires them. |
| `mcp_uc_export_telemetry` | Capture tool-call and solver timing/statistics for replay and evaluation. |
| `mcp_uc_browser_launch` | Launch an isolated canary session with the correct fingerprint/egress profile. |
| `mcp_uc_browser_stealth` | Apply or defer stealth patches according to challenge risk behavior. |
| `mcp_uc_navigate` | Reload/refresh or return to the target flow for a fresh challenge instance. |
| `mcp_uc_browser_close` | Close the session after success/failure and preserve evidence paths. |

## Phase 1 - Detect the challenge

Trigger this skill when any of these is observed:

- `mcp_uc_resolve_challenge` returns `resolved: false`, an unknown
  `captcha_kind`, an unsupported family, or a step with `error`/`hint`.
- `mcp_uc_capture_page_evidence` reports a challenge/anti-bot verdict whose
  family is not covered by `mcp_uc_list_solvers`, or whose
  `challenge_stage.stage` is `page_challenge`, `inline_form_captcha`,
  `inline_or_page_challenge`, or `challenge`.
- The route stays on a challenge page after solver attempts, or a widget
  reappears with new images/state.
- An inline form CAPTCHA is treated as a page challenge, an OCR reading is
  empty/misread, or a solver fills the answer but does not submit it.
- A previously working solver path starts returning risk or rejection codes.

Before triggering a forge, always run `mcp_uc_list_solvers` and inspect
`uncovered_kinds`; use an existing solver whenever it covers the family and
host.

## Phase 2 - Preserve full evidence

Do not reload or close the session until the evidence is captured. Capture:

1. `mcp_uc_capture_page_evidence` with snapshot enabled: selectors, snapshot,
   forms, storage key names, resource hosts, passive verdict,
   `challenge_stage`, and `blocked_page` signals.
2. `mcp_uc_screenshot` of the challenge widget/page at full viewport.
3. `mcp_uc_extract_accessibility_tree` for iframe/ignored nodes and roles.
4. `mcp_uc_export_telemetry` for timing and prior solver steps.
5. The exact `mcp_uc_resolve_challenge` result and every step's fields
   (`resolved`, `resolved_by`, `verified`, `token_present`, `cleared`,
   `widget_present`, `slider` geometry/verdict, `hint`, error messages).

Store this as a challenge sample with a provenance id, target host, route id,
timestamp, and redacted metadata. Never include credentials or tokens in the
sample.

## Phase 3 - Classify the family

Classify using observed behavior, not only visual appearance:

| Evidence | Family class | Typical path |
| :--- | :--- | :--- |
| Image grid with prompt/tile selection | `image_grid` | Extension or vision/coordinate clicks. reCAPTCHA grids route to `raptor-recaptcha`, hCaptcha grids to `nonecap-hcaptcha` (`resolution: "auto"`); give them minutes (`extension_timeout_secs` default 240). |
| Slider/puzzle with handle + gap + verify code | `slider` | Solver extension + trusted pointer path. |
| Text image / distorted characters | `text_ocr` | OCR tier with verification semantics; reload for a fresh image when unreadable or rejected, detect OCR misreads, and track whether the solver or route submits. |
| Checkbox/iframe token widget | `turnstile` / `recaptcha` / `hcaptcha` | Solver extension or provider; token readback. reCAPTCHA and hCaptcha use the catalogue solvers (`raptor-recaptcha`, `nonecap-hcaptcha`) that click the image grid to a token. |
| Managed interstitial with no puzzle | `managed` | Egress reputation/fingerprint/proof-of-work path; may be unsolvable from current egress. |
| Score-only/invisible | `score` | No interactive solve; adjust egress/fingerprint or classify as blocked. |
| Unknown visual/behavioral signature | `unknown` | Forge new adapter/solver; capture corpus for learning loop. |

Record which fields prove success and which prove failure, and record
whether the challenge sits on the page (`page_challenge`), on the login form
(`inline_form_captcha`), or appears after submit (`post_submit_challenge`).
Distinguish:

- `challenge_failed`: challenge present, solver path ran but not cleared;
- `challenge_unsupported`: no path exists;
- `inline_captcha_misclassified`: a form-inline CAPTCHA was solved as a page
  challenge before credentials were typed;
- `ocr_unreadable`: OCR returned no reading, a misread, or a rejection marker
  and a fresh challenge instance is required;
- `credential_rejected`: challenge cleared, login still rejected (check
  `failure_text` markers, including localized banners, before classifying);
- `egress_block`: risk/ASN block without a puzzle, confirmed by
  `blocked_page.suspected` or configured `blocked_text`;
- `infra_error`: missing dependency, timeout, or browser failure.

## Phase 4 - Forge or adapt a solver

### If a solver exists but failed

1. Read the failing step in `mcp_uc_resolve_challenge`.
2. Check prerequisites by name (extension loaded, host scope, required secret
   present, OCR dependency installed).
3. Adjust only the failing dimension: solver settings, host scope, timing,
   stealth placement, pointer method, refresh policy, or retry budget.
4. Re-run the challenge on a fresh challenge instance with the same account
   identity only if policy allows; never rotate identity to hide a credential
   failure.

### If the family is uncovered

1. Build an adapter/solver in the project's existing solver/extension
   convention (reuse existing interfaces; do not invent a parallel framework).
2. Define:
   - input capture (screenshot/DOM/geometry/token fields);
   - decision logic (vision, OCR, geometry, or pattern);
   - action sequence using UC-2-MCP tools or extension contract;
   - success signal (token present, widget cleared, verify code, redirect);
   - failure codes and their meanings;
   - host scope and required configuration.
3. Define submit ownership explicitly in the solver result: report
   `submitted: true` only when the solver clicked the form's submit control,
   and `submitted: false` when it only filled an answer field so the route
   clicks submit. Report empty readings and rejection text distinctly so the
   route can reload for a fresh challenge and honor `retry_text` markers.
4. Add a replay test against the captured sample and edge cases (wrong
   answer, replaced tiles, expired widget, empty OCR reading, rejected OCR
   reading, fill-only vs fill-and-submit, risk block).
5. Run the replay until deterministic on the captured sample; then run a live
   canary on an isolated profile with the route's egress profile, verifying
   both the pre-submit inline form stage and any post-submit challenge stage.
6. Register the solver in the existing registry with capability metadata,
   host scope, credential requirements, submit-ownership behavior, and version.
7. If forging is not possible in the current environment, record the exact
   capability gap and leave the route on refresh/retry; do not fake a solve.

## Phase 5 - Verify and hand back

A challenge is considered solved only when one of these is proven:

- `mcp_uc_resolve_challenge` returns `resolved: true` with the expected
  success signal for the family;
- for token families, the token is present/read back;
- for slider/verdict families, the widget cleared and the verify code is the
  success code;
- the route reaches its post-challenge state (for login, still verify the
  post-login predicate separately).

Record the final verdict, attempt count, solver version, and evidence paths.
Return control to the route with a `challenge_result` record.

## Fallback and recovery

| Condition | Action |
| :--- | :--- |
| Challenge instance expired or replaced tiles | Re-capture and re-classify only the changed region; do not restart the whole flow if state is preserved. |
| Inline form CAPTCHA flagged as page challenge | Re-capture, check `challenge_stage.stage == "inline_form_captcha"`, type credentials first, solve before submit. |
| OCR returns no reading | Reload the login page for a fresh challenge and retry within `attempts`; never retry the same unreadable image. |
| OCR misread or rejection text | Match `retry_text` markers, reload for a fresh image, retry within `attempts`, and verify the answer was submitted. |
| Solver filled but did not submit | Check the last solver step's `submitted` flag; the route clicks the form submit control when it is false. |
| Wrong answer / rejection code | Re-capture, adjust solver settings, retry within attempt cap. |
| Risk block code | Stop hammering; confirm `blocked_page`/`blocked_text`; apply cooldown and fresh egress/identity policy; retry later. |
| Unsupported family after forge attempt | Mark `capability_gap`; keep existing refresh/retry behavior; report honestly. |
| Missing dependency/key | Record exact dependency name; use next available path; do not loop blindly. |
| Login still rejected after challenge cleared | Classify `credential_rejected`; return to route; do not treat as challenge failure. |

## Learning handoff

Send every captured challenge sample, solver outcome, and failure code to
`autonomous-capture-learning-loop` with provenance. Never self-modify a solver
in production without replay and canary validation; the learning loop owns
promotion and rollback.

## Completion criteria

- Challenge family, `challenge_stage`, and evidence are recorded.
- Submit ownership, OCR no-reading/rejection retry behavior, and `retry_text`
  markers are defined where applicable.
- A covered solver path was used or a new solver was forged/registered.
- Success/failure is proven by tool state, not assumption.
- Fallback behavior is defined for remaining failures.
- No secrets appear in samples, reports, or logs.
