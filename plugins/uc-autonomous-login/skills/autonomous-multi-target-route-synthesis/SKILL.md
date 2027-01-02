---
name: autonomous-multi-target-route-synthesis
description: "Use this skill whenever the task is to create or generate a complete UC-2-MCP login route from scratch for one target or a batch/list of targets (domains, URLs, CSV rows, or target+credential pairs). It maps every target, audits requirements, synthesizes executable route code, runs canaries, and repairs the route from live evidence with no human review between steps. Trigger for 'build/generate/create a login route', 'full login route', multi-site route generation, or first-time route setup; do not use for repairing a previously working route (use autonomous-self-healing-route) or for auditing requirements alone (use autonomous-capability-audit) This is the route-synthesis engine; when the user asks for the complete user-facing full login route pipeline including intake, mapping, audit, implementation, verification, delivery, and deployment, use autonomous-full-login-route instead."
metadata:
  mcps: uc
---

# Autonomous multi-target route synthesis

Build a complete, verified login route for **one or many targets** using the
UC-2-MCP server. The skill is a closed control loop: normalize targets -> map
each target -> derive requirements -> synthesize the route -> run a canary ->
read the evidence -> repair the route -> repeat until every target in the batch
passes or reaches a classified, non-retryable blocker.

This is an autonomous agent procedure. Do not ask a human to choose selectors,
timing, stealth, proxy, extension, captcha, or retry settings that UC-2-MCP
can observe and decide. Stop only for genuinely missing external inputs:
targets that cannot be discovered anywhere, credentials the caller must
supply, missing authorization, or an irreversible action requiring approval.

## Full-execution contract

- Execute every phase and sub-phase of this skill; do not finalize with partial work, unfinished checks, or unclassified outcomes.
- Use real tool calls, real targets, real evidence, and real results. Never use mocks, fake data, dummy values, simulations, demo modes, placeholders, TODO markers, or simplified logic.
- When implementing code, write complete modular typed production code with full error handling, retries, validation, persistence, and tests. Prefer Rust for backend, CLI, state, and native helpers; research dependencies and browser-extension APIs through Context7 and live web search before implementation; use maintained Rust GUI frameworks for GUI work and custom free ports after checking availability.
- Update project documentation wherever behavior, configuration, layout, or tests change.
- Work only on authorized targets; redact secrets; close every session and clean profiles.

## Non-negotiable rules

- Work only on targets the caller is authorized to automate.
- Treat one target, a comma/newline list, a CSV column, or a
  `target:username:password` batch as the same input shape: a **set** of
  target entries. Never assume a single domain.
- Never reuse a browser profile, session, fingerprint, or egress binding
  across different accounts.
- Never print, log, caption, or commit passwords, session cookies, bearer
  tokens, or full credential lines. Redact before writing evidence.
- Verify with real tool results and artifacts. Never claim a route works
  without a canary run and its evidence.
- Verify every explicit selector with `strict_explicit: true`; treat a
  fallback as a failed step and try the next candidate, never as the named
  element.
- Verify success on the official domain with multiple independent signals and
  explicit failure markers; never treat a logged-out marketing homepage's
  `Log in`/`Sign up`/`account_circle Login` links as login success.
- Close every browser session you open with `mcp_uc_browser_close`.

## Inputs

Collect and normalize before launching a browser:

| Input | Required | Handling |
| :--- | :--- | :--- |
| Targets | Yes | One URL/domain, a list, or rows of `target,username,password`. Normalize scheme and hostname; deduplicate; keep the original label for reports. |
| Credentials | Per target | Use supplied credentials. If absent, check configured environment/credential sources. Never invent credentials; report missing credentials as an external input blocker. |
| Objective | Optional | Default is authenticated login success. If a post-login page or data extraction is requested, encode it as an observable success predicate and hand off to `autonomous-objective-navigator`. |
| Constraints | Optional | Scope limits, concurrency cap, allowed egress class, evidence destinations, forbidden destinations. |

If the caller supplied no targets and none can be discovered from the
configured workspace, sources, or environment, report that specific blocker
instead of guessing a website.

## UC-2-MCP tool map

Use these exact tools; do not invent wrapper names.

| Tool | Role in synthesis |
| :--- | :--- |
| `mcp_uc_list_solvers` | Read installed solver capabilities and uncovered challenge families before choosing a challenge path. |
| `mcp_uc_list_sessions` | Inspect live sessions, profiles, ports, and resolved configuration; detect leaked sessions. |
| `mcp_uc_seed_session` | Prepare an isolated profile and installed solver packages per target/account. |
| `mcp_uc_configure_proxy` | Bind or rotate egress per target and read the egress binding report. |
| `mcp_uc_browser_launch` | Launch an isolated browser with a per-profile fingerprint, proxy, and CDP session. |
| `mcp_uc_browser_stealth` | Apply fingerprint stealth after challenge observation when patches are needed. |
| `mcp_uc_navigate` | Move through the entry URL, login page, redirects, and post-login pages. |
| `mcp_uc_capture_page_evidence` | Capture REA selectors, passive anti-bot verdict with `challenge_stage` and `blocked_page`, page snapshot, forms, storage keys, resource hosts, post-login verdict, and optional HAR/API/OpenAPI artifacts. |
| `mcp_uc_capture_network` | Capture redacted HAR 1.2, API endpoint/schema inventory, and OpenAPI 3.1 for the target. |
| `mcp_uc_extract_accessibility_tree` | Read the page structure when selectors or iframe boundaries are unclear. |
| `mcp_uc_locate_element` | Resolve selectors across the four-tier resolver and iframe paths with `strict_explicit: true`; inspect `fallback`/`requested_selector`/`fallback_selector` on mismatch. |
| `mcp_uc_interact_human` | Type, click, scroll, and submit with human-shaped cursor and keystroke dynamics. |
| `mcp_uc_resolve_challenge` | Solve or attempt the active challenge; inspect the returned path, verdict, and hint. |
| `mcp_uc_screenshot` | Capture visual proof of the login page, challenge state, and post-login state. |
| `mcp_uc_export_telemetry` | Export tool-call and solver statistics for route diagnosis. |
| `mcp_uc_browser_close` | Terminate the session and release resources after each canary. |

## Multi-target model

Represent the work as a target batch, never as a single implicit target:

```json
{
  "batch_id": "route-batch-<timestamp>",
  "targets": [
    {
      "target_id": "target-1",
      "entry_url": "https://example.com/login",
      "domain": "example.com",
      "credentials_ref": "optional-reference-not-a-secret",
      "objective": "authenticated-login",
      "constraints": {}
    }
  ]
}
```

Group targets by hostname/template when they share a login stack, but keep
per-target route specs and per-target canary evidence. A shared template may
supply common steps; a target-specific override must be able to replace
selectors, entry URL, challenge policy, success predicate, egress, and timing
without editing the template. Never let one target's successful canary stand
in for another target's proof.

For each target:

1. Resolve the entry URL and redirect chain.
2. Detect login form(s), iframe paths, and multi-step flows.
3. Record selector candidates from `mcp_uc_capture_page_evidence` and
   `mcp_uc_locate_element`.
4. Detect challenge families and anti-bot verdicts.
5. Record the observable authenticated predicate and any post-login objective.
6. Emit a route spec and a canary result.

## Closed-loop procedure

### Phase 1 - Batch intake and grouping

1. Parse the target set from URLs, domains, files, or credential rows.
2. Deduplicate by normalized hostname + entry path; preserve credential-target
   associations.
3. Group targets that share a likely template only as an optimization; keep
   every target independently addressable.
4. Create a batch record with target ids and statuses.

### Phase 2 - Per-target reconnaissance

For each target, with an isolated profile and egress:

1. `mcp_uc_list_solvers` and `mcp_uc_list_sessions` to establish baseline
   capabilities and ensure no stale session is reused.
2. `mcp_uc_seed_session` for the target/account profile.
3. `mcp_uc_configure_proxy` with the required egress mode and read the binding.
4. `mcp_uc_browser_launch` with an isolated profile and per-profile fingerprint.
5. `mcp_uc_navigate` to the entry URL.
6. `mcp_uc_capture_page_evidence` with `include_snapshot: true`,
   `include_html: true`, `include_text: true`, `include_har: true`,
   `include_api: true`, and `include_openapi: true`; collect the complete REA
   inventory (login-form/live selectors, anti-bot verdict, `challenge_stage`,
   `blocked_page`, HTML/innerHTML/outerHTML/lengths/hash/truncation,
   text/lengths/truncation, forms, meta, links, scripts, frames, storage
   keys/sizes, cookie names, DOM summary, resource hosts, post-login verdict)
   plus native HAR 1.2 and API/OpenAPI/GraphQL/WebSocket/SSE artifacts.
7. `mcp_uc_extract_accessibility_tree` and `mcp_uc_locate_element` with
   `strict_explicit: true` where the evidence record is ambiguous, the form is
   inside a frame, or a pre-step gate needs ordered candidate selectors.
8. `mcp_uc_screenshot` to bind a viewport/full-page visual baseline as part of
   the complete REA bundle, never as the only artifact.

Do not fill gaps with guesses when a tool can answer; if the page is blank,
still loading, or redirecting, wait/re-navigate and capture again.

### Phase 3 - Autonomous capability audit

Call the `autonomous-capability-audit` skill for each distinct target/template.
It must return executable runtime requirements: fingerprint/stealth policy,
egress class and bypass hosts, challenge policy and solver family, extension
configuration, interaction/timing profile, and unknowns that require
`autonomous-challenge-forge` or the learning loop.

### Phase 4 - Route synthesis

Emit a route spec that contains, at minimum:

- target set and template/override relationship;
- entry URL, official login domain(s), and redirect rules;
- ordered pre-step gates (age/consent/region/cookie) with candidate selector
  lists, optional flags, and per-step waits;
- login steps with ordered actions and selector tiers, strict explicit
  selector verification, and frame paths;
- challenge policy with `challenge_stage` branches: page challenge before the
  form, inline form CAPTCHA before submit, post-submit challenge, solver
  submit ownership, OCR no-reading/misread reload and `retry_text` markers,
  attempts, verify, retry, refresh, cooldown;
- timing, mouse, typing, and timeout profile;
- identity/isolation profile and egress binding;
- blocked-page markers (`blocked_text` plus `blocked_page` evidence signals)
  that classify an egress/risk block before credential submit;
- multi-signal success predicate (official domain/URL/title/visible
  text/authenticated selector/storage/API state) with `failure_url_contains`
  and `failure_text` markers, including localized rejection banners and
  logged-out marketing-homepage false-positive guards;
- optional post-login objective contract;
- evidence and delivery requirements;
- failure taxonomy and recovery rules;
- attempt and retry caps.

Generate executable route code in the host project's existing conventions.
Keep credentials in the configured secret source, never in generated source or
evidence.

### Phase 5 - Canary execution

Run the route on one target/account at a time through the UC-2-MCP tools.
Record every tool result, report, screenshot, and telemetry export. A canary
passes only when the success predicate is observed and the evidence is stored
without secrets.

### Phase 6 - Evidence-driven repair

On canary failure:

1. Read the report, last screenshot, page evidence, accessibility tree, and
   telemetry.
2. Classify the failure:
   - selector/flow drift -> repair steps or selector tiers;
   - challenge unsolved -> hand to `autonomous-challenge-forge`;
   - credential rejected -> mark that credential invalid; do not weaken the
     route to 'fix' it;
   - egress/risk block -> change egress/cooldown via identity-egress rules;
   - post-login predicate missing -> inspect the actual authenticated page and
     update the predicate or hand to `autonomous-objective-navigator`;
   - infrastructure/timeout -> retry with backoff without consuming a
     credential attempt.
3. Apply the smallest change to the route spec.
4. Re-run the canary with a fresh isolated profile.
5. Keep the change only if the canary passes and no prior passing target
   regresses.

Repeat until every target is terminal: passed, credential-rejected,
unsupported-by-policy, or blocked by a specific external dependency.

## Route spec example

```json
{
  "route_id": "route-<domain>-v1",
  "targets": ["example.com", "shop.example.com"],
  "entry_url": "https://example.com/login",
  "official_domains": ["example.com"],
  "blocked_text": ["access denied", "request blocked", "too many requests"],
  "strict_explicit": true,
  "pre_steps": [
    {"description": "dismiss consent gate", "selector": ["#consent-accept", "button.accept"], "optional": true, "wait_secs": 1.5}
  ],
  "steps": [
    {"action": "navigate", "url": "https://example.com/login"},
    {"action": "type", "selector_tiers": ["#email", "input[name=email]"]},
    {"action": "type", "selector_tiers": ["#password", "input[type=password]"]},
    {"action": "click", "selector_tiers": ["button[type=submit]"]}
  ],
  "challenge_policy": {
    "detect": ["slider", "image_grid", "managed", "turnstile", "image_text"],
    "page_challenge": {"challenge_type": "interactive_challenge", "captcha_kind": "turnstile", "resolution": "auto"},
    "pre_submit_captcha": {
      "challenge_type": "custom_image",
      "captcha_kind": "image_text",
      "attempts": 2,
      "retry_text": ["incorrect", "invalid", "captcha was incorrect"],
      "on_no_reading": "reload_and_retry",
      "submit_if_solver_did_not": true
    },
    "post_submit_challenge": {"challenge_type": "standard_verification", "captcha_kind": "hcaptcha"},
    "solve_with": ["mcp_uc_resolve_challenge"],
    "max_attempts": 2,
    "on_fail": "refresh_or_rotate"
  },
  "success_predicate": {
    "official_domain_only": true,
    "failure_url_contains": ["/login", "/signin"],
    "failure_text": ["invalid credentials", "captcha was incorrect"],
    "any_of": [{"selector": "[data-testid=dashboard]"}, {"text": "Sign out"}],
    "min_signals": 2
  },
  "identity": {"isolation": "per-account", "fingerprint": "per-profile", "egress": "configured"},
  "evidence": ["login_form", "live_map", "challenge_verdict", "html", "innerHTML", "outerHTML", "visible_text", "forms", "meta", "links", "scripts", "frames", "storage", "cookie_names", "dom_summary", "resource_hosts", "post_login", "har", "api_openapi", "accessibility_tree", "screenshot", "telemetry"],
  "failure_taxonomy": ["selector_drift", "challenge", "credential_rejected", "egress_block", "timeout"]
}
```

Adapt field names to the project's conventions; preserve the semantics.

## Failure taxonomy and recovery

| Class | Signal | Autonomous response |
| :--- | :--- | :--- |
| `selector_drift` | `mcp_uc_locate_element` returns `resolved: false`/`fallback: true` under strict explicit mode or cannot resolve a step | Re-read evidence/accessibility tree, fix the explicit selector or add an ordered candidate tier, retry canary. |
| `challenge_unsolved` | `mcp_uc_resolve_challenge` returns unresolved or unknown family | Hand to `autonomous-challenge-forge`; refresh/retry within cap; never fake success. |
| `inline_captcha_misclassified` | `challenge_stage.stage == "inline_form_captcha"` but the route ran a page-challenge solve before typing credentials | Re-capture the form, type credentials first, solve the pre-submit CAPTCHA, then click submit only if the solver did not submit. |
| `ocr_captcha_failed` | OCR returns no reading or a `retry_text`/rejection marker | Reload the login page for a fresh challenge, retry up to `attempts`, never reuse the same unreadable image. |
| `credential_rejected` | Challenge solved, official domain shows login/error and a configured `failure_text`/URL marker with no challenge blocker | Mark credential rejected; do not change route or rotate identity to retry same bad credential. |
| `egress_block` | `blocked_page.suspected`/`blocked_text` marker, WAF/risk verdict, or ASN reputation failure | Apply egress/identity policy and cooldown before any credential submit; retry with a fresh binding if policy allows. |
| `official_domain_mismatch` | Final URL host is outside `official_domains` or the redirect chain leaves the expected login host | Stop, record the chain, reject lookalike/phishing clones, repair the entry URL or allow-list. |
| `marketing_false_positive` | Logged-out marketing page shows `Log in`/`Sign up`/`account_circle Login` but lacks authenticated signals | Require multi-signal verification; do not mark success from a marketing header link. |
| `post_login_mismatch` | Login redirects away but success predicate is not observed | Capture authenticated page; repair predicate or route to objective navigator. |
| `timeout` | Tool or step exceeds its deadline | Close session, inspect telemetry, adjust timeout/pace, retry as infra failure. |
| `unsupported` | No solver/capability/policy path exists | Record exact missing capability and hand to capability audit/learning loop. |

## Verification and completion

The batch is complete only when:

- every target has a terminal status and a route spec version;
- every passing target has a canary report with login success evidence, the
  complete REA capture inventory (bridge fields, DOM/storage/meta/links/
  scripts/frames/DOM summary/resource hosts/post-login, selector maps,
  anti-bot verdict, HAR, API/OpenAPI, accessibility, screenshots, telemetry),
  and no secret leakage;
- every failed target has a classified reason (not 'unknown');
- all sessions are closed and profiles cleaned;
- the batch report lists per-target route version, evidence paths, attempts,
  and remaining external blockers.

## Interop

- Calls `autonomous-capability-audit` for runtime requirements.
- Calls `autonomous-challenge-forge` for new/unsolved challenges.
- Calls `autonomous-identity-egress-lattice` for profiles and egress.
- Calls `autonomous-objective-navigator` for post-login goals.
- Calls `autonomous-bulk-scheduler` to run the finished route at scale.
- Feeds `autonomous-capture-learning-loop` with canary and failure evidence.
