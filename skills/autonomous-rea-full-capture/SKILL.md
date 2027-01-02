---
name: autonomous-rea-full-capture
description: "Use this skill whenever the user asks to export the full live capture from the REA Chrome Extension during web navigation and exploration, including all possible captures when authenticated/logged in: native CDP HAR 1.2, API/OpenAPI/GraphQL/WebSocket/SSE artifacts, DOM/storage/meta/links/scripts/frames/cookie names/DOM summary/resource hosts/post-login verdict, HTML, innerHTML, outerHTML, visible text, forms, 6-strategy selectors and live map, passive anti-bot verdicts, accessibility trees, screenshots, telemetry, navigation graph, and replayable evidence bundles. It drives UC-2-MCP across every visited and logged-in route, preserves raw and normalized data, verifies completeness, redacts secrets, reports REA-only fields honestly, and hands bundles to channel-agnostic delivery when requested."
metadata:
  mcps: uc
---

# Autonomous full live REA Chrome Extension capture

Export everything the REA capture extension makes available during real web
navigation and exploration, including authenticated/logged-in pages, into a
complete, normalized, redacted, replayable capture bundle. This is not a
single-page screenshot task. The skill must:

1. verify and load the REA capture suite;
2. map and traverse the complete navigation graph, including logged-in routes;
3. capture every available REA/DOM/accessibility/visual/telemetry field at
   each state and after each meaningful interaction;
4. preserve raw capture data and a normalized index with provenance;
5. verify completeness, hashes, redaction, and replayability;
6. report unavailable REA-only fields explicitly instead of substituting
   fabricated data.

## Full-execution contract

- Complete every phase and sub-phase; do not finalize with partial captures or
  unvisited required pages.
- Use real target pages, real REA responses, real screenshots, real
  accessibility trees, and real telemetry. Never use mocks, fake data, dummy
  values, simulations, demo modes, placeholders, `TODO` markers, or simplified
  capture logic.
- If the REA bridge does not answer and UC-2-MCP falls back to `dom-probe`,
  record that fallback and mark REA-only fields unavailable. Never claim a
  REA-only capture was exported when the fallback produced it.
- When writing capture tooling, use complete modular production code with full
  error handling, retries, schema validation, hashing, and tests. Prefer Rust
  for backend/CLI/indexer components; use current Chrome Manifest V3 APIs for
  extension work. Research dependencies and extension APIs through Context7
  and live web search before implementation.
- Update project documentation for every added file, flag, schema, or behavior.
- Never log, caption, store, or commit credentials, cookies, tokens, or full
  secret values. Redact before persistence and export.
- Close every session and clean temporary profiles after capture.

## Inputs

| Input | Required | Handling |
| :--- | :--- | :--- |
| Target set | Yes | One URL/domain, list, CSV, or target batch. Normalize and deduplicate. |
| Authentication | When capturing logged-in pages | Use supplied session/credentials or configured credential source. If authentication fails, record the exact auth outcome; do not fabricate logged-in pages. |
| Exploration scope | Optional | Routes/pages/actions to include; default is full reachable navigation graph from entry through post-login, including menus, account pages, settings, billing, API-key pages, exports, and linked application routes. |
| Egress/identity policy | Optional | Use isolated identity and configured egress; record binding and verification. |
| Redaction policy | Required | Rules for passwords, tokens, cookies, authorization headers, personal identifiers, storage values, and secret-bearing fields. |
| Output location | Required | Directory for raw responses, HTML/DOM artifacts, screenshots, normalized records, manifest, hashes, and replay index. |
| Capture configuration | Optional | Environment variables `UC_EVIDENCE_CAPTURE_MODE` (default `full_rea`), `UC_EVIDENCE_INCLUDE_HTML` (default `true`), `UC_EVIDENCE_INCLUDE_TEXT` (default `true`), `UC_EVIDENCE_INCLUDE_HAR` (default `true`), `UC_EVIDENCE_INCLUDE_API` (default `true`), `UC_EVIDENCE_INCLUDE_ACCESSIBILITY` (default `true`), `UC_EVIDENCE_INCLUDE_SCREENSHOTS` (default `true`), `UC_EVIDENCE_INCLUDE_TELEMETRY` (default `true`), `UC_EVIDENCE_MAX_HTML_BYTES`, `UC_EVIDENCE_MAX_BODY_BYTES`, and `UC_EVIDENCE_MAX_NETWORK_ENTRIES`. |

## UC-2-MCP tool map

| Tool | Capture role |
| :--- | :--- |
| `mcp_uc_list_solvers` | Confirm `rea-extractor` capture suite is present, its version, capabilities, host scopes, and source type. |
| `mcp_uc_list_sessions` | Inspect live sessions/profiles/config; verify the capture session identity and detect leaks. |
| `mcp_uc_seed_session` | Install/prepare the isolated profile and REA capture suite packages. |
| `mcp_uc_configure_proxy` | Bind and verify egress for capture; record binding. |
| `mcp_uc_browser_launch` | Launch isolated Chrome with the REA extension loaded/configured; record extension IDs and launch metadata. |
| `mcp_uc_browser_stealth` | Apply stealth policy when the target requires it. |
| `mcp_uc_navigate` | Traverse entry, login, redirect, and authenticated routes. |
| `mcp_uc_capture_page_evidence` | Capture the complete REA bridge response: `login_form`, `challenge`, `live_map`, `snapshot.html`/`text`/`forms`/`meta`/`links`/`scripts`/`frames`/`storage`/`cookie_names`/`dom`/`resource_hosts`/`post_login`, `html_truncated`, and `html_sha256`. Always set `include_snapshot: true`, `include_html: true`, and `include_text: true`; set `include_har: true`, `include_api: true`, and `include_openapi: true` (with `include_response_bodies: true`) to receive the native `har`, `api`, `openapi`, `network_summary`, and `body_capture` fields in the same record. |
| `mcp_uc_capture_network` | Capture the session's live network traffic as redacted HAR 1.2, an API endpoint inventory with inferred schemas, and OpenAPI 3.1. Call it at each captured state (or after each meaningful route/API interaction) with `include_har: true`, `include_api: true`, `include_openapi: true`, `include_response_bodies: true`, and `output_dir` set to the bundle's `har/`/`api/` output; use `reset: true` only after a state has been captured. |
| `mcp_uc_extract_accessibility_tree` | Capture the full accessibility node graph for each state. |
| `mcp_uc_locate_element` | Resolve interactive elements and frames during exploration; record selector tiers and frame paths. |
| `mcp_uc_interact_human` | Perform human-shaped clicks/typing/scrolls to explore menus, dialogs, tabs, and authenticated routes. |
| `mcp_uc_resolve_challenge` | Handle any challenge encountered during navigation; record challenge evidence and outcome. |
| `mcp_uc_screenshot` | Capture viewport and full-page visual evidence for every captured state. |
| `mcp_uc_export_telemetry` | Export tool-call records and solver statistics as JSON/CSV for the capture bundle. |
| `mcp_uc_browser_close` | Close the capture session and release resources. |

## Phase 1 - Verify and prepare the REA capture suite

1. Call `mcp_uc_list_solvers`. Confirm a capture-capable record exists for the
   REA suite (slug `rea-extractor`, capture capability) and record its version,
   source type, host patterns, and notes.
2. If the suite is missing, resolve it through the configured solver registry
   or `UC_REA_EXTENSION_DIR`; call `mcp_uc_seed_session` so UC-2 installs or
   prepares it. Do not proceed with a substitute extension while claiming REA
   capture.
3. Call `mcp_uc_list_sessions` and `mcp_uc_seed_session` with a unique isolated
   profile. Do not reuse a profile from another account or capture run.
4. Call `mcp_uc_configure_proxy` and record egress binding and ASN validation.
5. Call `mcp_uc_browser_launch` with the REA extension/solver configured and
   record returned extension IDs, tab pruning, foreground tab, fingerprint,
   launch metadata, and `network_capture.enabled` (the CDP `Network` domain is
   enabled before the first navigation).
6. Verify REA is active by calling `mcp_uc_capture_page_evidence` on the entry
   page with snapshot enabled. Inspect the record's solver field:
   - when REA answers, record the live selector map and REA evidence;
   - when the record reports `dom-probe` or a fallback reason, record the
     fallback explicitly and mark REA-only fields unavailable for that page;
   - if REA is not loaded or not answering, repair extension loading before
     continuing. Do not silently export a DOM-only capture as a full REA
     capture.

## Phase 2 - Build the complete navigation graph

1. `mcp_uc_navigate` to the entry URL. Record the final URL, title, redirect
   chain, and page state.
2. `mcp_uc_capture_page_evidence` with `include_snapshot: true`,
   `include_html: true`, `include_text: true`, `include_har: true`,
   `include_api: true`, and `include_openapi: true` plus
   `mcp_uc_extract_accessibility_tree` to discover links, menus, buttons,
   dialogs, tabs, forms, iframes, and navigation landmarks.
3. Explore every non-destructive path reachable from the entry surface:
   login steps, SSO/OAuth redirects, challenge pages, post-login landing,
   account/dashboard pages, menus, settings, billing, API keys, exports,
   help/support, and any objective-specific pages.
4. Use `mcp_uc_locate_element` to resolve candidate navigation controls across
   selector tiers and frame paths; use `mcp_uc_interact_human` to click/type/
   scroll through the UI with human-shaped input.
5. After every navigation or interaction, wait for readiness and capture the
   resulting state. Record parent/child edges and the action that caused each
   transition so the navigation graph is replayable.
6. Handle modals, tabs, iframes, dynamic content, lazy loading, and pagination.
   Re-capture until the page state is stable; record if a state never settles.
7. If a challenge appears, capture pre-challenge and post-challenge evidence
   and `mcp_uc_resolve_challenge` output. Continue exploration only when the
   challenge outcome is proven; otherwise record the blocker.
8. If authentication is available, capture the authenticated surface and all
   reachable logged-in routes. Do not stop at the login success page.
9. Call `mcp_uc_export_telemetry` periodically and at session end so tool-call
   records and solver statistics belong to the capture bundle.

## Complete REA extension capture inventory

The REA capture suite is a full-spectrum extractor: HAR, 6-strategy CSS
selectors, API/OpenAPI, DOM, storage, and passive anti-bot detection. Capture
ALL of it for every state, not a screenshot-only subset. The REA bridge
provides the selector, anti-bot, live-map, and page-snapshot fields; UC-2-MCP
captures HAR 1.2, API/OpenAPI/GraphQL/WebSocket/SSE natively over CDP from the
launch navigation onward. Use the exact field names from the tool responses and
record every value, or record the exact proving reason why a field is
unavailable.

### Bridge response fields

| Category | Required fields |
| :--- | :--- |
| Tool envelope | `session_id`, `url`, `title`, `solver`, `challenge_clear`, `timeout_ms`, `attempts`, `fallback_reason`, `has_credentials`, `selectors` (`username`, `password`, `submit`), top-level `post_login`, `html_truncated`, `html_sha256`. |
| Login form capture (`login_form`) | `url`, `title`, `capturedAt`, `username`, `password`, `submit`, and `fields[]`: `role`, `tag`, `inputType`, `name`, `autocomplete`, `canonicalCss`, `ariaSelector`, `xpath`, `playwrightLocator`, `textSelector`, `shadowHostChain`, `isUniqueMatch`, `visible`. |
| Live selector map (`live_map`) | `url`, `title`, `age_ms`, `stale`, `total_elements`, `unique_selectors`, `shadow_roots_pierced`, `iframes_pierced`, and `selectors[]`: `role`, `tag`, `inputType`, `name`, `accessibleName`, `canonicalCss`, `ariaSelector`, `xpath`, `playwrightLocator`, `textSelector`, `isUniqueMatch`, `visible`. When unavailable record `live_map: null`, `live_map_source: unavailable`, and `live_map_error`. |
| Passive anti-bot verdict (`challenge`) | `url`, `challenge_present`, `has_blocking_challenge`, `requires_human_intervention`, `categories`, `vendors`, `token_populated_count`, `summary`, `scanned_at`. |
| Challenge stage (`challenge_stage`) | `stage` (`clear`, `page_challenge`, `inline_form_captcha`, `inline_or_page_challenge`, `challenge`), `recommended_action`, `note`, `inline_captcha`, `has_login_form`, `blocking`, `requires_human_intervention`, `categories`, `inline_categories`, `page_categories`. |
| Blocked-page diagnostic (`blocked_page`) | `suspected`, `signals[]`, `recommended_action`, `sources_examined`; diagnostic markers from the title and challenge summary that a route combines with `blocked_text` before classifying an egress/risk block. |
| HTML capture (`snapshot.html`) | `innerHTML` (`documentElement.innerHTML`), `outerHTML` (`documentElement.outerHTML`), `innerHTMLLength`, `outerHTMLLength`, `truncated`, `sha256`. |
| Visible text (`snapshot.text`) | `innerText`, `innerTextLength`, `textContentLength`, `truncated`. |
| Page metadata (`snapshot`) | `url`, `title`, `ready_state`, `captured_at`, `in_scope`. |
| Forms (`snapshot.forms`) | `selector`, `id`, `action`, `method`, `fieldCount`, and `fields[]`: `tag`, `type`, `name`, `autocomplete`, `required`, `disabled`, `selector`. |
| Meta (`snapshot.meta`) | `description`, `canonical`, `generator`, `ogTitle`, `ogType`, `viewport`, `csrfFieldNames` (names only, never values). |
| Links (`snapshot.links`) | `total`, `external`, `sample`. |
| Scripts (`snapshot.scripts`) | `total`, `externalHosts`. |
| Frames (`snapshot.frames`) | `total`, `srcs`. |
| Storage (`snapshot.storage`) | `localKeys`, `sessionKeys`, `localBytes`, `sessionBytes`, `available`; key names and sizes only, never values. |
| Cookies (`snapshot.cookie_names`) | cookie names only, never values. |
| DOM summary (`snapshot.dom`) | `elementCount`, `maxDepth`, `shadowRoots`, `topTags[]` (`tag`, `count`). |
| Resource hosts (`snapshot.resource_hosts`) | every host the page fetched resources from. |
| Post-login verdict (`post_login`) | `authenticated`, `signals`, `has_password_field`. |

### Full-spectrum captures beyond the bridge subset

The installed REA suite exposes full-spectrum extractor capabilities; the
network artifacts are produced natively by `mcp_uc_capture_network` (or the
`include_har`/`include_api`/`include_openapi` flags on
`mcp_uc_capture_page_evidence`) and must be captured for every state:

| Category | Required capture |
| :--- | :--- |
| HAR/network | The complete `har` document from `mcp_uc_capture_network` / `mcp_uc_capture_page_evidence`: HAR 1.2 log with creator, page, and every entry's request (method, URL, HTTP version, query string, headers, cookies, post data), response (status, status text, HTTP version, headers, cookies, content/MIME type/size/text or base64 encoding, redirect URL), cache, timings, server IP/connection, resource type, and page reference. Redirect hops are separate entries. Redaction is already applied by the server: authorization/proxy-authorization/cookie/set-cookie/API-key headers, cookies, sensitive query/form/JSON keys, and bearer tokens are `<REDACTED>`; record the redaction paths and verify no secret values remain. A body Chrome evicted is reported as `_error` on that content instead of being fabricated. |
| API/OpenAPI | The complete `api` and `openapi` documents from `mcp_uc_capture_network` / `mcp_uc_capture_page_evidence`: discovered endpoints and methods, path templates with `{id}` parameters, query/header/body parameters and inferred schemas, response status codes and schemas, auth scheme names (never secret values), GraphQL operations and variables (redacted), WebSocket handshake/frames, EventSource messages, and OpenAPI 3.1 `paths`, `components.securitySchemes`, `servers`, `x-websockets`, and `x-event-sources`. |
| Selector corpus | All six selector strategies per field: canonical CSS, WAI-ARIA role+name, absolute XPath, Playwright locator, text selector, and shadow-host chain, plus uniqueness/visibility metadata for every field and live-map record. |
| DOM/storage | Complete HTML/innerHTML/outerHTML, visible text, forms, meta, links, scripts, frames, storage keys/sizes/availability, cookie names, DOM shape, resource hosts, and post-login verdict. |
| Passive anti-bot | Complete challenge verdict fields, categories, vendors, blocking/requires-human flags, token-populated count, summary, and scan timestamp, plus `challenge_stage` and `blocked_page` diagnostics. |
| Accessibility/visual | Full accessibility node graph, viewport screenshot, full-page screenshot, and before/after captures for interactions and challenges. |
| Interaction/telemetry | Action sequence, selector/tier, coordinates, timing, resulting URL/state, success/failure, challenge solver path/verdict/codes/hints, telemetry JSON/CSV, and navigation graph edges. |

HAR, API, and OpenAPI capture is built into UC-2-MCP and does not depend on an
extension export command. Call `mcp_uc_capture_network` with
`include_har: true`, `include_api: true`, `include_openapi: true`, and
`include_response_bodies: true` at each state (or use the equivalent flags on
`mcp_uc_capture_page_evidence`), and preserve the returned documents and
`artifacts` paths. If the network capture fails or a response body was evicted
before `Network.getResponseBody` ran, record the exact `body_capture` failure,
`_error` field, or `network_summary` counts with the proving tool output; never
omit the artifact silently, never substitute a screenshot, and never fabricate
HAR/API/OpenAPI data.

## Phase 3 - Per-state capture requirements

For every captured page/state, collect all fields from the complete inventory
above. Every state must include the bridge response fields, the full-spectrum
REA artifacts available at that state, accessibility/visual evidence,
interaction trace, challenge evidence, telemetry, and redaction metadata.

If `html_truncated` or `text.truncated` is true, or `html.innerHTML`/
`html.outerHTML` is missing because of a capture cap, raise
`max_html_bytes`/`max_text_chars` or re-capture until the artifact is complete;
if the target still prevents capture, record the exact cap/error. Never
substitute a screenshot for missing HTML/DOM/HAR/API data.

## Phase 4 - Normalize, redact, and export

1. Preserve the raw tool responses per state without alteration, except secret
   redaction required by policy.
2. Build a normalized capture index with one record per state and one edge per
   navigation/interaction transition. The index must reference raw response
   files, screenshot files, accessibility files, and telemetry files by path
   and hash.
3. Apply redaction before writing any persisted or exported artifact:
   credentials, passwords, tokens, authorization headers, cookies, session
   storage values, personal identifiers, and secret-bearing form fields.
4. Compute cryptographic hashes for every exported artifact and include them
   in the manifest. Record byte sizes and content types.
5. Include a replay manifest that lists start URL, ordered actions, state
   transitions, and required configuration so another agent can replay the
   capture against an authorized target.
6. Export telemetry in JSON and CSV with the bundle manifest.
7. Write a completeness report: states captured, states planned, unvisited
   reachable states with reasons, REA-only fields available/unavailable per
   state, redaction counts, and hash verification result.

## Capture bundle contract

The exported bundle must contain:

- `manifest` with capture id, target set, start URL, session/egress/profile
  references, REA extension version, timestamps, tool versions, redaction
  policy version, and artifact inventory with hashes;
- `states` records for every captured state, each with the full field set and
  provenance;
- `edges` records for navigation/interaction transitions;
- `raw/` directory with unmodified redacted tool responses;
- `dom/` directory with per-state `html`, `innerHTML`, `outerHTML`, visible
  text, forms, meta, links, scripts, frames, storage keys/sizes, cookie names,
  DOM summary, resource hosts, and post-login verdict;
- `selectors/` directory with login-form captures and live selector maps;
- `anti_bot/` directory with passive anti-bot verdicts, `challenge_stage`,
  `blocked_page` diagnostics, and challenge-resolution results;
- `har/` directory with complete redacted HAR 1.2 archives from
  `mcp_uc_capture_network` / `output_dir`;
- `api/` directory with API/OpenAPI/GraphQL/WebSocket/SSE artifacts from
  `mcp_uc_capture_network` / `output_dir`;
- `screenshots/` directory with viewport and full-page images;
- `accessibility/` directory with node graphs;
- `telemetry/` directory with JSON/CSV exports;
- `replay` manifest with ordered actions and expected state predicates;
- `completeness` report with explicit gaps and unavailable fields.

## Failure taxonomy and recovery

| Condition | Required response |
| :--- | :--- |
| REA suite missing or not loaded | Repair via `mcp_uc_seed_session`/solver registry/extension dir; verify before capture; record exact blocker if unresolvable. |
| REA bridge fallback to `dom-probe` | Record `solver: dom-probe` and `fallback_reason`; mark REA-only live selector map unavailable; do not fabricate it. |
| Authentication fails | Record auth outcome and evidence; capture only reachable public states; do not invent logged-in pages. |
| Challenge blocks navigation | Capture challenge evidence including `challenge_stage` and resolution result; if unresolved, record blocker and unvisited states. Treat `inline_form_captcha` as a form step, not a page blocker. |
| Blocked-page or egress-rejection signals | Record `blocked_page` signals and title/summary, stop before credential submit, classify egress/risk block, and capture only public states. |
| Marketing homepage mistaken for authenticated state | Require multi-signal post-login verification on the official domain; do not mark a logged-out `Log in`/`Sign up` page as logged-in. |
| Page never stabilizes | Re-capture with waits; record timeout/dynamic-state reason and screenshot; do not mark complete. |
| Navigation link/control missing | Re-read accessibility tree/snapshot; try alternative selector tiers; record unreachable state with reason. |
| Telemetry export fails | Retry; record failure path; keep raw tool outputs; do not omit telemetry silently. |
| HTML truncated or missing | Raise `max_html_bytes`/limits or re-capture; record `html_truncated`/`html_sha256`; never replace HTML with screenshot-only evidence. |
| HAR/API/OpenAPI capture empty or incomplete | Verify `network_capture.enabled` at launch, pump with `mcp_uc_capture_network`, raise `max_entries`/`max_body_bytes`, or re-capture before the page unloads; record `network_summary` and `body_capture` failure counts. A response body Chrome evicted is recorded as `_error` on that HAR content; do not fabricate it. |
| Delivery channel missing | Resolve from environment/config first; use the interactive menu only when available; in unattended mode record `delivery_unconfigured` and continue; never default to one channel. |
| Redaction failure | Stop export, fix redaction, re-export; report affected field paths without values. |
| Session/profile leak | Close via `mcp_uc_browser_close`; clean profile; reallocate isolated identity. |

## Verification and completion

Capture is complete only when:

- REA suite status and version are proven;
- every reachable state in scope, including logged-in pages, has a capture
  record with required fields or an explicit unavailable reason;
- every state has login-form/live-selector evidence, passive anti-bot
  verdict with `challenge_stage` and `blocked_page` diagnostics, full snapshot
  (`html` with `innerHTML`/`outerHTML`/lengths/hash/truncation, text with
  lengths/truncation, forms, meta, links, scripts, frames, storage keys/sizes,
  cookie names, DOM summary, resource hosts, post-login verdict),
  accessibility tree, viewport screenshot, and full-page screenshot where
  applicable;
- every state includes all full-spectrum artifacts at that state (native HAR
  1.2, API/OpenAPI/GraphQL/WebSocket/SSE, selector corpus, storage/DOM, passive
  anti-bot) or an explicit unavailable record with extension version and
  proving output;
- navigation graph edges are recorded and replayable;
- telemetry JSON/CSV is exported;
- manifest hashes verify and redaction is confirmed;
- completeness report accounts for every planned and unvisited state;
- all sessions are closed and profiles cleaned;
- no secrets appear in the bundle, logs, or reports.

## Interop

The exported capture bundle feeds `autonomous-reinforcement-learning`,
`autonomous-capture-learning-loop`, `autonomous-challenge-forge`,
`autonomous-captcha-extension-forge`, `autonomous-objective-navigator`, and
`autonomous-evidence-delivery`. Preserve raw evidence and provenance so those
skills can use it without resimulating or fabricating data. When delivery is
requested, hand the bundle to `autonomous-evidence-delivery`; resolve the
channel from environment variables/config first, use the interactive menu only
as a fallback when available, and never default to one channel.
