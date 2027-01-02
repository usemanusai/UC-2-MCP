# Notes on the design document

The specification this was built against (an internal design document not
checked into this repository) is a design target, not a description of the
current repositories. Four points needed a decision:

1. **`uc-solver` does not exist.** Challenge solving lives in `uc-captcha`
   (provider clients, dispatcher, Claude proxy bridge) and
   `uc-browser::cloudflare` (in-browser solving). Both are wrapped.
2. **`chromiumoxide` and `z3` are not dependencies of UC-2.** The engine drives
   Chrome through raw CDP over `tokio-tungstenite` and verifies interaction
   geometry numerically in `uc-math`. Adding either crate would have created a
   second browser stack, so the existing one is used.
3. **`ARTEX_MCP_SERVERS_JSON` does not exist.** ARTEX stores MCP servers in its
   Postgres `mcp_servers` table, and with the sandbox enabled the runner's
   `mcp-profiles.json` is authoritative for execution - the database row only
   names the server and binds it to an agent. Both are covered in
   [artex-deployment.md](artex-deployment.md).
4. **Tool names are not qualified by ARTEX as `mcp_uc_*`.** ARTEX prefixes
   `mcp__<server>__`, so the anti-polling lists must use the qualified form.

Two gaps are not in the specification at all. Branded Chrome 137+ ignores
`--load-extension`, so the extension resolvers only work through
`Extensions.loadUnpacked`. And the specification assumes a binary path, while
ARTEX runs stdio MCP servers as per-task containers with a read-only rootfs,
dropped capabilities, and a 128 MB home tmpfs - all of which a browser engine has
to be configured around. Both are handled, but a launch-flag-only design would
have shipped broken on the first.

One addition goes beyond the specification. `mcp_uc_locate_element` was specified
as three tiers (explicit selector, heuristic corpus, DOM tree search), and those
three are unchanged. A fourth tier asks the REA capture extension for its live
selector map, which is what the page contains right now rather than what a static
corpus or a post-hoc DOM snapshot can name. The map is kept warm in the
background by the extension, so the tier is a cache read, and every answer
carries the map's age and staleness instead of pretending to be current. The
extension never fills a field: UC types credentials itself through
`Input.insertText`.

The same extension answers a second question the specification does not ask:
what the page looks like *after* the session is through. `mcp_uc_capture_page_evidence`
can return the page's `innerHTML` and `outerHTML`, its visible text, every form,
its storage key names, and a post-login read, all bounded before they cross the
message channel and digested so two snapshots can be compared without shipping
the HTML twice. It is value-blind by design - cookie and storage *values* are
never read, only names and sizes - because a snapshot lands in an evidence row.
The post-login verdict is a heuristic that lists the signals it fired on, so a
caller can disagree with it instead of trusting it blindly.

## Explicit-selector strictness, challenge stages, and blocked-page signals

Three live-tested route failures shaped the current tool contract without
changing the default happy path:

- **An explicit selector is a promise.** The four-tier locator can recover
  from a missing selector by falling back to the corpus, DOM search, or live
  map, which is useful when a caller has no selector and dangerous when a
  caller names one. `mcp_uc_locate_element` therefore takes `strict_explicit`
  (default `true`). When `explicit_selector` does not resolve and a lower tier
  matches something else, the result keeps the fallback evidence but reports
  `resolved: false`, `fallback: true`, `requested_selector`,
  `fallback_selector`, `rejected_selector`, and a rejection entry in
  `attempts`. Setting `strict_explicit: false` preserves the old resolved
  fallback and attaches the same metadata, so callers can inspect a fallback
  without acting on it.
- **A page challenge and an inline form CAPTCHA are different states.** The
  extension's passive verdict reports signals for the whole page, so an image
  or text CAPTCHA embedded in the login form can arrive with the same flags as
  a Cloudflare/Turnstile interstitial. `mcp_uc_capture_page_evidence` adds
  `challenge_stage` with `stage` (`clear`, `page_challenge`,
  `inline_form_captcha`, `inline_or_page_challenge`, or `challenge`),
  `recommended_action`, matched inline/page categories, blocking and
  requires-human flags, and whether a login form was captured. Mixed page and
  inline signals stay on the page-challenge path so a page widget is never
  skipped. The route skills type credentials before solving an inline CAPTCHA,
  reload for a fresh challenge when OCR returns no reading or a rejection
  marker, honor `retry_text` markers, and click submit only when the solver
  did not already submit.
- **Block pages are not selector or credential failures.** `blocked_page` in
  the evidence record reports `suspected`, the matched `signals`,
  `recommended_action`, and `sources_examined` from the page title and the
  extension's challenge summary. It is explicitly a diagnostic, not an
  authoritative verdict: routes combine it with configured `blocked_text` and
  the login URL before classifying an egress/risk block, rotating egress, and
  cooling down. The bundled skills also require multi-signal post-login
  verification on the official domain with `failure_url_contains` and
  `failure_text` markers (including localized rejection banners), because a
  logged-out marketing homepage can show `Log in`, `Sign up`, and
  `account_circle Login` links without authenticating the session.

The challenge-stage, blocked-page, and selector-strictness behavior is covered
by unit tests in `crates/uc-mcp/src/tools/locate.rs` and
`crates/uc-mcp/src/tools/evidence.rs`; the route, healing, capture, learning,
scheduling, and delivery skills encode the matching recovery procedures.

## Native HAR, API, and OpenAPI capture

The REA capture extension answers four bridge commands (login form, challenge
verdict, live selector map, and page snapshot); it does not expose an export
command for network traffic. HAR 1.2, the API endpoint inventory, and OpenAPI
3.1 are therefore captured natively in `crates/uc-mcp/src/network_capture.rs`
over the CDP `Network` domain. `mcp_uc_browser_launch` enables the domain before
the first navigation, and every session carries a `NetworkRecorder` that ingests
buffered events at each tool boundary (`note_call`). `mcp_uc_capture_network`
pumps any remaining events, fetches response bodies with
`Network.getResponseBody` while Chrome still holds them, and builds the
artifacts; `mcp_uc_capture_page_evidence` exposes the same artifacts through
`include_har`, `include_api`, and `include_openapi`.

The HAR 1.2 output preserves redirect hops as separate entries, request and
response headers, cookies, query/form parameters, timings, HTTP protocol, remote
IP, resource type, and captured response bodies. The API inventory groups
requests by origin, method, and inferred path template (numeric, UUID, and
hex identifiers become `{id}` parameters), infers JSON/form/query schemas from
captured samples, detects GraphQL operations, and records WebSocket handshakes,
frames, and EventSource messages. The OpenAPI 3.1 document is generated from
the same grouped endpoints, with path/query parameters, request bodies,
response schemas, and inferred security schemes (Bearer, Basic, API-key, and
cookie).

Redaction happens before any artifact leaves the module: sensitive headers
(`Authorization`, `Proxy-Authorization`, `Cookie`, `Set-Cookie`, `X-API-Key`,
and token headers), cookies, sensitive query/form keys, sensitive JSON keys
(including camelCase forms such as `accessToken`), URL query values, and
`Bearer` tokens are replaced with `<REDACTED>`. Storage and cookie *values* are
never returned; HAR cookie entries carry names with redacted values. Response
bodies are fetched on demand, so a body that Chrome has already evicted is
reported with a `_error` on that HAR content instead of being fabricated.

The catalogue itself is no longer only what this build compiled in.
`mcp_uc_list_solvers` merges the index published by
`usemanusai/uc-solver-registry` over the built-in records, once per process. The
registry understands three source kinds and only one of them is a store: a store
ID, a hosted package with a pinned SHA-256, or a directory on this machine. That
last distinction is what lets a private capture extension ship without a store
listing, and it is why the merge is best-effort - a registry that cannot be
reached is reported in the answer and the built-in catalogue is used, because a
network failure must not turn a listing call into an error.

The tool names and input schemas from section 5 of the specification are
implemented verbatim, with `session_id` added as an optional field on every tool
that needs a browser.

## Per-profile device fingerprints, egress bypass, and trusted slider input

`mcp_uc_browser_launch` creates or loads `uc-device-fingerprint.json` inside each
browser profile and applies native CDP overrides (User-Agent, timezone, locale,
screen/viewport, device scale, hardware concurrency/memory) before the first
navigation. Fresh profiles get a fresh identity; reusing a profile keeps it.
`fingerprint_patches`, `fingerprint_webgl`, `fingerprint_canvas`, and
`fingerprint_audio` override the stealth payload per launch, and
`mcp_uc_browser_stealth` accepts the same per-patch overrides for post-captcha
hardening.

The default egress proxy is `socks5://172.17.0.1:40001` (the host WARP SOCKS
forwarder). `mcp_uc_browser_launch` also accepts `proxy_bypass`, which is joined
into Chrome's `--proxy-bypass-list`; deployments can bypass hosts that
must skip the proxy, such as captcha verification hosts blocked by a given
egress.

For Aliyun slider challenges, `mcp_uc_resolve_challenge` drives the piece with
real X11 input through `xdotool` XTest when `DISPLAY` is set and `xdotool` is
available (the container image installs it alongside `Xvfb`), falling back to
CDP mouse events. The viewport-to-screen mapping is
calibrated from Chrome window geometry and a cached Chrome UI offset (143 px by
default), with a pointer probe that refines the offset when the page is
reachable; if the probe is blocked by an overlay or an unfocused window, the
geometry offset is used instead. The drag focuses the Chrome window, releases
any stale button, settles briefly, and then runs the human-shaped track. Both
the CDP and XTest paths then refine against the exact target piece offset with
measured-slope feedback up to 24 iterations, using the configured tolerance,
and restore the best measured sample before releasing; earlier versions
stopped at a two-pixel residual and carried a target bias piece that could
leave a drag 2 to 4 px short of the target. Stale X sockets and locks from a
previous Xvfb are cleaned when a display number is reclaimed; a stale path
that cannot be removed (for example a dangling symlink owned by another user
in the sticky `/tmp`) is skipped, so container restarts do not exhaust the
99-114 display range.

## hCaptcha and reCAPTCHA image-grid solvers

The UC-2 catalogue carries two free image-grid solvers with the `recaptcha` and
`hcaptcha` capabilities: the Raptor reCAPTCHA extension (priority 10) and
NoneCap hCaptcha (priority 14). Both click the tiles in the page and write the
token, and the server waits for that token instead of assuming a widget that
disappeared was cleared.

Four defects had to be fixed for that route to work end to end, and each is
worth keeping in mind before changing the surrounding code:

- **The widget probe's token selector was malformed.** It interpolated one
  attribute selector per family as `textarea[name="X", input[name="X"]` - the
  comma inside the first selector made `querySelector` throw, so `token_present`
  was always `false`. It is now a valid selector list.
- **The launch navigated before the extensions were loaded and configured.**
  A content script is injected when the page loads, so a solver loaded after
  navigation never saw the page or its settings. The launch now loads and
  configures every extension first and navigates afterwards.
- **The default extension window was 45 s.** A reCAPTCHA or hCaptcha image-grid
  solver needs minutes. `extension_timeout_secs` defaults to 240 for those two
  families and stays 45 for the rest, under the 300 s per-call deadline.
- **A page with no widget was reported as cleared.** The poll treated an absent
  widget plus no Cloudflare interstitial as a clear, which is true of any page
  without a challenge. A widget that leaves the page only counts when the page
  had one.

The Raptor reCAPTCHA record had been removed from the catalogue on a
false-negative test: the lab's `/recaptcha` page uses Google's always-pass test
site key, which shows only a checkbox and never an image grid. Against a real
reCAPTCHA v2 image challenge the extension auto-opens and solves the grid.

## Autonomous extension forge

`mcp_uc_autonomous_captcha_extension_forge` was first shipped as a static
template generator. That was the wrong shape: a template can only cover
families whose DOM and verdict vocabulary were known when it was written, and
it asked the tool to write solver code it could not test against the live
challenge. The tool is now the trigger and laboratory for the
`autonomous-captcha-extension-forge` skill:

- `action: "trigger"` serves the SKILL.md (compiled in from `skills/`, or read
  from `UC_FORGE_SKILLS_DIR` / `skills_dir`) and creates the workspace. The AI
  that discovered the family writes the Manifest V3 extension itself in
  `extension/`.
- `capture` records live REA evidence from the headful session; `ocr` records
  readings from the existing local OCR tier and its shipped 11-judge panel
  (`votes`, `share`, `agreement`, `score`, `candidates`); `sample` records real
  observations with verdict class, timing, arithmetic check, reward,
  dHash/aHash visual clusters and the linked OCR reading; `evaluate` replays
  policy candidates over the real samples with the offline gate; `trial`
  records live canary trials.
- `validate` is the Manifest V3 gate (referenced files, real PNG icons with
  matching dimensions, no remote code or `eval`, no embedded credentials,
  catalogue-valid session metadata); `package` builds a deterministic zip with
  a pinned SHA-256; `register` admits the record into `uc-solver-registry`
  only when validation passes, a policy is promoted (offline gate passed) and
  the promoted policy's live trials for the current version are proven (at
  least 10 trials at 80%, ~8/10). `rollback` removes the record and rebuilds
  the index and README table.

The record, index and README records table the forge writes match
`scripts/build-index.mjs` and `scripts/records-table.mjs` (canonical JSON with
sorted keys, two-space indent and a trailing newline; README rows generated
from the composed index), so a registration produces a catalogue that passes
`npm run validate` and `npm run build:check`. A record registered while the
server runs appears in `mcp_uc_list_solvers` after a restart, because the
registry is merged once per process.
