---
name: autonomous-capability-audit
description: "Use this skill whenever a target's login surface, anti-bot posture, CAPTCHA families, fingerprint/stealth needs, egress requirements, browser extensions, or interaction timing must be audited and turned into executable runtime configuration before or alongside route work. Trigger for 'capability audit', 'what do we need for this site', 'which proxy/fingerprint/solver/extensions/timing', pre-flight target analysis, or capability-gap discovery. It must inspect live evidence with UC-2-MCP tools and return a machine-readable profile plus explicit unknowns; do not use it to build the full route (use autonomous-multi-target-route-synthesis), repair a failing route (use autonomous-self-healing-route), or forge a specific new solver (use autonomous-challenge-forge)."
metadata:
  mcps: uc
---

# Autonomous capability audit

Derive every runtime requirement for a target from live evidence instead of a
human checklist. The output is executable configuration plus a capability gap
report: fingerprint/stealth policy, isolation policy, egress binding and
bypass rules, challenge families and solver path, extension set and settings,
interaction/timing profile, evidence requirements, and anything that must be
forged or learned.

This skill does not ask a person what to configure. If a requirement cannot be
determined from evidence, record it as an explicit unknown with the exact tool
call needed to resolve it, and continue with a safe default where one exists.

## Full-execution contract

- Execute every phase and sub-phase of this skill; do not finalize with partial work, unfinished checks, or unclassified outcomes.
- Use real tool calls, real targets, real evidence, and real results. Never use mocks, fake data, dummy values, simulations, demo modes, placeholders, TODO markers, or simplified logic.
- When implementing code, write complete modular typed production code with full error handling, retries, validation, persistence, and tests. Prefer Rust for backend, CLI, state, and native helpers; research dependencies and browser-extension APIs through Context7 and live web search before implementation; use maintained Rust GUI frameworks for GUI work and custom free ports after checking availability.
- Update project documentation wherever behavior, configuration, layout, or tests change.
- Work only on authorized targets; redact secrets; close every session and clean profiles.

## Non-negotiable rules

- Audit only authorized targets.
- Never treat an anti-bot verdict as a reason to weaken authorization or
  bypass a control the caller is not allowed to automate.
- Never log credentials, cookies, or solver secrets; record capability names
  and references only.
- Do not modify the host's default network route or global proxy settings.
- Every recommendation must cite the observed signal that produced it.

## Inputs

| Input | Source |
| :--- | :--- |
| Target set | `autonomous-multi-target-route-synthesis` batch or caller input; one or many targets. |
| Baseline evidence | `mcp_uc_capture_page_evidence` with `include_snapshot: true`, `include_html: true`, `include_text: true`, `include_har: true`, `include_api: true`, and `include_openapi: true` (complete REA bridge inventory: selectors, anti-bot verdict, HTML/innerHTML/outerHTML, text, forms, meta, links, scripts, frames, storage, cookie names, DOM summary, resource hosts, post-login) plus native HAR 1.2, API/OpenAPI/GraphQL/WebSocket/SSE artifacts, accessibility tree, screenshots, telemetry. |
| Capability catalogue | `mcp_uc_list_solvers`, `mcp_uc_list_sessions` with `include_config`. |
| Constraints | Allowed egress class, forbidden destinations, concurrency, authorization scope. |

## Tool map

| Tool | Audit use |
| :--- | :--- |
| `mcp_uc_list_solvers` | Enumerate solver extensions, capabilities, host scopes, credentials required, and `uncovered_kinds`. |
| `mcp_uc_list_sessions` | Inspect live sessions, profiles, ports, call counts, and resolved config (`include_config`). |
| `mcp_uc_browser_launch` | Probe a target with a controlled isolated profile, fingerprint flags, proxy, and headless/headful choice. |
| `mcp_uc_browser_stealth` | Probe stealth payload behavior and host exclusions before/after challenges. |
| `mcp_uc_seed_session` | Prepare an isolated profile for probing and read solver package installation state. |
| `mcp_uc_configure_proxy` | Read egress binding, ASN quality, and rotate/validate proxy behavior. |
| `mcp_uc_navigate` | Follow redirects and reach the real login/challenge surface. |
| `mcp_uc_capture_page_evidence` | Read passive anti-bot verdict, selector strategies, forms, storage keys, resource hosts, snapshot, post-login verdict, and optional HAR/API/OpenAPI artifacts. |
| `mcp_uc_capture_network` | Capture redacted HAR 1.2, API endpoint/schema inventory, and OpenAPI 3.1 to establish which API/GraphQL/WebSocket/SSE surfaces the target uses. |
| `mcp_uc_extract_accessibility_tree` | Detect iframes, shadow/ignored nodes, dialog structure, and hidden form steps. |
| `mcp_uc_locate_element` | Test selector resolution tiers and frame paths for each candidate field/control. |
| `mcp_uc_interact_human` | Probe interaction requirements and timing behavior on non-destructive controls when needed. |
| `mcp_uc_resolve_challenge` | Identify challenge families and which resolution paths respond; inspect hints and verdict fields. |
| `mcp_uc_screenshot` | Capture visual evidence of layout, widgets, overlays, and challenge states. |
| `mcp_uc_export_telemetry` | Read tool-call latency, solver statistics, and failure distributions. |
| `mcp_uc_browser_close` | Close every probe session cleanly. |

## Audit procedure

### 1. Establish a controlled probe

1. `mcp_uc_list_sessions` with `include_config` to record resolved Chrome
   binary, profile root, telemetry DB, egress proxy, settings path, and tool
   timeout.
2. `mcp_uc_list_solvers` to capture available solver capabilities, host
   scopes, required secrets, and uncovered kinds.
3. `mcp_uc_seed_session` for a throwaway audit profile; never reuse a real
   account's profile for probing.
4. `mcp_uc_configure_proxy` with the route's candidate egress; read the
   binding and ASN validation report.
5. `mcp_uc_browser_launch` with the audit profile, per-profile fingerprint,
   and the intended headless/headful mode. Record the returned fingerprint and
   `fingerprint_applied` fields.
6. `mcp_uc_navigate` to the target entry URL and record the final URL and
   redirect chain.
7. `mcp_uc_capture_page_evidence` with snapshot, `include_har: true`, `include_api: true`, and `include_openapi: true` enabled; store the record and its network artifacts.
8. `mcp_uc_extract_accessibility_tree` and `mcp_uc_screenshot` for structural
   and visual baselines.
9. `mcp_uc_export_telemetry` to capture baseline latencies.

### 2. Classify the target surface

Derive and record:

- **Login surface:** form count, field types, iframe paths, multi-step flow,
  SSO/OAuth redirects, modal login, passwordless or 2FA steps.
- **Anti-bot surface:** passive verdict, WAF/managed/Turnstile/recaptcha/
  hCaptcha/slider/image-grid/text/OCR signals, risk-block codes, hints from
  `mcp_uc_resolve_challenge` when a challenge is present.
- **Resource surface:** external script/iframe hosts, CDNs, challenge hosts
  that may need `proxy_bypass` or direct egress.
- **State surface:** storage key names, cookies (names only), local/session
  storage indicators, post-login redirect targets.

Use `mcp_uc_locate_element` on each candidate field/control to test whether
explicit selectors, the selector corpus, DOM search, or the REA live selector
map resolves it. Record the winning tier and any frame path; do not assume a
selector works because it appears in HTML.

### 3. Derive fingerprint and stealth policy

Decide from evidence:

- Whether fingerprint patches are needed before navigation or would create a
  risk signal during a challenge.
- Whether to launch with `UC_FINGERPRINT_PATCHES=0` / reduced patches and call
  `mcp_uc_browser_stealth` after the challenge.
- Which `exclude_hosts`, `patch_webgl`, `patch_canvas`, `patch_audio`, and
  `apply_patches` settings the target needs.
- Whether the target checks WebGL/canvas/audio/navigator consistency; probe
  with `mcp_uc_browser_stealth` and record the observed fingerprint payload.
- Headless vs headful requirement; if a challenge renders differently
  headless, choose headful and record why.

Never vary fingerprints between retries of the same account; allocate one
identity per account/attempt in `autonomous-identity-egress-lattice`.

### 4. Derive egress policy

Using `mcp_uc_configure_proxy`, `mcp_uc_browser_launch`, and the challenge
verdict:

- Classify egress requirement: datacenter acceptable, residential required,
  mobile/residential preferred, or unknown.
- If a managed challenge/Turnstile/risk block appears from datacenter egress,
  mark residential egress as required; do not burn attempts on the same ASN.
- Identify hosts needing `proxy_bypass` for direct access.
- Record whether proxy rotation requires a browser relaunch.
- Record expected egress binding fields to verify before each run.

### 5. Derive challenge policy

For each observed or likely challenge family:

1. Record `challenge_stage` from `mcp_uc_capture_page_evidence`: clear,
   page_challenge, inline_form_captcha, inline_or_page_challenge, or
   challenge. Separate page-level widgets/interstitials from a form-inline
   image/text CAPTCHA; mixed page+inline signals follow the page-challenge
   path. Record whether the challenge appears before the form, on the form
   before submit, or after submit.
2. Match against `mcp_uc_list_solvers` capabilities and host scopes.
3. Record the preferred path order returned by `mcp_uc_resolve_challenge`
   (in-browser, OCR, extension, bridge, provider API) and any required key or
   extension secret by name only.
4. Record the expected success signal (token present, widget cleared, verify
   code such as a `T`/`F` code, post-challenge redirect).
5. Record failure codes and their meaning (wrong answer, risk block,
   expired, infrastructure error, unsupported) plus `retry_text` markers for
   OCR/CAPTCHA rejection banners and whether empty readings require a reload.
6. Record submit ownership: whether the solver clicks the form submit control
   (last solver step `submitted: true`) or only fills the answer field, so
   the route knows when to click submit.
7. Record `blocked_text`/blocked-page markers and the egress response when
   `blocked_page.suspected` is true; do not submit credentials on a block
   page.
8. If no solver covers the family, set `capability_gap: challenge` and hand to
   `autonomous-challenge-forge`; record the captured evidence needed for
   forging.

Never treat a slider or widget 'solved' signal as login success; the route
must still observe its multi-signal post-login predicate on the official
domain and reject localized `failure_text` markers and logged-out marketing
homepages.

### 5a. Derive selector and success-predicate policy

- Record explicit selector candidates per field/control and require
  `strict_explicit: true`; a response with `resolved: false`, `fallback:
  true`, `requested_selector`, and `fallback_selector` means the named
  selector failed and the next candidate must be tried.
- For pre-step gates (age/cookie/consent/region), record ordered candidate
  selector lists and optional flags rather than a single selector.
- Record official domain(s) and redirect expectations, and build the success
  predicate from at least two signals (URL/title/visible text/authenticated
  selector/storage/API) with explicit `failure_url_contains` and
  `failure_text` markers, including localized rejection banners.

### 6. Derive extension and configuration policy

- List required browser extensions from solver capabilities and target needs.
- Record each extension's host scope, required settings, credential names
  (never values), and installation state from `mcp_uc_seed_session` /
  `mcp_uc_list_solvers`.
- Record whether the extension must be active only on the challenge host or
  globally, and whether tabs it opens must be pruned (launch metadata reports
  tab pruning/foreground state).
- If an extension is missing or cannot load, record the exact missing
  dependency and whether an alternative solver path exists.

### 7. Derive interaction and timing profile

From tool telemetry and page behavior, produce a profile:

- `typing`: inter-key timing model, WPM range, correction/pause behavior.
- `click`: Bezier/Langevin cursor path settings, pre-click hover/pause.
- `scroll`: fBm scrolling behavior and step size.
- `waits`: navigation readiness, selector wait, post-click settle, redirect
  wait, post-challenge wait, and per-tool timeout.
- `pace`: delay between accounts/attempts; cooldown on risk/rate-limit.
- `retries`: max attempts for challenge, infrastructure, and navigation; never
  exceed policy caps.

Prefer values observed from successful canaries and `mcp_uc_export_telemetry`
distributions over generic defaults.

### 8. Emit executable audit output

Return a machine-readable capability profile and a human-readable summary.
The profile must be directly consumable by the route synthesizer.

```json
{
  "audit_id": "audit-<target>-<timestamp>",
  "targets": ["example.com"],
  "login_surface": {
    "entry_url": "https://example.com/login",
    "forms": 1,
    "frames": [],
    "multi_step": false,
    "fields": [
      {"name": "email", "selector_tiers": ["#email", "input[name=email]"], "frame_path": null},
      {"name": "password", "selector_tiers": ["#password"], "frame_path": null}
    ]
  },
  "anti_bot": {
    "verdict": "clean",
    "families": [],
    "challenge_stage": "clear",
    "blocked_page_signals": [],
    "risk_codes": [],
    "notes": []
  },
  "selector_policy": {
    "strict_explicit": true,
    "fallback_action": "try_next_candidate",
    "pre_steps_candidates": []
  },
  "success_policy": {
    "official_domains": ["example.com"],
    "min_signals": 2,
    "failure_url_contains": ["/login"],
    "failure_text": [],
    "marketing_false_positive_guard": true
  },
  "identity": {
    "isolation": "per-account",
    "fingerprint": "per-profile",
    "stealth_timing": "after-challenge",
    "exclude_hosts": [],
    "headless": true
  },
  "egress": {
    "class": "residential",
    "mode": "static",
    "proxy_bypass": [],
    "relaunch_on_rotate": true
  },
  "challenges": [
    {
      "family": "slider",
      "stage": "page_challenge",
      "solver": "inpainting-slider",
      "success_signal": "widget-cleared",
      "failure_codes": {"T001": "cleared", "F015": "rejected", "F001": "risk_block"},
      "max_attempts": 2,
      "fallback": "refresh"
    },
    {
      "family": "image_text",
      "stage": "inline_form_captcha",
      "solver": "captcha-helper",
      "submit_owner": "solver_or_route_if_not_submitted",
      "retry_text": ["incorrect", "invalid", "captcha was incorrect"],
      "on_no_reading": "reload_and_retry",
      "max_attempts": 2
    }
  ],
  "extensions": [{"name": "example-solver", "scope": ["captcha.example"], "configured": true}],
  "interaction": {
    "typing_wpm": [90, 130],
    "click_path": "bezier+langevin",
    "waits_ms": {"selector": 5000, "post_click": 1500, "post_challenge": 2500},
    "pace_secs": 30
  },
  "evidence_requirements": ["login_form", "live_map", "challenge_verdict", "html", "innerHTML", "outerHTML", "visible_text", "forms", "meta", "links", "scripts", "frames", "storage", "cookie_names", "dom_summary", "resource_hosts", "post_login", "har", "api_openapi", "accessibility_tree", "screenshot", "telemetry"],
  "capability_gaps": [],
  "unknowns": []
}
```

## Decision matrix

| Observed signal | Capability decision |
| :--- | :--- |
| Clean form, no challenge, datacenter egress works | Basic isolated profile; fingerprint stealth per policy; no residential requirement. |
| Managed challenge or Turnstile verdict | Residential/mobile egress required; solve/verify path recorded; no repeated datacenter retries. |
| `blocked_page.suspected` or `blocked_text` marker | Classify egress/risk block before credential submit; rotate/cooldown; do not record a selector or credential failure. |
| Image-grid challenge | Extension first; if no token, vision/coordinate fallback path. |
| Slider widget | Solver extension + trusted pointer path; verify code must be read; expect XTest/CDP behavior. |
| Text/OCR captcha | Record `challenge_stage`; for `inline_form_captcha` type credentials first, solve pre-submit, reload on no reading/rejection, and click submit only if the solver did not. |
| Logged-out marketing homepage | Require multi-signal authenticated proof on the official domain; do not treat `Log in`/`Sign up`/`account_circle Login` as success. |
| Challenge family not in `mcp_uc_list_solvers` | Set `capability_gap: challenge`; hand to `autonomous-challenge-forge`. |
| Selector resolves only through REA live map or DOM search | Record exact tier/frame path; do not assume explicit selector works. |
| Canvas/WebGL perturbation appears as risk signal | Defer stealth patches until after challenge; record launch flags. |
| Target rate-limits/risk-blocks across accounts | Increase pace, cooldown, and egress isolation; do not loop aggressively. |

## Failure and gap reporting

Every audit ends with explicit lists:

- `capability_gaps`: missing solver, missing extension, unsupported challenge,
  unavailable egress class, missing OCR dependency, missing API key reference.
- `unknowns`: questions evidence could not answer, with the exact next tool
  call or probe that would answer them.
- `blocked`: authorization or external dependency that prevents progress.

Do not hide gaps behind generic settings. A gap must be actionable.

## Verification

- All probe sessions closed with `mcp_uc_browser_close`.
- The capability profile parses as JSON and contains every field required by
  the route synthesizer.
- Every recommendation has an observed signal or an explicit unknown.
- No secrets appear in the profile, screenshots, or report.
- Re-running the audit on the same target produces the same profile unless a
  live signal changed; record version and timestamp.

## Interop

- Invoked by `autonomous-multi-target-route-synthesis`.
- Sends challenge gaps to `autonomous-challenge-forge`.
- Sends identity/egress requirements to `autonomous-identity-egress-lattice`.
- Sends evidence/training samples to `autonomous-capture-learning-loop`.
- Sends timing/interaction profiles to the route spec and scheduler.
