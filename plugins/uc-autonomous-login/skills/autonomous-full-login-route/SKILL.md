---
name: autonomous-full-login-route
description: "Use this skill whenever the user asks for a full login route, complete login automation, an end-to-end UC-2-MCP login flow from scratch, or a production login route covering mapping, analysis, capability audit, implementation, full REA evidence capture, verification, channel-agnostic delivery, and deployment for one or more websites. It runs the complete A-Z pipeline autonomously, resolves targets/credentials/delivery from environment variables or configuration first, uses a user-friendly intake menu only as an interactive fallback when inputs are missing, captures complete REA bundles including HTML/innerHTML/outerHTML by default, and never stops at a partial plan or placeholder implementation. This is the user-facing entry point for a full login route request; for only the lower-level route-synthesis sub-step without the full intake/deployment pipeline, use autonomous-multi-target-route-synthesis."
metadata:
  mcps: uc
---

# Autonomous full login route

Build and deliver a complete, production-ready login route from scratch using
UC-2-MCP and its available tools. The skill owns the whole pipeline from target
intake through deployment:

intake -> full mapping -> analysis -> capability audit -> route development
from A to Z -> canary verification -> repair until complete -> evidence and
delivery -> deployment and documentation.

This skill is the user-facing orchestrator. It must execute every phase and
sub-phase to completion in one run. It must not stop after a plan, a partial
route, a single-target proof, or a description of missing work.

## Full-execution contract

- Complete every phase and sub-phase; do not finalize with unfinished work.
- Use real tool calls, real target pages, real credentials, real evidence, and
  real test results. Never use mocks, fake data, generated dummy values,
  simulations, demo modes, placeholders, `TODO` markers, or simplified logic.
- When the skill requires code, write complete, modular, typed, production
  code with full error handling, retries, validation, persistence, and tests.
  Prefer Rust for backend, CLI, queue, state, and native helper components.
  Use current Chrome Manifest V3 APIs for Chrome extensions. Choose maintained
  Rust GUI frameworks for any GUI work. Use custom free ports after checking
  availability; never use common default ports.
- Research every new dependency or browser-extension API through Context7 and
  live web search before implementation. Do not rely on training-history API
  details.
- Update the project documentation wherever behavior, configuration, layout,
  or tests change. Reuse existing project crates, helpers, schemas, and
  conventions instead of duplicating them.
- Work only on authorized targets. Never log, caption, store, or commit
  passwords, cookies, tokens, or full credential lines. Redact evidence.
- Close every browser session and clean temporary profiles after each attempt.

## Phase 0 - Intake

Resolve targets and credentials autonomously first from the user request,
environment variables, or project configuration: `UC_ROUTE_TARGETS`
(comma-separated URLs/domains or a file path), `UC_ROUTE_CREDENTIALS_SOURCE`
(configured credential source id), and the `UC_INTAKE_*` source variables.
If they are resolved, continue without asking.

Only if no target is configured and the run is interactive, ask one
user-friendly menu question with these choices:

1. One website URL or domain.
2. A list of websites, domains, or URLs.
3. A CSV/JSON/text file containing targets or target+credential rows.
4. Use targets discovered from the configured project/environment sources.

In the same interactive intake question, ask whether the user will provide
valid test credentials up front, with these choices:

1. Yes - provide credentials through the configured secure source or file
   reference.
2. No - discover credentials from configured sources.
3. Not needed for mapping; defer authentication to the route runtime.

In an unattended run with no configured target or credential source, record
`route_inputs_unconfigured` with the missing variable names and stop only
that target/route path instead of waiting for human input.

Resolve the delivery channel autonomously first from environment variables or
project configuration: `UC_DELIVERY_CHANNEL`, `UC_DELIVERY_ADAPTER`,
`UC_DELIVERY_DESTINATION`, `UC_DELIVERY_ALLOWED`, `UC_DELIVERY_FORBIDDEN`,
`UC_DELIVERY_PIN_POLICY`, `UC_DELIVERY_RETRY_CAP`, and `UC_DELIVERY_MODE`
(see `autonomous-evidence-delivery`). If the request explicitly names a
channel/destination, use it. Never default to Telegram or any other channel.

If none of those exists and the run is interactive (or `UC_DELIVERY_MODE=ask`),
ask one user-friendly menu question with these choices:

1. Existing configured project channel/adapter.
2. Direct-message/chat platform (choose the connected adapter, for example
   Telegram, Slack, Discord, Teams, or another chat MCP/API).
3. Email.
4. Webhook or HTTP API endpoint.
5. Cloud/object storage (S3-compatible, GCS, Azure Blob, Drive, or another
   configured store).
6. Local filesystem, artifact directory, or shared workspace path.
7. No external delivery; return artifact paths and the report only.

In an unattended run with no configured channel, record
`delivery_unconfigured`, keep the artifact paths, and continue the route
instead of waiting for human input. Record the selected channel, destination,
adapter tool names, and verification method in the route contract.

Do not ask the user to choose selectors, timing, fingerprinting, stealth,
proxy, extensions, or captcha strategy; UC-2-MCP tools must determine those.
After intake, proceed autonomously.

Normalize every target into a batch model. A single target is a batch of one;
a list, CSV column, or target+credential table is a batch of many. Preserve
target-to-credential association and deduplicate by normalized hostname and
entry path.

## UC-2-MCP tool map

| Tool | Required use |
| :--- | :--- |
| `mcp_uc_list_solvers` | Discover solver extensions, capabilities, host scopes, required secrets, and uncovered challenge kinds. |
| `mcp_uc_list_sessions` | Inspect live sessions, profiles, ports, and resolved configuration; detect leaks. |
| `mcp_uc_seed_session` | Prepare an isolated profile and install/configure solver packages. |
| `mcp_uc_configure_proxy` | Bind, validate, and rotate egress; inspect ASN/binding reports. |
| `mcp_uc_browser_launch` | Launch isolated Chrome with per-profile fingerprint, proxy, extensions, and CDP session. |
| `mcp_uc_browser_stealth` | Apply or defer stealth payload according to challenge risk. |
| `mcp_uc_navigate` | Traverse entry, login, redirect, challenge, and post-login pages. |
| `mcp_uc_capture_page_evidence` | Capture REA selectors, passive anti-bot verdict with `challenge_stage` (clear/page/inline/generic) and `blocked_page` diagnostic, snapshot, forms, storage keys, resource hosts, post-login verdict, and optional HAR/API/OpenAPI artifacts. |
| `mcp_uc_capture_network` | Capture redacted HAR 1.2, API endpoint/schema inventory, and OpenAPI 3.1 across login and post-login routes. |
| `mcp_uc_extract_accessibility_tree` | Read page structure, iframes, dialogs, and hidden/ignored nodes. |
| `mcp_uc_locate_element` | Resolve fields and controls through explicit selector, selector corpus, DOM search, and REA live map; keep `strict_explicit: true` so an explicit selector mismatch returns `resolved: false`, `fallback: true`, `requested_selector`, and `fallback_selector` instead of silently using a different element. |
| `mcp_uc_interact_human` | Type, click, scroll, and submit with human-shaped cursor and keystroke dynamics. |
| `mcp_uc_resolve_challenge` | Detect, attempt, and verify challenge resolution; inspect path, verdict, hint, and codes. |
| `mcp_uc_screenshot` | Capture visual evidence for mapping, challenge states, and post-login proof. |
| `mcp_uc_export_telemetry` | Export tool-call and solver statistics for analysis and verification. |
| `mcp_uc_browser_close` | Close sessions and release resources. |

## Phase 1 - Full mapping

For every target, with an isolated identity and egress:

1. `mcp_uc_list_solvers` and `mcp_uc_list_sessions` to record available
   capabilities and verify no stale session/profile is reused.
2. `mcp_uc_seed_session` for a unique profile.
3. `mcp_uc_configure_proxy` and record the egress binding and ASN quality.
4. `mcp_uc_browser_launch` with the isolated profile, per-profile fingerprint,
   and configured extensions.
5. `mcp_uc_navigate` to the entry URL and record redirects.
6. `mcp_uc_capture_page_evidence` with `include_snapshot: true`,
   `include_html: true`, `include_text: true`, `include_har: true`,
   `include_api: true`, and `include_openapi: true`; record the complete REA
   bridge response (login_form fields/selectors, challenge verdict,
   `challenge_stage`, `blocked_page`, live_map, snapshot
   html/innerHTML/outerHTML/lengths/truncation/hash, text/lengths/truncation,
   forms, meta, links, scripts, frames, storage keys/sizes, cookie names, DOM
   summary, resource hosts, post_login) plus native HAR 1.2 and
   API/OpenAPI/GraphQL/WebSocket/SSE artifacts. Do not rely on screenshot-only
   capture.
7. `mcp_uc_extract_accessibility_tree` and `mcp_uc_locate_element` for every
   candidate field/control with `strict_explicit: true`; record selector tier,
   frame path, `requested_selector`, `fallback_selector`, and `fallback` so a
   lookalike fallback is never mistaken for the named element. For pre-steps
   (age/cookie/consent/region gates), record an ordered candidate selector list
   and try each candidate until one resolves; keep the fallback metadata for
   every candidate.
8. `mcp_uc_screenshot` for viewport and full-page baseline visual evidence as
   part of the complete REA bundle, never as the only artifact.
9. Explore non-destructive navigation paths to map multi-step login, SSO,
   modal login, password reset, MFA, challenge pages, and post-login landing
   pages.
10. `mcp_uc_export_telemetry` for the mapping session.

Map every target completely:

- entry URL, full redirect chain, official login host, and any cross-domain
  login handoff; record the expected official domain(s) and reject lookalike
  or phishing clones;
- `challenge_stage` and `blocked_page` signals for the entry and login pages:
  a `page_challenge` is cleared before locating the form, an
  `inline_form_captcha` is answered on the form after credentials are typed,
  and a suspected egress/risk block is classified before any credential submit;
- login form count, fields, submit controls, iframe paths, shadow/ignored nodes;
- multi-step order, modal/overlay behavior, SSO/OAuth paths, MFA/passwordless
  steps, password reset links;
- challenge families, widget signatures, verdict/code fields, hints;
- resource hosts and hosts needing bypass or direct egress;
- storage key names and post-login URL/title/text/selector indicators;
- complete REA capture inventory: login-form/live selector maps, passive
  anti-bot verdict, HTML/innerHTML/outerHTML/lengths/hash/truncation, visible
  text/lengths/truncation, forms, meta, links, scripts, frames, storage
  keys/sizes, cookie names, DOM summary, resource hosts, post-login verdict,
  HAR, API/OpenAPI artifacts, accessibility tree, screenshots, and telemetry;
- selector stability across two captures and every candidate tier;
- authenticated navigation graph for post-login objective mapping.

Do not stop at the first login page. If authentication is available, capture
the post-login surface and the pages needed by the objective.

## Phase 2 - Analyze the map

Produce a structured target analysis before writing route code:

- state machine of navigation and authentication transitions;
- ordered action plan for each target and shared template;
- selector tiers with frame paths, strict explicit-selector policy, and
  fallback order; pre-step gates as ordered candidate selector lists;
- observable success predicate for login and for any post-login objective,
  built from multiple independent signals (URL/redirect, title, visible text,
  authenticated selector, storage/cookie names, API state) with explicit
  `failure_url_contains` and `failure_text` markers, including localized
  rejection banners; never treat a logged-out marketing homepage's
  `Log in`/`Sign up`/`account_circle Login` links as authenticated proof;
- challenge census with `challenge_stage`, families, host scopes, solver
  candidates, verdict semantics, page-challenge vs inline-form-captcha vs
  post-submit-challenge handling, solver submit ownership, OCR unreadable/
  misread retry and reload policy, `retry_text` markers, attempt caps,
  refresh/retry policy;
- identity/isolation requirements per account;
- egress requirements per target and bypass hosts;
- timing, wait, mouse, typing, and scroll profiles derived from telemetry;
- extension requirements and configuration;
- risk indicators, unknowns, and capability gaps;
- evidence and delivery contract.

Do not fill unknowns with assumptions. Resolve them with additional UC-2-MCP
probes or record the exact missing capability.

## Phase 3 - Capability audit

Derive executable runtime configuration for every distinct target/template:

- **Fingerprinting:** per-profile device fingerprint policy, launch flags,
  WebGL/canvas/audio patch policy, stealth timing before vs after challenge,
  host exclusions, headless vs headful decision.
- **Isolation:** unique profile/session/fingerprint/egress lease per account
  attempt, cleanup, concurrency, stale-session recovery.
- **Residential proxy egress:** datacenter vs residential/mobile requirement,
  static vs rotating binding, ASN validation, bypass list, relaunch on
  rotation, cooldown on blocks.
- **CAPTCHA handling:** challenge families and `challenge_stage`, solver
  capability match from `mcp_uc_list_solvers`, solver priority/order, required
  secret references, success signals, failure codes, submit ownership (does
  the solver click submit or only fill the answer field), OCR unreadable/
  rejected retry policy with form reload and `retry_text` markers,
  post-submit challenge handling, retry/refresh policy.
- **Stealth features:** navigator/WebGL/canvas/audio patches, host exclusions,
  post-challenge application, tab pruning, foreground behavior.
- **Human interaction profile:** Bezier cursor path, Langevin micro-tremor,
  Gaussian WPM typing range, fBm scrolling, pre-click/typing pauses, per-step
  timings and timeouts.
- **Chrome extensions:** required solver/capture extensions, host scopes,
  storage configuration, popup-driven configuration requirements, extension
  loading through `mcp_uc_browser_launch`, missing extension dependencies.
- **Unseen captcha / reinforcement-learning need:** unknown or unsupported
  family, missing verdict semantics, insufficient solver coverage, or
  candidate strategy changes that require the learning loop.

If the audit finds a new/unsupported challenge, invoke the challenge-forging
and captcha-extension-forging skills; if it finds interaction or solver
strategy uncertainty, invoke the reinforcement-learning skill. Do not proceed
with a guessed solver.

## Phase 4 - Develop the route from A to Z

Implement the complete route using the project's existing architecture and
conventions:

1. **Route definition:** target batch model, per-target spec, shared template
   and overrides, entry URLs, official domain/redirect rules, ordered pre-step
   candidate selector lists, strict explicit-selector policy, steps, selector
   tiers, waits, challenge policy (page challenge, inline form CAPTCHA,
   post-submit challenge, retries/reloads, `retry_text`), multi-signal success
   predicate with `failure_url_contains` and `failure_text`, blocked-page
   markers, post-login objective, evidence/delivery contract, failure taxonomy.
2. **Runtime implementation:** isolated identity/egress acquisition, browser
   launch, navigation, human-shaped interaction, challenge orchestration,
   post-login navigation, complete REA evidence capture (all bridge fields
   including `challenge_stage` and `blocked_page`, plus full-spectrum HAR,
   API/OpenAPI, DOM/storage, selector maps, anti-bot verdict, accessibility,
   screenshots, telemetry), report writing, cleanup. Prefer Rust for the runtime, queue,
   state store, and CLI. Use complete error handling and retries; never
   simplify. Never mark a run successful when a required evidence artifact is
   missing, truncated, or undelivered.
   - Use `strict_explicit: true` on `mcp_uc_locate_element`; on `resolved:
     false` with `fallback: true`, record `requested_selector` and
     `fallback_selector` and try the next candidate instead of typing or
     clicking the fallback.
   - Before touching the form, capture evidence and branch on
     `challenge_stage`: clear -> proceed; page_challenge -> resolve and wait
     until clear before locating fields; inline_form_captcha -> type
     credentials first, then solve the form's own CAPTCHA; inline_or_page_challenge
     -> capture the form/snapshot to distinguish the stage; challenge -> inspect
     evidence before solving. Check `blocked_page.suspected` and configured
     `blocked_text` before credential submit; rotate egress and cool down on a
     block instead of submitting.
   - For an inline form CAPTCHA, run credentials -> solve -> submit. Detect
     whether the solver already submitted (last solver step reports
     `submitted`); click submit only when it did not. On no reading or a
     rejection/retry marker, reload the login page for a fresh challenge and
     retry up to the configured attempts; do not reuse an unreadable image.
   - After submit, capture evidence again: handle a post-submit challenge
     (hCaptcha/Turnstile/reCAPTCHA) before evaluating success, then require
     multi-signal post-login verification on the official domain. Do not accept
     a marketing homepage as success just because it shows `Log in`, `Sign up`,
     or `account_circle Login`.
3. **Chrome extensions:** verify/install/configure existing extensions; if a
   new solver extension is required, implement it through the extension-forging
   skill and register it in the existing solver catalog.
4. **Credential handling:** read credentials only from configured secret
   sources; keep references in queue/report records; never embed secrets in
   code, logs, screenshots, or evidence.
5. **State and persistence:** durable queue/attempt model when running bulk or
   continuously; per-attempt reports, evidence paths, telemetry, and delivery
   status; stale-claim recovery and idempotent writes.
6. **Worker/service packaging:** entrypoint, configuration, environment
   contract, single-instance lock, service/worker supervision, heartbeat and
   watchdog, isolated child attempts with hard timeout, stale-claim recovery,
   graceful shutdown, cleanup hooks, backups before schema/reset operations,
   rollback, health probe, and deployment instructions when the route runs as
   a service. Wire any existing credential pipeline into the durable queue
   without breaking it.
7. **Documentation:** update the project's README, deployment guide, layout,
   configuration table, limitations, and tests for every added file, flag,
   environment variable, or behavior.

When implementing native helpers, CLIs, or services, prefer Rust and use
current maintained crates; research dependencies through Context7 and live web
search before choosing versions. For GUI components, choose a maintained Rust
GUI framework appropriate to the task. For Chrome extension code, use current
Manifest V3 patterns verified through Context7 and live Chrome documentation.

## Phase 5 - Verification and repair

For every target/account in the batch:

1. Run a canary through the real UC-2-MCP tools with a fresh isolated profile.
2. Capture the post-login predicate and complete REA inventory at the
   authenticated landing and objective states: `mcp_uc_capture_page_evidence`
   with `include_snapshot: true`, `include_html: true`, and
   `include_text: true`; `mcp_uc_extract_accessibility_tree`;
   `mcp_uc_screenshot` (viewport and full-page); and
   `mcp_uc_export_telemetry`. The bundle must include login-form/live selector
   maps, passive anti-bot verdict, HTML/innerHTML/outerHTML/lengths/hash/
   truncation, visible text/lengths/truncation, forms, meta, links, scripts,
   frames, storage keys/sizes, cookie names, DOM summary, resource hosts,
   post-login verdict, HAR, API/OpenAPI artifacts, accessibility tree,
   screenshots, and telemetry. If a required artifact is missing or truncated,
   classify `capture_incomplete` and repair/requeue rather than marking success.
3. Classify every failure as selector drift, flow drift, challenge failure,
   inline-form-CAPTCHA misclassification, unsupported challenge, credential
   rejection, egress/risk block, official-domain/redirect mismatch, marketing-
   homepage false positive, post-login predicate mismatch, timeout, or upstream
   outage.
4. Apply the smallest route/runtime fix for the classified failure; never
   weaken the route to hide a credential rejection.
5. Re-run the canary and a shared-template regression check.
6. Repeat until every target is terminal: passed, credential-rejected with
   evidence, unsupported with capability gap, or blocked by a specific external
   dependency.

A single passing target never stands in for the rest of the batch. Every
target must have its own canary proof or explicit classified outcome.

## Phase 6 - Evidence, delivery, and deployment

- Write a structured route report per target: target, route version, runtime
  profile, attempts, outcome, failure class, evidence paths, telemetry path,
  duration, delivery status, `challenge_stage` handling, strict selector
  verification (`requested_selector`, resolved selector, `fallback`/`tier`),
  `blocked_page`/`blocked_text` signals, official-domain/redirect chain,
  multi-signal post-login verification and `failure_text` markers, solver
  submit ownership, and OCR attempts/reloads/`retry_text` markers.
- Deliver complete success evidence bundles and final-failure alerts through
  the selected channel adapter according to the configured destination policy;
  verify landing and pin state when supported; block forbidden destinations.
  Never default to Telegram or claim full delivery when only a report/link was
  transferred.
- If bulk or continuous operation is requested, deploy through the durable
  queue/scheduler with single-instance lock, isolated child attempts, hard
  timeout, heartbeat/watchdog, retries, cooldowns, stale-claim recovery,
  backup/rollback, cleanup, and recovery.
- Verify service health, queue state, logs, evidence retention, and delivery
  status through the selected channel adapter before declaring completion.
- Close all sessions, remove temporary profiles, and confirm no secrets exist
  in reports, logs, or committed files.

## Failure taxonomy and recovery

| Class | Required response |
| :--- | :--- |
| Selector missing or wrong node | Re-capture evidence/accessibility tree; update selector tiers/frame path; keep `strict_explicit: true`; canary. |
| Flow/redirect/modal change | Update route state machine and waits; canary; check shared templates. |
| Challenge unsupported or failing | Capture full evidence including `challenge_stage`; forge solver/extension; register it; retry within cap. |
| Inline form CAPTCHA treated as page challenge | Re-capture evidence; follow `challenge_stage`; type credentials first, solve pre-submit, click submit only if solver did not submit. |
| OCR unreadable/misread or CAPTCHA rejected | Reload the login page for a fresh instance, retry up to `attempts`, use `retry_text` markers, and verify the answer was submitted. |
| Credential rejected after challenge cleared | Mark credential rejected; do not change route or rotate identity to retry it. |
| Egress/ASN/risk block | Confirm `blocked_page`/`blocked_text`; apply cooldown and fresh identity/egress policy; do not hammer. |
| Official-domain or redirect mismatch | Stop, record observed host/redirect chain, reject lookalike/phishing clone, and repair the entry URL or domain allow-list. |
| Marketing homepage treated as login success | Require multi-signal authenticated predicate; reject logged-out `Log in`/`Sign up`/`account_circle Login` false positives. |
| Post-login objective missing | Re-map authenticated navigation; update predicate or objective path. |
| Required REA evidence missing/truncated | Raise capture limits or re-capture; record unavailable fields; requeue instead of marking success. |
| Delivery channel missing/unavailable | Resolve from environment/config first; use interactive menu only when available; in unattended mode record `delivery_unconfigured` and continue; report exact missing adapter/permission; do not silently substitute another channel. |
| Delivery verification failed | Record sent/unverified or failed; retry within policy; requeue when delivery is required. |
| Timeout or worker crash | Close/clean session; backoff; retry as infrastructure failure without consuming credential attempt. |
| Missing dependency or extension | Record exact dependency; research/install via current docs; do not fake a solve. |
| Upstream outage | Backoff and report; do not rewrite route logic. |

## Completion criteria

The route is complete only when all of the following are true:

- every phase above has been executed, not just planned;
- every target in the batch has a terminal status with evidence;
- every route step uses real UC-2-MCP tools and real observed data;
- explicit selectors were verified with `strict_explicit: true`, challenge
  stages were handled according to `challenge_stage`, blocked-page signals were
  classified before credential submit, and every success was proven by
  multi-signal verification on the official domain;
- every successful target has the complete REA capture inventory (bridge
  fields, DOM/storage/meta/links/scripts/frames/DOM summary/resource hosts/
  post-login, selector maps, anti-bot verdict, HAR, API/OpenAPI, accessibility,
  screenshots, telemetry) and verified delivery through the selected channel,
  or an explicit unavailable/undelivered record with reason;
- all challenge, identity, egress, extension, timing, and post-login
  requirements are implemented;
- tests/canaries pass or failures are explicitly classified with blockers;
- code is production-ready, modular, complete, and documented;
- no mocks, fake data, placeholders, TODO markers, or simplified logic exist;
- all sessions/profiles are cleaned and no secrets leaked;
- documentation and deployment artifacts match the implementation.

## Interop

This skill orchestrates the sibling skills: capability audit, challenge forge,
self-healing route, identity/egress lattice, capture learning loop, objective
navigator, bulk scheduler, evidence delivery, credential intake, full REA
capture, reinforcement learning, and captcha extension forge. Use their full
procedures; do not shortcut them.
