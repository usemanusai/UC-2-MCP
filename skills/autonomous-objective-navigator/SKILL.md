---
name: autonomous-objective-navigator
description: "Use this skill whenever authentication succeeds but the real goal is post-login: reaching a page/state (account, billing, settings, export), extracting data, completing an authorized account action, or capturing and delivering post-login evidence. Trigger for 'after login navigate to...', 'capture the post-login page', 'redirect and capture the objective page', 'export HTML/innerHTML/outerHTML', 'capture HAR/API/OpenAPI/DOM/storage', 'login works but route stops at dashboard', or 'verify the post-login objective'. It confirms authentication, discovers paths, handles modals/challenges, verifies an observable predicate, extracts declared fields, captures the complete REA inventory at landing and objective states (HTML/DOM/storage, selectors, anti-bot, HAR, API/OpenAPI, accessibility, screenshots, telemetry), and delivers through the selected channel; do not use it for login flow (use autonomous-multi-target-route-synthesis) or route repair (use autonomous-self-healing-route)."
metadata:
  mcps: uc
---

# Autonomous objective navigator

Complete the post-login objective without a human pointing at links. After
login, discover the authenticated surface, plan a path to the requested
objective (account page, billing, settings, API keys, data export, etc.),
navigate there, verify the observable goal state, capture the complete REA
evidence bundle, deliver it through the selected delivery channel, and retry
alternate paths when the expected state is missing.

The objective must be expressed as an observable predicate. 'Logged in' is
not enough when the task asks for a specific page, data, or action.

## Full-execution contract

- Execute every phase and sub-phase of this skill; do not finalize with partial work, unfinished checks, or unclassified outcomes.
- Use real tool calls, real targets, real evidence, and real results. Never use mocks, fake data, dummy values, simulations, demo modes, placeholders, TODO markers, or simplified logic.
- When implementing code, write complete modular typed production code with full error handling, retries, validation, persistence, and tests. Prefer Rust for backend, CLI, state, and native helpers; research dependencies and browser-extension APIs through Context7 and live web search before implementation; use maintained Rust GUI frameworks for GUI work and custom free ports after checking availability.
- Update project documentation wherever behavior, configuration, layout, or tests change.
- Work only on authorized targets; redact secrets; close every session and clean profiles.

## Non-negotiable rules

- Work only within authorized targets and scope.
- Do not extract or store secrets beyond the explicit objective; redact
  credentials/tokens in reports.
- Do not take irreversible account actions (payments, deletions, key
  rotation, invites) unless the caller explicitly requested them and policy
  allows.
- Verify objective completion from page/DOM/visual evidence; never claim a
  page was reached without proof.
- Never capture only a screenshot by default. Capture the complete REA
  capture inventory from `autonomous-rea-full-capture` for the authenticated
  landing state and the reached objective state: HTML (innerHTML/outerHTML/
  lengths/truncation/hash), visible text (lengths/truncation), forms, meta,
  links, scripts, frames, storage keys/sizes, cookie names, DOM summary,
  resource hosts, post-login verdict, login-form/live selector maps, passive
  anti-bot verdict, HAR, API/OpenAPI artifacts, accessibility tree,
  viewport/full-page screenshots, and telemetry.
- Never assume a delivery channel. Resolve it from environment variables or
  project configuration first; use the channel menu only as an optional
  interactive fallback when nothing is configured and a human is present. In
  unattended runs with no channel configured, record `delivery_unconfigured`
  instead of blocking.
- Never hardcode a target URL, path, site name, or chat destination in the
  skill logic. Use the declared objective predicate and configured channel.
- Close sessions when finished.

## Inputs

| Input | Source |
| :--- | :--- |
| Authenticated session | Route/session id from login flow; session must already be verified by the login predicate. |
| Objective | Natural-language goal or structured predicate: target page name/URL pattern, visible text, element selector, extracted fields, or action. |
| Capability profile | Egress/fingerprint/challenge policy from `autonomous-capability-audit`. |
| Evidence requirements | Full REA capture bundle by default; screenshot-only is allowed only when the caller explicitly requests it. |
| Delivery channel | Environment variables (`UC_DELIVERY_CHANNEL`, `UC_DELIVERY_ADAPTER`, `UC_DELIVERY_DESTINATION`), project configuration, explicit request, or the optional interactive fallback menu in `autonomous-evidence-delivery`. |

## Tool map

| Tool | Navigator role |
| :--- | :--- |
| `mcp_uc_capture_page_evidence` | Discover post-login verdict, login-form selectors, passive anti-bot verdict, live selector map, and page state. Set `include_snapshot: true`, `include_html: true`, `include_text: true`, `include_har: true`, `include_api: true`, and `include_openapi: true`; capture all bridge fields (login_form, challenge, live_map, snapshot.html/text/forms/meta/links/scripts/frames/storage/cookie_names/dom/resource_hosts/post_login, html_truncated/html_sha256) plus the native `har`, `api`, `openapi`, `network_summary`, and `body_capture` fields. |
| `mcp_uc_capture_network` | Capture the live session's redacted HAR 1.2, API endpoint/schema inventory, and OpenAPI 3.1 at the landing and objective states; use `output_dir` to persist `har.json`/`api.json`/`openapi.json` and `reset: true` only after the state is captured. |
| `mcp_uc_extract_accessibility_tree` | Capture the full accessibility node graph and understand navigation landmarks, menus, dialogs, and hidden/ignored nodes. |
| `mcp_uc_locate_element` | Resolve candidate links/buttons/fields across frames and selector tiers. |
| `mcp_uc_interact_human` | Click/type/scroll through navigation, menus, modals, search, and extraction flows. |
| `mcp_uc_navigate` | Follow direct URLs and redirects when a path is known. |
| `mcp_uc_resolve_challenge` | Clear a challenge that appears after login or on the objective page. |
| `mcp_uc_screenshot` | Capture viewport and full-page visual proof of the authenticated landing and reached objective as part of the bundle. |
| `mcp_uc_export_telemetry` | Record navigation steps, timings, and failures for the capture bundle. |
| `mcp_uc_list_sessions` | Confirm the session/profile is the intended one before acting. |
| `mcp_uc_browser_close` | Close the session after the objective or terminal failure. |

## Objective contract

Before navigating, define the success predicate. Use target-agnostic
placeholders, never a site-specific path.

```json
{
  "objective_id": "obj-<target>-<timestamp>",
  "goal": "<reach-objective-and-capture-evidence>",
  "success_predicate": {
    "any_of": [
      {"url_contains": "<objective-path-pattern>"},
      {"visible_text": "<objective-marker-text>"},
      {"selector": "[data-testid=<objective-marker>]"}
    ],
    "all_of": [
      {"authenticated": true},
      {"url_not_contains": "<login-path-pattern>"}
    ]
  },
  "extract": [
    {"name": "<field-name>", "from": "text-or-selector", "selector": null}
  ],
  "evidence": [
    "full_rea_capture",
    "login_form",
    "live_map",
    "challenge_verdict",
    "html",
    "innerHTML",
    "outerHTML",
    "visible_text",
    "forms",
    "meta",
    "links",
    "scripts",
    "frames",
    "storage",
    "cookie_names",
    "dom_summary",
    "resource_hosts",
    "post_login",
    "har",
    "api_openapi",
    "accessibility_tree",
    "screenshots",
    "telemetry"
  ],
  "delivery": {"channel": "<selected-channel>", "destination": "<approved-destination>"},
  "allowed_actions": ["navigate", "click", "scroll", "type"],
  "forbidden_actions": ["purchase", "delete", "rotate-key"]
}
```

If the caller's goal is vague, derive the most likely observable predicate
from the authenticated navigation/snapshot; record the interpretation and
confidence rather than asking a human to pick a selector.

## Navigation loop

### 1. Confirm authenticated state and capture the landing bundle

- `mcp_uc_capture_page_evidence` with `include_snapshot: true`,
  `include_html: true`, `include_text: true`, `include_har: true`,
  `include_api: true`, and `include_openapi: true`.
- Confirm authentication with multiple independent signals on the official
  domain: final URL/redirect chain, `post_login.authenticated` and
  `post_login.signals`, absence of `has_password_field`, authenticated
  selector/storage/API state, and no configured `failure_text` marker.
- Reject logged-out marketing-homepage false positives: visible `Log in`,
  `Sign up`, or `account_circle Login` links alone are not proof of login.
- Read `challenge_stage`; if it is a page challenge or post-login challenge,
  resolve and re-capture before treating the state as authenticated. If the
  final host is not the official domain, stop and classify a domain/redirect
  or phishing-clone mismatch.
- If still on login/challenge, return to the login route; do not navigate
  from an unauthenticated state.
- Capture the complete REA landing bundle using the full inventory in
  `autonomous-rea-full-capture`: login-form/live-selector maps, passive
  anti-bot verdict with `challenge_stage` and `blocked_page`, strict explicit
  selector results, HTML/innerHTML/outerHTML/lengths/hash/truncation, visible
  text/lengths/truncation, forms, meta, links, scripts, frames, storage
  keys/sizes, cookie names, DOM summary, resource hosts, post-login verdict
  and its signals, official-domain verification, native HAR 1.2 and
  API/OpenAPI/GraphQL/WebSocket/SSE artifacts, accessibility tree,
  viewport/full-page screenshots, and telemetry.
- Do not treat a screenshot as the complete landing capture.

### 2. Discover paths to the objective

Build a candidate path set from:

1. Direct URL patterns derived from the goal and observed resource hosts.
2. Navigation links/menu items in the snapshot and accessibility tree.
3. Search boxes, command palettes, account menus, or help/support links that
   expose the target page.
4. Existing route/site map knowledge from the project or capture corpus.

Rank paths by directness and confidence. Prefer direct `mcp_uc_navigate` when
the URL is known and safe; otherwise use UI navigation via
`mcp_uc_locate_element` + `mcp_uc_interact_human`.

### 3. Execute and observe

For each candidate path:

1. `mcp_uc_navigate` or `mcp_uc_interact_human`.
2. Wait for readiness; re-capture page evidence after navigation.
3. Handle interstitials/modals/challenges:
   - modal/dialog -> inspect accessibility tree and click the relevant control;
   - new challenge -> `mcp_uc_resolve_challenge` and re-check;
   - redirect loop/error -> record and try next path.
4. Check the success predicate. If not met, extract newly discovered links and
   update the candidate set.
5. Stop when predicate passes or candidate paths are exhausted.

### 4. Verify, extract, and capture the objective bundle

- Verify the objective state from at least two signals when possible (URL +
  visible text/selector, or page evidence + screenshot).
- Run the declared extraction only for fields in the objective contract; keep
  values redacted if sensitive.
- Capture the complete objective bundle with
  `mcp_uc_capture_page_evidence` (`include_snapshot: true`,
  `include_html: true`, `include_text: true`, `include_har: true`,
  `include_api: true`, `include_openapi: true`) and
  `mcp_uc_capture_network` (`include_har: true`, `include_api: true`,
  `include_openapi: true`, `include_response_bodies: true`) plus the
  full-spectrum artifacts: login-form/live-selector maps, passive anti-bot
  verdict, HTML/innerHTML/outerHTML/lengths/hash/truncation, visible
  text/lengths/truncation, forms, meta, links, scripts, frames, storage
  keys/sizes, cookie names, DOM summary, resource hosts, post-login verdict,
  HAR 1.2, API/OpenAPI/GraphQL/WebSocket/SSE artifacts, accessibility tree,
  viewport/full-page screenshots, and telemetry.
- If `html_truncated` is true or any required HTML field is missing, raise the
  capture limit or re-capture until the artifact is complete; record the
  exact reason if the target makes a field unavailable.
- If the REA bridge falls back to `dom-probe`, record `solver: dom-probe` and
  the fallback reason; mark REA-only fields unavailable instead of claiming a
  full REA capture.

### 5. Deliver the captured bundles

- Resolve the delivery channel from environment variables, project
  configuration, or the user request; if missing and interactive, ask the
  user-friendly channel menu in `autonomous-evidence-delivery`; if missing and
  unattended, record `delivery_unconfigured` and continue without blocking.
- Deliver the authenticated landing bundle and the objective bundle through
  `autonomous-evidence-delivery` to the approved destination(s).
- Verify landed state through the channel adapter. If delivery fails or any
  required artifact is missing, classify `delivery_failed` or
  `capture_incomplete` and return the work item to the scheduler/retry path;
  never mark the objective complete on a partial bundle.

### 6. Return result

Return an objective report:

```json
{
  "objective_id": "...",
  "status": "reached|not_reached|blocked",
  "path_taken": ["..."],
  "predicate_result": {"matched": true, "signals": []},
  "verification": {
    "official_domain": "example.com",
    "final_url": "https://example.com/dashboard",
    "redirect_chain": [],
    "signals": [],
    "failure_markers": [],
    "challenge_stage": "clear"
  },
  "extracted": {},
  "evidence": {
    "landing_bundle": {
      "html": "...",
      "innerHTML": "...",
      "outerHTML": "...",
      "visible_text": "...",
      "page_evidence": "...",
      "accessibility_tree": "...",
      "screenshots": ["..."],
      "telemetry": "..."
    },
    "objective_bundle": {
      "html": "...",
      "innerHTML": "...",
      "outerHTML": "...",
      "visible_text": "...",
      "page_evidence": "...",
      "accessibility_tree": "...",
      "screenshots": ["..."],
      "telemetry": "..."
    }
  },
  "delivery": {"channel": "...", "destination": "...", "verified": true},
  "attempts": 1,
  "blocker": null
}
```

The report must include every field from the complete REA inventory, not only
the abbreviated fields shown in the example.

## Failure taxonomy

| Class | Signal | Response |
| :--- | :--- | :--- |
| `not_authenticated` | Redirected to login/challenge, or only logged-out `Log in`/`Sign up`/`account_circle Login` links are present | Return to login route; require multi-signal authenticated proof; do not continue from a marketing page. |
| `domain_mismatch` | Final URL host is outside the official domain or redirect chain leaves it | Stop navigation, record the chain, reject lookalike/phishing clone, repair entry URL/allow-list. |
| `inline_captcha_misclassified` | `challenge_stage.stage == "inline_form_captcha"` but a page-challenge solve ran | Re-capture the form, type credentials first, solve the pre-submit CAPTCHA, submit only if the solver did not. |
| `target_missing` | Authenticated but no path to objective found | Try search/sitemap/menus; report missing target with discovered navigation map. |
| `permission_denied` | 403/disabled page/role message | Report blocker; do not attempt privilege escalation. |
| `challenge` | Challenge appears post-login | Call `mcp_uc_resolve_challenge`; retry path once. |
| `ui_drift` | Expected link/selector missing | Re-read snapshot/accessibility tree; update path. |
| `extraction_mismatch` | Page reached but fields missing | Capture evidence; report partial extraction; try alternate selector. |
| `capture_incomplete` | Any required inventory field (HTML/innerHTML/outerHTML, text, forms, meta, links, scripts, frames, storage, cookie names, DOM summary, resource hosts, post-login, selectors/live map, anti-bot, HAR, API/OpenAPI, accessibility, screenshots, telemetry) missing or truncated | Raise capture limits or re-capture/export; if still unavailable, record exact unavailable field; requeue instead of marking success. |
| `network_capture_incomplete` | `mcp_uc_capture_network` reports empty entries, body fetch errors, or missing HAR/API/OpenAPI | Verify `network_capture.enabled` at launch; pump with `mcp_uc_capture_network`, raise `max_entries`/`max_body_bytes`, or re-capture before unload; record `network_summary` and `body_capture` failures; never fabricate artifacts. |
| `rea_unavailable` | REA bridge falls back to `dom-probe` | Record fallback; mark REA-only fields unavailable; repair extension if full REA capture is required. |
| `delivery_unconfigured` | No env/config/request channel and run is unattended | Record blocker and artifact paths; do not hang waiting for a human; continue/requeue per policy. |
| `delivery_failed` | Selected channel cannot send/verify evidence | Record exact adapter/permission error; retry within policy; requeue if delivery is required. |
| `timeout` | Navigation/tool timeout | Retry once with adjusted wait; then report. |

## Verification and completion

- Objective predicate is proven by recorded evidence, including multi-signal
  official-domain authentication and absence of `failure_text` markers.
- Both the authenticated landing bundle and objective bundle contain the
  complete REA capture inventory (bridge fields, DOM/storage/meta/links/
  scripts/frames/DOM summary/resource hosts/post-login, selector maps,
  anti-bot verdict, HAR, API/OpenAPI, accessibility, screenshots, telemetry),
  or explicitly record why a field is unavailable.
- Extracted values match the declared contract and contain no accidental
  secrets.
- Evidence paths/hashes are stored and referenced in the final report.
- Delivery is verified through the selected channel adapter, or the report
  explicitly marks `sent_unverified`/`not_delivered`/`delivery_unconfigured`
  with the exact reason.
- Session is closed or handed back cleanly to the route/scheduler.
