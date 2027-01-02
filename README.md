<div align="center">

![uc-2-mcp: the stealthy MCP hands that give ARTEX a real browser](docs/assets/uc-2-mcp-overview.jpg)

# uc-2-mcp

**The stealthy hands ARTEX was missing.**

Real Chrome, human-shaped input, patched fingerprints, and a challenge resolver that reports what it actually did - over the Model Context Protocol.

[![CI](https://github.com/usemanusai/UC-2-MCP/actions/workflows/ci.yml/badge.svg)](https://github.com/usemanusai/UC-2-MCP/actions/workflows/ci.yml)
[![License](https://img.shields.io/github/license/usemanusai/UC-2-MCP?color=6b34db)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.100.1%2B-6b34db?logo=rust&logoColor=white)](Cargo.toml)
[![MCP](https://img.shields.io/badge/MCP-stdio%20%2B%20HTTP-6b34db)](crates/uc-mcp/src/transport.rs)

[Quick start](#quick-start) · [Demos](#demos) · [What it does](#what-it-does) · [Tools](#tools) · [Solver extensions](#solver-extensions) · [Configuration](#configuration) · [Skills](#skills) · [Deploying into ARTEX](docs/artex-deployment.md)

</div>

---

[ARTEX-RAVERSE](https://github.com/usemanusai/ARTEX-RAVERSE) is the loud one: the planner, the two graphs, the findings, the receipts. It is very good at deciding *what* to test, and it has no hands of its own. **uc-2-mcp is the hands.** It is a stdio or Streamable HTTP MCP server that gives an ARTEX worker - or any MCP client - a real branded Chrome, a human's cursor and keyboard, a fingerprint that survives the first script on the page, and a challenge resolver that tells the truth about what happened.

- **Real Chrome, not a headless shell.** Launches branded Chrome with stealth flags and an isolated profile, headless or headful under `Xvfb`.
- **Isolated device fingerprints.** Every profile gets its own persistent device identity (User-Agent, platform, locale/timezone, screen/viewport, device scale, hardware concurrency/memory, WebGL vendor/renderer, deterministic canvas/audio noise seeds) stored in `uc-device-fingerprint.json`; fresh profiles get a fresh identity and a reused profile keeps its identity.
- **Human-shaped input.** Bézier cursor paths, Langevin micro-tremor, Gaussian WPM keystrokes, fBm scrolling, drawn from a 200-personality catalogue.
- **Element resolution that survives redesigns.** Explicit selector, then a 9,936-selector heuristic corpus, then DOM tree search, then the REA extension's live selector map.
- **Challenges with a paper trail.** In-browser solving, a local CPU OCR tier for text CAPTCHAs, eight Chrome Web Store resolvers - including the Raptor reCAPTCHA and NoneCap hCaptcha solvers that click image-grid tiles - plus the local `inpainting-slider` solver for Aliyun sliders (the REA capture suite is loaded for locator capture, not CAPTCHA solving), a Claude proxy bridge health probe, then provider APIs - each path reports its own outcome, and the outcome is read back from the page rather than taken from the solver's word.
- **Egress control.** Proxy rotation, residential ASN validation, and a per-task recording proxy.
- **Evidence.** PNG screenshots, a SQLite tool-call ledger exportable as JSON or CSV, and native CDP network capture that produces redacted HAR 1.2, an API endpoint inventory with inferred schemas, and OpenAPI 3.1 from the launch document through XHR/fetch, WebSockets, and server-sent events.
- **An extension forge that is a trigger, not a template.** For an uncovered CAPTCHA family the `autonomous-captcha-extension-forge` skill is served to the discovering AI, which captures live REA evidence, reads the existing local OCR tier's 11-judge panel, writes the Manifest V3 extension itself, learns from real samples (visual screenshot clusters, timing, arithmetic, logic), and is admitted to the `uc-solver-registry` Google Chrome Extensions catalogue only after a promoted policy's live trials are proven (~8/10).
- **No reimplementation.** Every tool delegates to an existing [UC-2](https://github.com/usemanusai/UC-2) crate and adds only the MCP surface: typed JSON schemas, session lifetime, and telemetry.

---

> **Deploying this into ARTEX?** [docs/artex-deployment.md](docs/artex-deployment.md) covers the container image, the per-task bridge, the read-only rootfs, the egress proxy and the anti-polling overrides.

## Quick start

```bash
git clone --recurse-submodules https://github.com/usemanusai/uc-2-mcp.git
cd uc-2-mcp
cargo build --release -p uc-mcp
./target/release/uc-mcp --transport stdio
# or serve Streamable HTTP on 127.0.0.1:8790
./target/release/uc-mcp --transport http --bind 127.0.0.1 --port 8790
```

Point your MCP client at that command. Then:

```jsonc
// 1. Start a browser. Returns a session_id every other tool accepts.
{"name": "mcp_uc_browser_launch", "arguments": {"target_url": "https://example.com"}}

// 2. Patch the fingerprint before the page can read it.
{"name": "mcp_uc_browser_stealth", "arguments": {"install_mode": "both", "probe": true}}

// 3. Drive it like a person.
{"name": "mcp_uc_interact_human", "arguments": {"action": "type", "selector": "#email", "text_content": "a@b.c"}}
```

`--list-tools` prints the registered names and exits, and `--version` prints the crate version. `--settings <path>` loads a UC-2 settings document (same as `UC_SETTINGS_PATH`); `--transport http` accepts `--bind` and `--port` (defaults `127.0.0.1` and `8790`). `mcp_uc_browser_launch` defaults to `headless_mode: true`; pass `false` for a headful browser under `Xvfb` on Linux.

## Demos

Real captures from the container image driving the [test lab](https://uc-test.zero-api.dev) - a Cloudflare-hosted set of target pages built for this server. Not a mockup. Every target page shows a live status panel in the bottom-left corner while it runs, mirroring what it is waiting for and what it received. The challenge targets also drive themselves for a visitor: when no agent is attached to the session, the page asks the worker for the answer or waits for the widget, fills the form and moves on without help. `/turnstile` and `/turnstile-invisible` finish without a tap, `/text-captcha` is read by the worker (`POST /text-captcha/solve`) and typed in by the page, hCaptcha is requested through its JavaScript API, and the targets whose vendor widget needs a human tap (`/turnstile-real`, `/turnstile-interactive`, `/recaptcha`) say so and complete as soon as the tap lands. `/turnstile-block` ends on its expected error and drops the widget instead of retrying. The clips below are recorded with the MCP driving the session, which is why the pages wait for the tool; the slider clip is the exception, recorded while the lab page solves itself through its backend solver.

| Human-like login | Turnstile, solved in the browser |
| :---: | :---: |
| ![Human-like login against the test lab](docs/assets/login.gif) | ![Turnstile solved in the browser](docs/assets/turnstile.gif) |

`mcp_uc_interact_human` types with Gaussian inter-key timing and submits; the lab sets a session cookie and redirects to the protected page. On `/turnstile-real` the same human-like click lands on the real Turnstile site key's checkbox through a residential egress, the widget issues a token, and Verify posts it to Cloudflare's siteverify, which answers success.

| Cloudflare managed challenge | reCAPTCHA v2 image grid, solved by the extension |
| :---: | :---: |
| ![Managed challenge cleared](docs/assets/challenge.gif) | ![The reCAPTCHA v2 image grid being solved: select all squares with stairs](docs/assets/recaptcha.gif) |

`/challenge` sits behind a real Cloudflare WAF managed challenge: `mcp_uc_resolve_challenge` clears the interstitial through a residential egress and the origin's page loads. On the lab's `/recaptcha` (the always-pass test key, checkbox only) the checkbox is clicked with a Bézier cursor path and the token is read back from the page. The clip above is a real image-grid challenge: `mcp_uc_resolve_challenge` with `captcha_kind: "recaptcha"` (`resolution: "auto"`) picks the `raptor-recaptcha` extension, which opens the grid, clicks the squares and writes the token - `token_present: true` is read from the page - against Google's reCAPTCHA v2 demo page.

| hCaptcha | Text CAPTCHA, read on the CPU |
| :---: | :---: |
| ![hCaptcha checkbox cleared](docs/assets/hcaptcha.gif) | ![Text CAPTCHA read by the local OCR tier](docs/assets/text-captcha.gif) |

The text CAPTCHA never leaves the machine: the local OCR tier captures the image, runs an eleven-judge panel over it, confirms the reading with a second panel of different renderings, types the answer and submits. On the lab's `/hcaptcha` page (the always-pass test key) the hCaptcha checkbox is the same human-like click. A real hCaptcha image grid is solved by the `nonecap-hcaptcha` extension (`captcha_kind: "hcaptcha"`, `resolution: "auto"`), which clicks the tiles until the token appears. Both pages also solve themselves for a visitor: the text CAPTCHA page asks the worker for the answer it issued, types it and submits, and the hCaptcha page requests its token through hCaptcha's JavaScript API.

| Inpainting slider, solved in the page | Slider verified |
| :---: | :---: |
| ![The lab slider page solving itself: the backend solver locates the gap and the page drags the handle](docs/assets/inpainting-slider.gif) | ![The slider widget showing Verified beside the solved status panel](docs/assets/inpainting-slider-verified.png) |

`mcp_uc_resolve_challenge` with `captcha_kind: "slider"` activates the unpacked `inpainting-slider` extension on the lab's `/slider` target, an Aliyun Captcha 2.0 inpainting slider rebuilt for the lab, and drags the handle through XTest (`xdotool`) when available, falling back to CDP `Input.dispatchMouseEvent` so Chrome marks every move trusted; the drag refines against the exact target piece offset with measured-slope feedback before release. The lab page also solves itself for visitors: press Start and the worker runs the same gap detector on the instance images (`POST /slider/solve`), the page drags the handle, the verify answers `T001`, the widget shows Verified, and the page moves on to `/slider/ok` — the clip above is that run (target 29.32 px, `ghost+continuity(29,30)`), with the status panel at the bottom left mirroring the solver state (idle, waiting, detecting, target, dragging, verifying, solved). When the extension is attached, the panel mirrors the extension's published state on `#uc-inpainting-slider-status` instead and the MCP driver moves the handle.

The lab, with the target pages these clips run against:

![The UC-2 test lab index](docs/assets/lab-index.png)

## What it does

| Capability | How |
| :--- | :--- |
| **Real Chrome, not a headless shell** | Launches branded Chrome with stealth flags and an isolated profile, headless or headful under `Xvfb`. |
| **Isolated device fingerprints** | Every profile gets its own persistent device identity (User-Agent, platform, locale/timezone, screen/viewport, device scale, hardware concurrency/memory, WebGL vendor/renderer, deterministic canvas/audio noise seeds) stored in `uc-device-fingerprint.json`. Fresh profiles get a fresh identity; the same profile keeps its identity. Native CDP overrides apply at launch and the stealth payload registers for every new document. |
| **Human-shaped input** | Bézier cursor paths, Langevin micro-tremor, Gaussian WPM keystrokes, fBm scrolling, drawn from a 200-personality catalogue. |
| **Element resolution that survives redesigns** | Explicit selector, then a 9,936-selector heuristic corpus, then DOM tree search, then the REA extension's live selector map. An explicit selector that misses is rejected under `strict_explicit` (default) with `fallback: true` and the requested/fallback selectors instead of silently using a lookalike element. |
| **Challenge handling with a paper trail** | In-browser solving, a local CPU OCR tier for text CAPTCHAs, eight Chrome Web Store resolvers (Raptor reCAPTCHA, Raptor Turnstile, NoneCap hCaptcha, Captcha Helper, CaptchaX, BlazCaptcha, Auto CAPTCHA with LLM and the Universal CAPTCHA Detector), the local `inpainting-slider` solver for Aliyun sliders (the REA capture suite is for locator capture, not CAPTCHA solving), a Claude proxy bridge health probe, then provider APIs - each path reports its own outcome. `challenge_stage` separates page challenges from inline form CAPTCHAs, and `blocked_page` flags block-page/egress markers before credentials are submitted. |
| **Egress control** | Proxy rotation, residential ASN validation, and a per-task recording proxy. |
| **Evidence** | PNG screenshots, a SQLite tool-call ledger exportable as JSON or CSV, and native CDP network capture producing redacted HAR 1.2, API/OpenAPI schemas, and WebSocket/SSE artifacts. Page evidence also reports `challenge_stage` and `blocked_page` diagnostics. |

## Tools

| Tool | What it does |
| :--- | :--- |
| `mcp_uc_browser_launch` | Starts Chrome with an isolated profile, a per-profile device fingerprint, the egress proxy, and a CDP page session. Native CDP overrides (User-Agent, timezone, locale, screen/viewport, hardware) are applied before the first navigation, and `Network.enable` is issued before the launch navigation so the session recorder captures the document, XHR/fetch, WebSocket, and SSE traffic. `fingerprint_patches`, `fingerprint_webgl`, `fingerprint_canvas`, and `fingerprint_audio` override the stealth payload; `proxy_bypass` adds Chrome `--proxy-bypass-list` host patterns. A headless launch never advertises HeadlessChrome or an 800x600 screen; tabs opened by extensions are pruned and the driven tab is brought to the front (`user_agent`, `headless_user_agent_patched`, `tabs_before_prune`, `tabs_after_prune`, `primary_tab`, `foreground`, `fingerprint`, `fingerprint_applied`, `network_capture`). Parameters: `target_url` (required), `headless_mode` (default `true`), `debug_port` (default `9222`; `0` picks a free port), `egress_proxy`, `custom_user_agent`, `profile_path`, `profile_directory`, `session_id`, `persona_seed`, `extension_dirs`, `timeout_secs` (default `60`), `max_attempts` (default `3`), plus the four `fingerprint_*` overrides and `proxy_bypass` above. |
| `mcp_uc_browser_stealth` | Applies the session fingerprint stealth payload (navigator/WebGL/canvas/audio) to the current document and every later one. `apply_patches: false` registers a no-op, `exclude_hosts` keeps the patches off named hosts, and `patch_webgl`/`patch_canvas`/`patch_audio` override individual patches for this call. The canvas and WebGL perturbation is itself a risk signal, so a solver can launch with `UC_FINGERPRINT_PATCHES=0` and apply this after the captcha rather than before it. Parameters: `languages`, `vendor`, `platform`, `webgl_vendor`, `webgl_renderer`, `fix_hairline` (default `true`), `install_mode` (default `both`), `probe` (default `true`), `apply_patches` (default `true`), `exclude_hosts`, `patch_webgl`, `patch_canvas`, `patch_audio`. |
| `mcp_uc_locate_element` | Four-tier resolution: explicit selector, 9,936-selector corpus, DOM tree search, REA live selector map; `frame_path` (numeric iframe indexes) restricts resolution to one iframe path. When `explicit_selector` is supplied, `strict_explicit` (default `true`) rejects a lower-tier fallback with `resolved: false`, `fallback: true`, `requested_selector`, `fallback_selector`, `rejected_selector`, and a rejection entry in `attempts` instead of silently accepting a different element. Set `strict_explicit: false` to keep the fallback resolved and receive the same fallback metadata additively. Parameters: `element_type` (required), `explicit_selector`, `strict_explicit` (default `true`), `frame_path`, `field`, `timeout_secs` (default `10`), `verify_render` (default `true`, rejects elements that fail the honeypot render check). |
| `mcp_uc_extract_accessibility_tree` | Returns the page's accessibility node graph, with `max_depth` derived from parent links. Parameters: `max_depth` (default `12`), `include_ignored` (default `false`), `max_nodes` (default `2000`). |
| `mcp_uc_interact_human` | Bézier cursor paths, Langevin micro-tremor, Gaussian WPM keystrokes, fBm scrolling; selector actions resolve in the main document and same-origin iframes. Parameters: `action` (required: `click`, `type`, or `scroll`), `selector`, `text_content`, `target_x`, `target_y`, `allow_misclick` (default `true`), `clear_first` (default `true`), `submit_after_typing` (default `false`). |
| `mcp_uc_resolve_challenge` | In-browser solving, the local CPU OCR tier, the solver extensions, the Claude proxy bridge health probe, then provider APIs. For `captcha_kind: "slider"` the `inpainting-slider` extension locates the gap, publishes the target and handle geometry on `#uc-inpainting-slider-status`, and the tool drives the trusted pointer through XTest (`xdotool`) when available or CDP `Input.dispatchMouseEvent` otherwise, reporting the extension's verdict under `slider`. Parameters: `challenge_type` (required), `site_key`, `page_url`, `resolution` (default `auto`; `in_browser`, `extension`, `ocr`, or `provider`), `captcha_kind`, `solver_slug`, `solver_dirs`, `solver_secrets`, `extension_timeout_secs` (default `45`; `240` for reCAPTCHA and hCaptcha image grids), `provider`, `api_key`, `task_type`, `params`, `max_attempts` (default `5`), `settle_delay_secs` (default `5`), `use_claude_proxy` (default `true`). |
| `mcp_uc_configure_proxy` | Loads and rotates proxies (`mode` must be `static` or `rotating`), validates residential ASN quality, reports the egress binding. Rejects credentialed entries; chain through `scripts/residential-egress-proxy.js --allow-no-auth --upstream`. Parameters: `proxies`, `mode` (default `static`), `egress_proxy`, `validate_asn` (default `false`), `asn_database`. |
| `mcp_uc_seed_session` | Writes Chrome `Preferences`, downloads and installs solver packages, prepares an isolated profile. Parameters: `profile_path` (required), `profile_directory` (default `Default`), `extension_dirs`, `solver_slugs`, `project_root`, `pin_extensions` (default `true`), `reset_preferences` (default `true`), `install_solvers` (default `true`), `solver_cache_dir`, `download_timeout_secs` (default `60`). |
| `mcp_uc_list_solvers` | Lists the solver extensions with their capabilities, host scopes, and required credentials. Merges the external registry over the built-in catalogue once per process and reports whether that succeeded. Parameters: `host`, `captcha_kind`, `include_detection_only` (default `true`). |
| `mcp_uc_capture_page_evidence` | Asks the REA extension for the login form's six-strategy selectors and the passive anti-bot verdict, as one evidence record. `challenge_stage` classifies where a challenge sits (`clear`, `page_challenge`, `inline_form_captcha`, `inline_or_page_challenge`, `challenge`) with `recommended_action`, matched categories, blocking/requires-human flags, and whether a login form was captured; mixed page+inline signals stay on the page-challenge path. `blocked_page` reports block-page/egress markers found in the title and challenge summary (`suspected`, `signals`, `recommended_action`, `sources_examined`) as a diagnostic to combine with route-level `blocked_text`. `include_snapshot` adds the page's `innerHTML`/`outerHTML`, visible text, every form, storage key names, resource hosts, and a post-login verdict. `include_har`, `include_api`, and `include_openapi` add the redacted network artifacts (`har`, `api`, `openapi`, `network_summary`, `body_capture`), with optional `output_dir` files and `max_body_bytes`/`max_network_entries` caps. When REA does not answer and `allow_dom_fallback` is on (default), the same verdict, selectors, and snapshot are read from the DOM over CDP and the record reports `"solver": "dom-probe"` with the bridge error in `fallback_reason`; the live selector map is REA-only and reported as unavailable. Parameters: `timeout_ms` (default `15000`), `attempts` (default `2`), `challenge_only` (default `false`), `include_live_map` (default `true`), `force_live_refresh` (default `false`), `include_snapshot` (default `false`), `include_html`/`include_text` (default `true`), `max_html_bytes` (default `512000`), `max_text_chars` (default `64000`), `max_list_items` (default `50`), `allow_dom_fallback` (default `true`), `include_har`/`include_api`/`include_openapi` (default `false`), `include_response_bodies` (default `true`), `max_network_entries`, `max_body_bytes` (default `2000000`), `output_dir`. |
| `mcp_uc_capture_network` | Captures the session's live network traffic as a redacted HAR 1.2 document, an API endpoint inventory with inferred request/response schemas, and an OpenAPI 3.1 document. The CDP Network domain is enabled at launch, so capture spans the launch document, XHR/fetch, WebSockets, and server-sent events. Response bodies are fetched with `Network.getResponseBody` while Chrome holds them and redacted before output; `include_har`, `include_api`, `include_openapi`, and `include_response_bodies` default to true, `max_body_bytes` defaults to 2 MB, `max_entries` overrides the 1,000-entry cap, `navigate_url` optionally navigates first, `reset` clears the recorder afterward, and `output_dir` writes `har.json`, `api.json`, and `openapi.json`. `idle_ms` (default `500`) and `max_ms` (default `5000`) bound the event pump. |
| `mcp_uc_export_telemetry` | Exports tool-call records and solver statistics as JSON or CSV. Parameters: `output_path` (required), `format` (default `json`; `csv` or `both`), `include_captcha_stats` (default `true`). |
| `mcp_uc_navigate` | Navigates and waits for `readyState === "complete"`. Parameters: `url` (required), `timeout_secs` (default `30`). |
| `mcp_uc_screenshot` | Captures a PNG inline or to disk for evidence binding; `full_page` captures the full scrollable page. Parameters: `output_path`, `full_page` (default `false`). |
| `mcp_uc_browser_close` | Terminates one session or all of them. |
| `mcp_uc_list_sessions` | Lists live sessions, ports, profiles, and call counts; `include_config` (default `false`) adds the resolved Chrome binary, profile root, telemetry database, egress proxy, settings path, and tool timeout. |
| `mcp_uc_autonomous_captcha_extension_forge` | Trigger and laboratory for the autonomous-captcha-extension-forge skill: the AI that discovered an uncovered CAPTCHA family writes the Manifest V3 extension itself. `action` (default `trigger`) serves the SKILL.md with the related `autonomous-reinforcement-learning`, `autonomous-rea-full-capture` and `autonomous-challenge-forge` skills, opens a workspace (`UC_MCP_FORGE_ROOT` or `workspace_dir`) and reports catalogue coverage, the next priority preview and the registration gates. `capture` records live REA page evidence (snapshot, HAR, API, OpenAPI, headful screenshot) from the Chrome session; `ocr` runs the existing local OCR tier with its shipped 11-judge panel and records votes, share, agreement, score and candidates; `sample` records real observations into the RL corpus (outcome, verdict class, timing, arithmetic check, reward, visual-signature cluster, OCR link); `evaluate` replays policy candidates over the real samples; `trial` records live canary trials and promotes a policy only when its offline gate passed and its trials are proven (~8/10); `validate` checks the AI-written extension (Manifest V3, real PNG icons, referenced files, no remote code or embedded credentials); `package` builds a deterministic zip with a pinned sha256; `register` admits the proven extension into the uc-solver-registry Google Chrome Extensions catalogue (`registry_dir` writes `registry/extensions/<slug>.json`, rebuilds `registry/index.json` and refreshes the README records table; `registry_index` merges a local `index.json`) only after validation, a promoted policy and proven trials; `rollback` removes a registered record; `status` reports every gate. Parameters: `action`, `slug`, `captcha_kind`, `name`, `version`, `description`, `host_patterns`, `capabilities`, `secret_fields`, `priority`, `workspace_dir`, `session_id`, `target_url`, `full_page`, `images`, `previous_answers`, `skills_dir`, `include_related_skills`, `capture_on_trigger` (default `true`), `sample`, `policy`, `trial`, `registry_index`, `registry_dir`, `artifact_url`, `notes`, `reason`. |

Every tool delegates to an existing UC-2 crate and adds only the MCP surface:
typed JSON schemas, session lifetime, and telemetry. No browser logic, selector
corpus, or interaction model is reimplemented here. The extension forge is a
trigger and a laboratory, not a template generator: it serves the
`autonomous-captcha-extension-forge` SKILL.md to the AI that discovered the
family, records live REA evidence, local OCR judge readings and the
reinforcement-learning corpus, validates and packages the extension the AI
wrote, and admits it to the catalogue through `uc-env`'s registry rules only
when the live trial gate is proven.

## Solver extensions

UC-2 ships a curated catalogue of eight Chrome Web Store resolvers plus the
REA capture suite and the local inpainting slider solver
(`uc_env::solvers::SOLVERS`, ten records). `mcp_uc_list_solvers` exposes it,
`mcp_uc_seed_session` downloads and installs packages, and
`mcp_uc_resolve_challenge` activates one through the `Extensions` CDP domain.

| Slug | Handles (capability) | Priority | Needs |
| :--- | :--- | :--- | :--- |
| `raptor-recaptcha` | reCAPTCHA image grid (`recaptcha`, `detection`) | 10 | none |
| `raptor-turnstile` | Turnstile (`turnstile`, `detection`) | 12 | none |
| `nonecap-hcaptcha` | hCaptcha image grid, drag and point challenges (`hcaptcha`, `detection`) | 14 | none |
| `inpainting-slider` | slider (`slider`, `detection`) | 16 | none (local unpacked) |
| `captcha-helper` | text, numeric, grid, slider (`image-text`, `numeric-text`, `image-grid`, `slider`, `detection`) | 20 | none |
| `captchax` | text (`image-text`, `detection`) | 24 | none |
| `blazcaptcha` | text (`image-text`, `detection`) | 28 | none |
| `auto-captcha-llm` | text, numeric (`numeric-text`, `image-text`) | 32 | BYOK provider, key, model |
| `rea-extractor` | capture (`capture`, `detection`) | 36 | none (local unpacked) |
| `universal-captcha-detector` | detection only (`detection`) | 40 | none |

reCAPTCHA and hCaptcha image grids are solved in the page by the Raptor
reCAPTCHA and NoneCap hCaptcha extensions: the extension opens the challenge,
clicks the tiles round after round and writes the token, and the server waits
for the token on the page (the `auto` and `extension` resolutions both pick the
catalogue solver by capability). Those solves can take minutes, so
`extension_timeout_secs` defaults to 240 for reCAPTCHA and hCaptcha and 45 for
the other families. NoneCap's free tier registers once per network per day, so
from a shared egress the extension can report that the free solves for that
network were already claimed; an operator key or a different hCaptcha solver
covers that case. A different unpacked reCAPTCHA or hCaptcha extension can
still be passed in `solver_dirs`; it is driven as an operator-supplied solver
(`"operator_supplied": true`, `"solver": null`) so the result never claims a
catalogue solver did the work. Site-specific login autofill is the only family
with **no** extension in the catalogue, and `mcp_uc_list_solvers` reports that
gap under `uncovered_kinds`. UC fills login forms itself through CDP
`Input.insertText`, so no extension is needed for that.

The catalogue is not only what this build compiled in. `mcp_uc_list_solvers`
merges the index published by
[uc-solver-registry](https://github.com/usemanusai/uc-solver-registry) over the
built-in records, so an extension can be added, updated, or removed by a pull
request there. `UC_SOLVER_REGISTRY` names the index (an HTTPS URL or a path) and
`UC_SOLVER_REGISTRY_OFFLINE=1` skips the network. A registry that cannot be
reached is reported in the answer under `registry.error` and the built-in
catalogue is used - a network failure never fails the call.

An uncovered family is developed into a solver extension with
`mcp_uc_autonomous_captcha_extension_forge`, the trigger for the
`autonomous-captcha-extension-forge` skill. `action: "trigger"` (default) with
`captcha_kind` (a puzzle kind, `auto`, or the name of a new family) and a
kebab-case `slug` serves the SKILL.md to the AI that discovered the family,
creates the workspace and reports which catalogue records already claim the
capability. The AI writes the Manifest V3 extension itself in `extension/`,
guided by live REA capture (`action: "capture"`: snapshot, HAR, API, OpenAPI
and headful screenshots), the existing local OCR tier with its shipped 11-judge
panel (`action: "ocr"`), and the reinforcement-learning knowledge base
(`action: "sample"` records real observations with timing, arithmetic checks,
visual-signature clusters over every screenshot and linked OCR readings;
`action: "evaluate"` replays policy candidates; `action: "trial"` records live
canary trials and promotes a policy only when its offline gate passed and its
trials are proven, at least 10 trials at 80% or better, ~8/10).
`action: "validate"` checks the extension against the Manifest V3 and
catalogue rules, `action: "package"` writes a deterministic
`dist/<slug>-<version>.zip` with a pinned SHA-256, and `action: "register"`
admits the proven extension into the existing Google Chrome Extensions
catalogue (`uc-solver-registry`) only when validation passes, a policy is
promoted and the trial gate is proven. Registration takes `registry_dir` (a
`uc-solver-registry` checkout: the forge writes `registry/extensions/<slug>.json`,
rebuilds `registry/index.json` and refreshes the README records table exactly
like `npm run build`) or `registry_index` (a local `index.json` to merge into),
and `rollback` reverses it. The record is validated with the registry's own
rules at the next free priority slot; recognition families use the operator's
BYOK provider configured in the extension popup - the forge never writes an
API key.

`rea-extractor` is the REA capture suite (v4.4.0). It has no store listing: the
registry publishes it as a hosted archive pinned by SHA-256, so
`mcp_uc_seed_session` downloads it, refuses the bytes unless they hash to the
pinned digest, and unpacks the zip. An operator working on the extension can
still point `UC_REA_EXTENSION_DIR` at an unpacked directory and a `local`
record loads it in place instead. Either way its `chrome.storage.local`
document carries the target host and path (`ucTargetHost`, `ucTargetPath`) so
the capture run is scoped to the page under validation.

`inpainting-slider` is the UC inpainting slider solver
(`vendor/UC-2/chrome_extensions/inpainting_slider`): a Manifest V3 extension that
detects the slider popup, reads the background and piece images, locates the
inpainted gap with eleven cues fused into the continuity score and the ghost
fill curve plus a parabolic sub-pixel refinement, drives the handle with piece-position feedback
and a slope-tracked bracket refinement, reads the verify response through a
main-world fetch/XHR hook, and refreshes an ambiguous or rejected instance. Its
decision rule prefers a strong ghost or combined seam+hole peak, averages
continuity and smoothness when they agree, and otherwise uses piece mask fill
and cue margins to choose between continuity and a smoothness/anomaly
consensus; agreeing boundary, seam, and gradient cues are averaged into a
sparse-fill continuity pick or a solo ghost peak. It has no store listing: the image ships it at
`/opt/uc-extensions/inpainting_slider` and the built-in record points there.
On activation the tool writes `ucTargetHost`, `ucAutoSolve: true` and
`ucDragMode: "external"` into its `chrome.storage.local`; the extension then
publishes the target and handle geometry on `#uc-inpainting-slider-status` and
`mcp_uc_resolve_challenge` drags the piece through XTest (`xdotool`) when
available or `Input.dispatchMouseEvent` otherwise, refining with piece-position
feedback to within 0.3 px of the target before release. Without an MCP driver
the extension drags in the page with synthetic pointer events
(`ucDragMode: "synthetic"`), and it falls back to that when no driver picks the
target up. The tool reports the
run under `slider`: `state`, `verify_code`, `navigation`, `polls`, `published`,
`error`, one `drags` entry per trusted drag (`attempt`, `target`, `dx`,
`final_piece`, `residual_px`, `steps`, `elapsed_ms`, `aborted`, `piece_track`)
and a `trace` of the extension's published states (`poll`, `state`, `attempt`,
`verify_code`, `target`, `why`, `mode`, `log`). The extension's verify codes
are Aliyun's: `T001` pass,
`F015` wrong position, `F001` risk-policy block, `F024` automated input
detected.

Solver credentials come from the environment (`UC_AI_PROVIDER`, `UC_AI_API_KEY`, ...)
or from the `solver_secrets` argument, which overrides the environment per call.
Provider API keys are separate: pass `api_key` to `mcp_uc_resolve_challenge` or
set `UC_CAPTCHA_API_KEY`.

**Loading extensions on modern Chrome.** Branded Chrome 137 and later ignore
`--load-extension`, and the `--disable-features=DisableLoadExtensionCommandLineSwitch`
workaround stopped working in Chrome 139. The supported path is
`Extensions.loadUnpacked` over the browser-level CDP connection, which needs
`--enable-unsafe-extension-debugging`. `mcp_uc_browser_launch` passes both flags
and loads every `extension_dirs` entry after Chrome is up, reporting the
resulting IDs under `extensions`.

**Configuring them before the first navigation.** Chrome only wakes a solver's
service worker once its popup has run, and the packages read their settings from
that context. `mcp_uc_browser_launch` therefore opens each loaded package's
`popup.html` in its own page, writes its `chrome.storage` document there, and
closes it - reporting what it configured under `extension_config`.

### Local OCR tier

Text CAPTCHAs are read on the CPU before any paid path is tried. UC-2 ships an
OCR tier that runs over a stdin/stdout command contract, so
`mcp_uc_resolve_challenge` captures the CAPTCHA image, reads it locally, types
the answer and submits. It runs before the solver extensions in
`resolution: "auto"`, and `resolution: "ocr"` forces it.

`rapidocr` does not declare its inference engine, so install both:

```sh
pip install rapidocr onnxruntime     # or build the image with UC_OCR_DEPS=1
```

Without them the tier returns no reading and the switchboard moves on, so the
integration is inert rather than broken.

The tier does not trust a single read. Eleven judges - raw, greyscale, 2x,
greyscale 2x, binarised, binarised inverted, sharpened, ink-band cropped, rotated
both ways and the detector - vote with their own confidence, and the leading
text must hold 85% of that confidence with at least two judges behind it. A
second panel of different renderings (greyscale 3x, adaptive threshold, blurred
rescale, inverted frame, wider rotations, greyscale ink-band crop and the
detector) must then reach the same string before anything is typed. Votes are
folded with case ignored, so judges that agree on the characters and differ only
about a letter's case count as one answer.

The step says what it can prove and no more:

```json
{"path": "ocr", "enabled": true, "image_found": true, "image_bytes": 8366,
 "text": "KGH2S", "score": 0.9997, "typed": true, "verified": false,
 "submitted": true, "submit": {"method": "click",
 "selector": "button[data-uc-captcha-submit], input[data-uc-captcha-submit]"}}
```

`verified` stays `false`. A text CAPTCHA has no token to read back, so nothing
local can prove the target accepted the answer, and a high OCR score on
distorted text is not the same as being right. Compare the page after the call
if you need certainty. Submission clicks the form's submit button when it has
one, because implicit submission on Enter is unreliable for multi-field forms.

## Session model

MCP calls are independent messages, so a launched browser has to outlive the
`tools/call` that started it. `mcp_uc_browser_launch` returns a `session_id`;
every other tool accepts it and falls back to the most recently launched session
when it is omitted. Single-browser workers stay free of bookkeeping, and
concurrent sessions still work. Caller-supplied `session_id` and
`profile_directory` values must be single safe path components; duplicate
session ids are rejected before Chrome launches.

![The session model: an ARTEX worker talks JSON-RPC to the uc-mcp server, which drives the UC-2 crates and the ARTEX recording proxy](docs/assets/session-model.svg)

## Configuration

Every knob is an environment variable (or the `--settings` flag), because ARTEX
passes configuration through the `env` block of its `mcp_servers` row.

| Variable | Default | Purpose |
| :--- | :--- | :--- |
| `UC_SETTINGS_PATH` | unset | UC-2 settings document, either plain JSON or the GUI's encrypted envelope. Applies the OpenRouter key (`OPENROUTER_API_KEY`) and Claude proxy URL/model (`ANTHROPIC_BASE_URL`, `CLAUDE_PROXY_MODEL`) when the matching environment variables are unset, and loads the proxy list when proxies are enabled in the settings. `--settings` overrides the path. |
| `UC_DATA_DIR` | platform data dir | Base directory for the telemetry database and profiles. |
| `ARTEX_EGRESS_PROXY_URL` | unset | Explicit egress proxy. When unset, `HTTPS_PROXY`/`HTTP_PROXY` are used, then `socks5://172.17.0.1:40001` (the host WARP SOCKS forwarder). |
| `HTTPS_PROXY`, `HTTP_PROXY` | unset | Task-scoped proxy exported by ARTEX; `HTTPS_PROXY` wins over `HTTP_PROXY`. |
| `UC_MCP_TELEMETRY_DB` | `<data dir>/uc-mcp-telemetry.sqlite` | Tool-call ledger. |
| `UC_MCP_PROFILE_ROOT` | `<data dir>/uc-mcp-profiles` | Isolated Chrome profiles. |
| `UC_MCP_FORGE_ROOT` | `<profile root's parent>/uc-mcp-forge` | Root directory holding the extension-forge workspaces (`<slug>/` with `session.json`, `evidence/`, `ocr/`, `knowledge/`, `trials.jsonl`, `extension/`, `dist/`, `record.json`, `registration.json`). `workspace_dir` overrides the workspace for one call. |
| `UC_FORGE_SKILLS_DIR` | unset (compiled-in `skills/`) | Directory holding skill folders (`<name>/SKILL.md`); when set, `trigger` serves the forge and related skills from disk instead of the compiled-in text. The `skills_dir` argument overrides it per call. |
| `UC_MCP_CHROME_BINARY` | discovered | Chrome executable. |
| `UC_MCP_MAX_SESSIONS` | `8` | Concurrent browser ceiling. |
| `UC_MCP_TOOL_TIMEOUT_SECS` | `300` | Per-call deadline. |
| `UC_OCR_ENABLED` | `true` | Local CPU OCR tier for text CAPTCHAs. |
| `UC_OCR_COMMAND` | `python -m ai_captcha.ocr_cli --stdin --json` | One-shot OCR child command. |
| `UC_OCR_DAEMON_COMMAND` | `python -m ai_captcha.ocr_daemon --stdio` | Persistent OCR child command. |
| `UC_OCR_PERSISTENT` | on | `0` runs one OCR process per image. |
| `UC_OCR_MIN_CONFIDENCE` | `0.62` | Reading below this is discarded. |
| `UC_OCR_EARLY_EXIT_SCORE` | `0.90` | Ladder early-exit score passed to the child. |
| `UC_OCR_MODE` | `line` | `line` for single-line text, `detect` for layout. |
| `UC_OCR_CONSENSUS` | off | `1` requires two variants to agree. |
| `UC_OCR_PANEL` | on | `0` disables the judge panel. |
| `UC_OCR_VOTE_SHARE` | `0.85` | Confidence share the leading text must exceed. |
| `UC_OCR_VERIFY` | on | `0` skips the confirming cross-check panel. |
| `UC_OCR_VERIFY_SHARE` | `0.85` | Confidence share the confirming panel must exceed. |
| `UC_OCR_MODEL_TYPE` | unset | `lite` selects RapidOCRLite's bundled weights (OpenRAIL-M; explicit opt-in). |
| `UC_OCR_TEXT_SCORE` | `0.0` | Engine-side box score floor. |
| `UC_OCR_MIN_PANEL_VOTES` | `2` | Judges that must back the answer. |
| `UC_CAPTCHA_SERVICE` | `capsolver` | Default challenge provider. |
| `UC_CAPTCHA_API_KEY` | unset | Provider API key. |
| `UC_SOLVER_REGISTRY` | published registry URL | Solver index URL or path. |
| `UC_SOLVER_REGISTRY_OFFLINE` | unset | `1` skips the registry network fetch. |
| `UC_REA_EXTENSION_DIR` | `%USERPROFILE%\.mcp\rea-chrome-extension` | Unpacked REA capture extension directory. |
| `UC_INPAINTING_SLIDER_EXTENSION_DIR` | `/opt/uc-extensions/inpainting_slider` | Unpacked inpainting slider solver directory. Any local solver can be redirected with `UC_<SLUG>_EXTENSION_DIR`. |
| `UC_AI_PROVIDER` | unset | BYOK solver provider. |
| `UC_AI_API_KEY` | unset | BYOK solver key (or `<PROVIDER>_API_KEY`). |
| `UC_AI_MODEL` | unset | BYOK solver model. |
| `UC_AI_BASE_URL` | unset | BYOK solver endpoint. |
| `UC_AI_MODELS_PATH` | `<install root>/engine/registry/ai_models.json` | BYOK model catalogue override. |
| `UC_OPENAI_API_KEY`, `UC_ANTHROPIC_API_KEY`, `UC_GEMINI_API_KEY`, ... | unset | Provider-specific BYOK keys; each provider also accepts its conventional unprefixed key. |
| `UC_CAPTCHA_STATS_PATH` | platform data dir | CAPTCHA solver statistics document. |
| `UC_FINGERPRINT_OS` | host OS | Device-profile OS family (`windows`, `macos`, or `linux`) used for generated User-Agent, platform, and WebGL. |
| `UC_FINGERPRINT_PATCHES` | `1` | Master switch for the per-profile stealth payload; `0` keeps native CDP overrides and skips JS patches. |
| `UC_FINGERPRINT_WEBGL` | `1` | WebGL vendor/renderer patch; `0` leaves WebGL untouched. |
| `UC_FINGERPRINT_CANVAS` | `1` | Canvas `getImageData`/`toDataURL` noise; `0` disables. |
| `UC_FINGERPRINT_AUDIO` | `1` | Audio analyser noise; `0` disables. |
| `UC_AUTOMATION_PROFILE` | `<install root>/temp_sessions/_uc_isolation` | Isolated automation profile root used by uc-browser launch helpers. |
| `UC_ROOT` | executable directory | UC installation root for portable layouts. |
| `OPENROUTER_API_KEY` | unset | OpenRouter key for the Claude proxy bridge; also read from `UC_SETTINGS_PATH`. |
| `ANTHROPIC_BASE_URL` | `http://localhost:8080` | Claude proxy bridge base URL. |
| `ANTHROPIC_AUTH_TOKEN` | `test` | Claude proxy bridge bearer token. |
| `CLAUDE_PROXY_MODEL` | `gemini-3-flash` | Claude proxy bridge model. |
| `RUST_LOG` | `info` | Log filter; logs go to stderr so STDIO stays clean. |

`UC_OCR_ADJUDICATE`, `UC_OCR_REQUIRE_MODEL` and `UC_OCR_CONFIRM_*` are read by
the `uc` CLI's Python dispatcher, not by this server: the MCP OCR tier
(`uc-captcha::ocr` plus `ai_captcha.ocr_cli`) reads only the `UC_OCR_*` rows
above. Set them where `uc` runs, not in the `uc-mcp` environment.

## Limitations

- **Cloudflare managed challenges and Turnstile need residential egress.** The
  decision is made from IP reputation, TLS and browser fingerprint, and a
  proof-of-work token - there is no puzzle to solve, so no browser configuration
  changes the outcome from a datacenter ASN. Point the task at a residential or
  mobile egress and the same challenge clears. `mcp_uc_resolve_challenge` reports
  each path's outcome honestly rather than claiming a solve it did not get;
  [docs/artex-deployment.md](docs/artex-deployment.md) has the measured results
  and the egress options.
- **Image-grid CAPTCHAs are covered by extensions.** reCAPTCHA grids are solved
  by `raptor-recaptcha`, hCaptcha grids by `nonecap-hcaptcha`; both click the
  tiles in the page, may take minutes, and need the solver loaded before the
  page navigates (`mcp_uc_browser_launch` loads and configures it first). When
  a solver produces no token, `skills/captcha-vision-solve/` lets the agent's
  own vision model classify the tiles and click them by coordinate.
- **The local OCR tier needs its Python dependencies.** Without `rapidocr`
  *and* `onnxruntime` installed it reports no reading and the switchboard falls
  through to the next path. In the forge, `action: "ocr"` still records the tier
  configuration, the refusal and the candidate shortlist, and never invents a
  reading.
- **A newly registered solver record is visible after a restart.**
  `mcp_uc_list_solvers` merges `UC_SOLVER_REGISTRY` over the built-in
  catalogue once per process. After the forge's `action: "register"` writes the
  catalogue, restart the server (or run it with `UC_SOLVER_REGISTRY` pointing
  at the rebuilt `index.json`) before expecting the record in
  `mcp_uc_list_solvers`; the forge's `register` result says so in `next_steps`.
- **The forge's live-trial gate counts per version and promoted policy.** A
  policy is promoted only when its offline replay gate passed (at least 5 real
  samples, precision >= 0.8, recall >= 0.5, math accuracy >= 0.9) and its live
  trials for the current session version are proven (at least 10 trials at
  80% or better). Bumping the version with a re-trigger starts a new trial
  count; the trial ledger is append-only and contradictory trials are rejected.
- **Explicit selectors are strict by default.** `mcp_uc_locate_element` with
  `explicit_selector` rejects a topological or lower-tier fallback when
  `strict_explicit` is `true` (the default), returning `resolved: false`,
  `fallback: true`, `requested_selector`, `fallback_selector`, and
  `rejected_selector`. Callers that intentionally accept a fallback must pass
  `strict_explicit: false`; the fallback metadata is still attached.
- **Challenge stage and blocked-page signals are diagnostics.** `challenge_stage`
  classifies the extension verdict into clear, page, inline-form, inline-or-page,
  or generic stages, and mixed page+inline signals stay on the page-challenge
  path. `blocked_page` only examines the title and challenge summary; a route
  must combine it with configured `blocked_text` and the URL before classifying
  an egress or risk block.
- **Cross-origin iframe interaction is coordinate-based.** `mcp_uc_locate_element`
  searches every frame and honors `frame_path`; selector-based
  `mcp_uc_interact_human` actions work in the main document and same-origin
  iframes. For a cross-origin iframe, use the reported frame and click by
  `target_x` / `target_y`.
- **Slider drags need real X11 input for Aliyun.** When `DISPLAY` is set and `xdotool` is on `PATH`, `mcp_uc_resolve_challenge` drives the slider with XTest (`xdotool mousemove`/`mousedown`/`mouseup`) mapped from the Chrome window geometry; otherwise it falls back to CDP mouse events. Aliyun rejects synthetic in-page drags (`F024`) and CDP-driven drags (`F001`/`F015`) more often than XTest, so the image installs `xdotool` alongside `Xvfb`; if `xdotool` is missing, the driver falls back to CDP mouse events. Deployments can pass `proxy_bypass` for hosts that must use direct egress while the rest of the browser traffic stays on the proxy.
- **Slider challenges are verified from the widget, not a token.** Slider
  families write no hidden token field, so `mcp_uc_resolve_challenge` reads the
  widget leaving the page plus the extension's published state and verify code;
  `T001` clears, `F015` means the piece was rejected, and `F001` is a risk block
  that needs a long pause and a fresh instance. A risk block is decided by the
  site's fingerprinting, so the same headful, desktop-UA, post-captcha-stealth
  profile that clears a clean run is what clears it.
- **Provider solving needs a key.** The `provider` path is inert without
  `UC_CAPTCHA_API_KEY` or the `api_key` argument to `mcp_uc_resolve_challenge`.
  Provider names are validated (`capsolver`, `2captcha`, `anticaptcha`,
  `local`); `local` has no API client and skips the provider path, so use
  `resolution: "ocr"` for local OCR. ARTEX's runner profile rejects
  credential-shaped environment names, so pass `api_key` per call (or bake the
  key into an image layer). BYOK solver credentials use `solver_secrets` the
  same way.

## Skills

`skills/` carries agent-agnostic `SKILL.md` workflows for building and running
automated login routes with the UC-2-MCP tools. Each skill is self-contained
and works with any AI coding agent that can read a skill folder and call the
`uc` MCP server.

| Skill | What it covers |
| :--- | :--- |
| `autonomous-multi-target-route-synthesis` | Map and build a complete login route for one target or a batch/list of targets, then iterate from evidence. |
| `autonomous-capability-audit` | Derive fingerprint, stealth, egress, challenge, extension, and interaction requirements from live tool evidence. |
| `autonomous-challenge-forge` | Detect unseen/failing challenges, capture evidence, forge or adapt a solver, replay, register, and fall back. |
| `autonomous-self-healing-route` | Classify route drift (including strict selector fallback, challenge-stage, blocked-page, OCR-retry, official-domain, and marketing-false-positive classes), patch minimally, canary, and roll back on regression. |
| `autonomous-identity-egress-lattice` | Allocate one unique profile/fingerprint/egress binding per account attempt and clean it up. |
| `autonomous-capture-learning-loop` | Turn REA captures, screenshots, and telemetry into a redacted corpus and validate strategy improvements. |
| `autonomous-objective-navigator` | Reach and verify the post-login objective, capture the complete REA inventory (HTML/innerHTML/outerHTML, DOM/storage/meta/links/scripts/frames, selectors, anti-bot, HAR, API/OpenAPI, accessibility, screenshots, telemetry) at landing and objective states, and deliver through the selected channel. |
| `autonomous-bulk-scheduler` | Run a durable queue with leases, retries, cooldowns, heartbeats, crash recovery, and safe backup/requeue for incomplete evidence or delivery. |
| `autonomous-evidence-delivery` | Deliver complete evidence bundles and failure alerts through any channel adapter resolved from environment variables/config first (chat, email, webhook, object storage, filesystem, custom), with an optional interactive menu fallback, allow-lists, verification, and optional pinning. |
| `autonomous-credential-intake` | Discover, receive, parse (text/files/databases/documents/archives/images/OCR), normalize, deduplicate, validate, and quarantine credentials from any configured source channel. |
| `autonomous-full-login-route` | Run the complete A-Z route pipeline from intake through mapping, audit, implementation, full REA capture, verification, channel-agnostic delivery, and deployment, with strict explicit-selector checks, challenge-stage handling, blocked-page classification, OCR reload/`retry_text` handling, solver submit ownership, and multi-signal official-domain success verification. |
| `autonomous-rea-full-capture` | Export the full live REA capture inventory, including authenticated routes, HAR, API/OpenAPI, DOM/storage/meta/links/scripts/frames, HTML/innerHTML/outerHTML, visible text, selectors, anti-bot verdicts, screenshots, accessibility, and telemetry. |
| `autonomous-reinforcement-learning` | Turn real captures into a provenance-tagged corpus and mathematically evaluate/adapt challenge and route policies with replay, canary, and rollback. |
| `autonomous-captcha-extension-forge` | Trigger the forge for an uncovered CAPTCHA family: the discovering AI captures live REA evidence, reads the OCR judge panel, writes the Manifest V3 extension itself, learns from real samples (visual screenshots, timing, arithmetic, logic), proves it in live trials (~8/10), packages it, and registers it in the Google Chrome Extensions catalogue only when every gate passes. |
| `captcha-vision-solve` | Look at an image-grid CAPTCHA (reCAPTCHA v2/enterprise, hCaptcha, select-all-images widgets) with the agent's own vision model and click the tiles by coordinate when no solver extension produced a token. |

All fifteen skills are also bundled as a plugin-ready folder at
`plugins/uc-autonomous-login/` (`plugin.json`, `README.md`, and synchronized
`skills/<name>/SKILL.md` copies). Copy individual folders from `skills/` into
`.agents/skills/` (or another agent skills directory), or add the plugin folder
through Settings → MCP & plugins. After editing a canonical skill, run
`scripts/sync-autonomous-login-bundle.sh` to refresh the bundle; it copies
every `skills/<name>/SKILL.md` folder, so the bundle cannot fall behind the
table above. Bundle-level trigger eval prompts live in `evals/evals.json`.
Skills are target- and channel-agnostic: evidence capture defaults
to the complete REA inventory (HAR, API/OpenAPI, DOM/storage/meta/links/
scripts/frames, HTML/innerHTML/outerHTML, visible text, selectors, anti-bot
verdicts, accessibility, screenshots, telemetry), and delivery resolves the
channel from environment variables/config first (for example
`UC_DELIVERY_CHANNEL`, `UC_DELIVERY_ADAPTER`, `UC_DELIVERY_DESTINATION`,
`UC_EVIDENCE_CAPTURE_MODE`, and `UC_INTAKE_SOURCES`) with an optional
interactive menu fallback instead of assuming Telegram. Unattended runs record
`delivery_unconfigured` rather than waiting for input.

## Deploying into ARTEX

ARTEX runs stdio MCP servers as **per-task containers**, not as child processes
of the worker. The container entrypoint is `artex-mcp-bridge`, which spawns this
server and re-exposes its tools over a task-private socket. The deployment unit
is a container image, not a binary path.

**[docs/artex-deployment.md](docs/artex-deployment.md)** covers it end to end.
The short version:

```sh
# base image, from the ARTEX-RAVERSE checkout
docker build -f Dockerfile.mcp-rea --target runtime -t artex-mcp-runtime:local .

# this repository, with the UC-2 submodule populated
docker build -t artex-mcp-uc:local .
```

```json
{
  "uc": {
    "image": "artex-mcp-uc:local",
    "command": "/usr/local/bin/uc-mcp",
    "args": ["--transport", "stdio"],
    "env": { "RUST_LOG": "info", "UC_MCP_MAX_SESSIONS": "2" },
    "memory_mib": 4096
  }
}
```

Under the name `uc`, the tools reach the agent as `mcp__uc__mcp_uc_browser_launch`
and so on.

Three constraints shape the deployment:

- **The rootfs is read-only.** Profiles and telemetry go to `/workspace`, which
  the image sets through `UC_MCP_PROFILE_ROOT` and `UC_MCP_TELEMETRY_DB`.
- **Capabilities are dropped**, so Chrome's namespace sandbox cannot start.
  In the Linux container both launch modes pass `--no-sandbox`;
  `headless_mode: true` also adds `--headless=new`, and `headless_mode: false`
  starts an `Xvfb` display on demand (`crates/uc-mcp/src/display.rs`) and
  reports it as `display`.
- **The runner profile rejects credential-shaped env names** (`*_KEY`,
  `*_TOKEN`, `*_PASSWORD`, `*_SECRET`), so captcha provider keys and BYOK
  credentials cannot be supplied there. The secret-free extension resolvers and
  the in-browser path still work.

### Egress proxy

ARTEX exports the task's scoped proxy as `HTTP_PROXY`/`HTTPS_PROXY` and omits
`ALL_PROXY`, because Chromium prefers `all_proxy` and cannot parse the `socks5h`
scheme it carries. The bridge passes the container environment through. At
launch, an explicit `egress_proxy` argument that differs from the default wins
(an empty value disables the proxy); otherwise the runtime override set by
`mcp_uc_configure_proxy` wins, then the rotator list loaded by that tool, then
the environment resolution below:

1. `ARTEX_EGRESS_PROXY_URL`, when set explicitly
2. `HTTPS_PROXY`, `https_proxy`, `HTTP_PROXY`, `http_proxy`
3. `socks5://172.17.0.1:40001`, the host WARP SOCKS forwarder

Inside a task container the second step wins, so every launch binds that task's
own proxy and its evidence lands in the right recording proxy.

The optional `services/egress-mesh/mesh_bridge.py` helper pulls a scraped proxy
pool, filters hosting ASNs, probes real page loads and Cloudflare clearance
through the browser probe, and serves the survivors in
`mcp_uc_configure_proxy` shape at `/api/egress/configure-proxy-args`. It never
uses the operator's own connection as egress.

### Anti-polling configuration

ARTEX classifies `mcp__*` tools automatically, so the overrides below are
optional. They matter when a tool's name alone would mislead the classifier -
`mcp_uc_resolve_challenge` blocks for tens of seconds and must not count as a
polling streak.

```text
ARTEX_ANTIPOLL_READ_TOOLS=mcp__uc__mcp_uc_browser_stealth,mcp__uc__mcp_uc_locate_element,mcp__uc__mcp_uc_list_sessions,mcp__uc__mcp_uc_list_solvers
ARTEX_ANTIPOLL_WAIT_TOOLS=mcp__uc__mcp_uc_resolve_challenge
ARTEX_ANTIPOLL_MUTATE_TOOLS=mcp__uc__mcp_uc_interact_human,mcp__uc__mcp_uc_navigate,mcp__uc__mcp_uc_browser_launch,mcp__uc__mcp_uc_autonomous_captcha_extension_forge
```

The values must be the **qualified** names. ARTEX matches these lists with
`strings.EqualFold` against the full `mcp__server__tool` string, so the bare
`mcp_uc_resolve_challenge` from the design document never matches.

## Development

```bash
cargo test -p uc-mcp                                 # 191 unit tests
python -m unittest discover -s services/egress-mesh -p 'test_*.py'  # 4 egress bridge tests
node scripts/mcp-smoke.js target/debug/uc-mcp        # 119 MCP conformance checks
node scripts/mcp-http-e2e.js target/debug/uc-mcp     # 14 HTTP transport and CLI checks
node scripts/mcp-browser-e2e.js target/debug/uc-mcp  # 54 real-browser checks
node scripts/mcp-solver-e2e.js target/debug/uc-mcp   # 43 solver-extension checks
```

`scripts/mcp-smoke.js` spawns the binary, performs the `initialize` handshake,
asserts the `tools/list` schemas against the documented contract, executes real
tools, and checks that caller mistakes surface as `-32602 invalid_params`.

`scripts/mcp-http-e2e.js` checks `--list-tools`, `--version`, and `--settings`,
starts the server with `--transport http`, and drives `initialize`,
`tools/list`, and a tool call over Streamable HTTP.

`scripts/mcp-browser-e2e.js` serves a local login page and drives a real headless
Chrome through the tools: launch, stealth (asserting `navigator.webdriver` is
`false`), the first three locator tiers, strict explicit-selector rejection and
permissive fallback metadata, iframe resolution and interaction, typing with
human WPM timing, a Bézier click, a scroll, the accessibility tree with
`max_depth`, inline and full-page PNG screenshots, navigation, evidence
`challenge_stage`/`blocked_page` checks on a normal and an access-denied page,
and teardown. It needs a Chrome installation and takes about thirty seconds.

`scripts/mcp-solver-e2e.js` downloads the Raptor reCAPTCHA, NoneCap hCaptcha,
Raptor Turnstile and Captcha Helper packages from the Chrome Web Store, seeds a
profile with them, launches Chrome, asserts all four loaded over CDP and that
the post-launch configurator wrote each one's storage in its own popup context,
then drives `mcp_uc_resolve_challenge` down the extension path: reCAPTCHA
routes to Raptor reCAPTCHA, hCaptcha to NoneCap hCaptcha, Turnstile to Raptor
Turnstile, an image family routes to Captcha Helper and reports `cleared: false`
with the unverifiable note, a page with no challenge widget is never reported
as cleared, and a pinned solver that cannot handle the family is refused. It
needs network access to the Chrome Web Store and runs in CI on every pull
request.

### Layout

```
crates/uc-mcp/src/
├── main.rs        CLI, logging, transport selection
├── lib.rs         public surface and the tool-name registry
├── config.rs      environment configuration and settings document
├── display.rs     Xvfb display lifecycle for headful launches
├── error.rs       error taxonomy and JSON-RPC mapping
├── frame.rs       frame-aware script evaluation for iframe resolution and interaction
├── network_capture.rs  CDP Network recorder, HAR 1.2, API/OpenAPI, redaction
├── redact.rs      URL and credential redaction for tool output
├── session.rs     browser session registry
├── state.rs       shared server state
├── telemetry.rs   SQLite tool-call ledger and export
├── transport.rs   STDIO and Streamable HTTP
├── server.rs      tool registry and handshake metadata
└── tools/         one module per UC-2 subsystem, plus network.rs, solvers.rs, and extension_forge/
    └── extension_forge/
        ├── mod.rs        tool arguments, action dispatch and lifecycle tests
        ├── workspace.rs  session state, workspace paths, family and vocabulary validation
        ├── skill.rs      SKILL.md loader (compiled-in or UC_FORGE_SKILLS_DIR) and trigger payload
        ├── evidence.rs   live REA capture into evidence/ (snapshot, HAR, API, OpenAPI, screenshot)
        ├── ocr.rs        local OCR tier runs into ocr/readings.jsonl
        ├── visual.rs     PNG decode, dHash/aHash fingerprints and the visual-signature map
        ├── rl.rs         verdict classification, arithmetic check and deterministic reward
        ├── knowledge.rs  real samples into knowledge/samples.jsonl and visuals.json
        ├── policy.rs     policy candidates, replay metrics, offline gate and promotion
        ├── trials.rs     live canary ledger and the ~8/10 proof gate
        ├── validate.rs   Manifest V3 validation of the AI-written extension
        ├── package.rs    deterministic zip packaging with a pinned SHA-256
        └── registry.rs   uc-solver-registry record, index, README table, register and rollback
```

### Notes on the design document

The specification this was built against is a design target, not a description of
the current repositories. Where it and the real crates disagreed, the crates won;
[docs/design-notes.md](docs/design-notes.md) records each decision.

## Licence

MIT, matching UC-2.
