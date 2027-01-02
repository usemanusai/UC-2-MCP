---
name: autonomous-captcha-extension-forge
description: "Use this skill whenever a new, unique, or unsupported CAPTCHA family is spotted and UC-2-MCP needs a complete Google Chrome extension solver built autonomously from scratch, tested against the live challenge, packaged, and added to the existing solver extensions catalog. It covers current Manifest V3 research, extension architecture, solver logic, verification hooks, replay/live canary testing, packaging, SHA-256 pinning, catalog registration, and end-to-end proof with no placeholders For a solver adapter that does not require a new Google Chrome extension, use autonomous-challenge-forge."
metadata:
  mcps: uc
---

# Autonomous CAPTCHA extension forge

When UC-2-MCP encounters a CAPTCHA family that no existing solver handles, build
a complete Google Chrome extension solver from scratch, prove it solves the
real challenge, package it, and register it in the existing solver extensions
catalog. The skill covers the entire lifecycle from research through catalog
verification.

The process is:

evidence intake -> dependency/API research -> extension architecture ->
solver implementation -> verification and error handling -> packaging ->
real replay and live canary -> catalog registration -> catalog verification ->
documentation and cleanup.

Do not stop at a design, skeleton, prototype, or partial extension. Do not
finalize until the extension loads, solves the real challenge, passes replay
and live verification with zero unresolved errors, and is discoverable through
`mcp_uc_list_solvers`.

## Full-execution contract

- Complete every phase and sub-phase; never finalize with missing files,
  stubbed methods, or unresolved errors.
- Use real captured challenge evidence, real browser sessions, real extension
  loading, and real verification results. Never use mocks, fake data, dummy
  values, simulations, demo modes, placeholders, `TODO` markers, or simplified
  logic.
- Before writing any extension or dependency code, research the current Chrome
  Extensions Manifest V3 APIs and every dependency through Context7
  (`resolve-library-id` then `query-docs`) and live web search. Do not rely on
  training-history API behavior.
- Write complete production code: modular folders, typed interfaces, full
  error handling, retries, timeouts, storage schema, messaging protocol,
  validation, and tests. Use current Manifest V3 patterns and the minimum
  permissions needed for the challenge host scope.
- Prefer Rust for any native helper, local bridge, CLI, packaging tool, or
  backend component. Use JavaScript or TypeScript for Chrome extension runtime
  code where the browser platform requires it. Research Rust crates through
  Context7 and live web search before adding them. Use custom free ports after
  checking availability; never use common default ports.
- Never include remote code, obfuscated payloads, credential exfiltration, or
  unnecessary host permissions. The extension must be auditable and scoped to
  the authorized challenge hosts.
- Update the project documentation and catalog metadata for every extension
  file, manifest field, storage key, capability, host pattern, secret field,
  and version change.
- Close every browser session and clean temporary profiles after tests.

## Inputs

| Input | Source |
| :--- | :--- |
| Challenge evidence | `autonomous-challenge-forge` and `autonomous-rea-full-capture`: family, widget signatures, DOM/iframe structure, snapshots, screenshots, verdict/codes, success signals, timing, host patterns. |
| Target scope | Authorized challenge hosts, test URLs, test accounts/session, egress/identity policy. |
| Existing catalog | Built-in solver catalogue and external solver registry schema/records; existing extension layout and UC-2 expectations. |
| Packaging target | Local unpacked directory, hosted archive URL, or store record; version and checksum requirements. |
| Constraints | Attempt/refresh policy, required storage keys, optional external driver protocol, no-secret rules. |

## UC-2-MCP tool map

| Tool | Forge role |
| :--- | :--- |
| `mcp_uc_autonomous_captcha_extension_forge` | Develop the complete Manifest V3 extension for the family: manifest, solver engine, content script, background service worker, popup, PNG icons, README, pinned zip (`dist/<slug>-<version>.zip`), and the validated `record.json` (optionally merged into a registry `index.json`). |
| `mcp_uc_list_solvers` | Inspect catalog records, capabilities, host scopes, secret fields, priority, and whether the new family is uncovered. |
| `mcp_uc_seed_session` | Prepare isolated profiles and install/unpack extension packages. |
| `mcp_uc_list_sessions` | Verify sessions/profiles and detect leaks. |
| `mcp_uc_configure_proxy` | Bind/validate egress for replay and live canary. |
| `mcp_uc_browser_launch` | Load the unpacked extension through the supported Chrome extension-loading path and record extension IDs/configuration. |
| `mcp_uc_browser_stealth` | Test stealth timing with the extension active. |
| `mcp_uc_navigate` | Reach the real challenge page for replay and live canary. |
| `mcp_uc_capture_page_evidence` | Capture challenge DOM/iframe/verdict evidence and verify post-solve state. |
| `mcp_uc_extract_accessibility_tree` | Inspect widget structure and frames during development. |
| `mcp_uc_locate_element` | Resolve widget elements/frames and test selectors. |
| `mcp_uc_interact_human` | Perform human-shaped actions for verification or fallback paths. |
| `mcp_uc_resolve_challenge` | Activate and exercise the extension solver; inspect solver path, verdict, codes, and success signals. |
| `mcp_uc_screenshot` | Capture pre/post challenge visual evidence. |
| `mcp_uc_export_telemetry` | Export tool-call and solver statistics for verification. |
| `mcp_uc_browser_close` | Close sessions and release resources. |

## Phase 1 - Research current APIs and catalog conventions

1. Use Context7 `resolve-library-id` for Chrome Extensions documentation and
   `query-docs` for:
   - Manifest V3 required/optional keys and minimum Chrome version;
   - background service worker lifecycle and event listeners;
   - content scripts, isolated vs MAIN worlds, `all_frames`, `run_at`,
     `match_origin_as_fallback`;
   - `chrome.runtime` messaging, `chrome.tabs.sendMessage`, storage, scripting,
     and host permissions;
   - any browser API used by the solver (fetch/XHR hooks, storage, tabs,
     windows, alarms, offscreen documents, declarativeNetRequest).
2. Use live web search for current Chrome release behavior, Manifest V3
   changes, extension loading constraints, and dependency versions.
3. Inspect the existing solver catalog implementation and record schema:
   - built-in `SolverExtension` fields: `id`, `slug`, `name`, `store_url`,
     `version`, `fragments`, `capabilities`, `priority`, `host_patterns`,
     `secret_fields`, `bundle_patches`, `local_path`, `artifact`, `notes`;
   - external registry schema version 1: `RegistryIndex` with `schema_version`,
     `generated_at`, `count`, `extensions`; `RegistryExtension` with `slug`,
     `name`, `version`, `kind` (`solver` or `capture`), `source`
     (`store`, `local`, or `artifact`), `capabilities`, `priority`,
     `host_patterns`, `secret_fields`, `bundle_patches`, `notes`, `maintainer`,
     `min_uc_version`; artifact source fields `url`, `sha256`, `format`,
     `size_bytes`.
4. Inspect existing extension conventions for storage keys, status elements,
   verify hooks, popup configuration, manifest structure, and package layout.
5. Record every researched API constraint and version in the extension design
   document before writing code.

## Phase 2 - Design the extension architecture

Design the complete extension before implementation:

- **Identity:** name, slug, version, description, icons, minimum Chrome
  version, manifest version 3.
- **Permissions:** minimum required permissions and host permissions scoped to
  the observed challenge hosts. Avoid `<all_urls>` unless the challenge truly
  appears across arbitrary hosts and the catalog host scope requires it.
- **Background:** service worker with event listeners for install/startup,
  messages, storage changes, alarms/retries, and cleanup. No persistent
  in-memory assumptions.
- **Content scripts:** isolated-world script for DOM/state and messaging; MAIN
  world script only when page-world hooks are required (for example fetch/XHR
  response capture or token/verify-code observation). Declare frame behavior
  explicitly.
- **UI:** popup/options page for configuration and status; icons; optional
  status element/attribute used by UC-2 external driver when the solver needs
  trusted pointer control.
- **Messaging:** typed request/response protocol between content scripts,
  service worker, popup, and any external driver; include request ids,
  timeouts, validation, and error propagation.
- **Storage:** versioned storage schema in `chrome.storage.local`; document
  keys used for target host/path, auto-solve/driver mode, solver parameters,
  and status; validate and migrate stored values.
- **Solver pipeline:** detect widget, challenge family, and
  `challenge_stage` (page challenge, inline form CAPTCHA, or post-submit
  challenge); capture required images/DOM/geometry; compute solution; execute
  interaction or publish target geometry for the external driver; report
  submit ownership (`submitted: true` only when the extension clicked the
  form submit control, `false` when it only filled an answer field); read
  token/verify response; distinguish empty OCR reading, misread/rejection
  text, wrong answer, and expired instance; verify success signal;
  refresh/retry ambiguous/rejected instances; clean up observers and timers.
- **Host scoping:** match the observed challenge host patterns and reject
  activation outside configured target host/path.
- **Security:** no remote code, no secret storage, no credential access, no
  data exfiltration, no unnecessary permissions, CSP-compliant code.

## Phase 3 - Implement the extension from scratch

Start from `mcp_uc_autonomous_captcha_extension_forge`: pass the observed
family (`captcha_kind`, or `auto` for the general extension that claims every
routed family), the kebab-case `slug`, `host_patterns` for the observed
challenge hosts, `selectors` overrides where the widget DOM differs from the
family defaults, and `vision_provider`/`vision_model`/`vision_base_url` when
recognition needs them. One call writes the complete package and returns the
generated files, the manifest, the packaged archive hash, the registry record,
and its validation result:

- `manifest.json` - Manifest V3, scoped `host_permissions`, `storage`;
- `src/solver.js` - shared solver engine (detect, click, grid, text, slider,
  points, rotate, audio);
- `src/content.js` - content script for every frame;
- `src/background.js` - service worker: settings, BYOK vision/transcription
  bridge, solve statistics;
- `src/popup.html`, `src/popup.css`, `src/popup.js` - operator popup;
- `icons/icon{16,48,128}.png`;
- `README.md`, `forge.json`, `record.json`, and `dist/<slug>-<version>.zip`
  with its SHA-256.

The forge never writes an API key: recognition steps call the operator's BYOK
vision provider configured in the extension popup. When the generated solver
does not yet handle an observed quirk, extend `src/solver.js`/`src/content.js`
and the injected `FORGE_DEFAULTS.selectors`, then forge again or edit the
files. Never ship placeholders, stubs, or simplified logic.

Implement complete solver logic for the observed family:

1. Detect the widget/state reliably and ignore unrelated pages.
2. Extract all required challenge data (images, tiles, gap/background/piece,
   prompts, tokens, verify endpoints, DOM geometry, frame offsets).
3. Compute the solution deterministically with full bounds/error handling.
4. Drive the interaction using the family-appropriate mechanism: trusted
   pointer path via UC-2 external driver when supported, extension pointer
   events with human-shaped motion, or page-native submit path.
5. Read the real verify response/token/verdict code; distinguish success,
   wrong answer, empty OCR reading, OCR rejection text, risk block, expired
   instance, and infrastructure error.
6. Report `submitted` on the final solver step and expose whether the solver
   filled only or clicked submit, so the route can click submit when needed.
7. Refresh/reinitialize only when policy requires; avoid infinite loops, and
   surface `retry_text` markers plus empty-reading outcomes so the route can
   reload the form for a fresh challenge.
8. Expose status through the agreed status element/storage/message channel so
   UC-2-MCP can read target/handle/verdict/challenge-stage state.
9. Clean up observers, timers, listeners, and injected nodes on completion or
   unload.

## Phase 4 - Build and test against real challenge evidence

1. Write replay/unit tests using real captured challenge samples; never use
   fabricated images, fake verdicts, or mock browser responses.
2. Validate manifest schema, file references, permissions, host patterns,
   storage schema, message protocol, and error paths.
3. Load the extension in real Chrome through `mcp_uc_browser_launch` using the
   supported extension-loading path and verify returned extension IDs and
   configuration.
4. Run the extension against the real authorized challenge page:
   - `mcp_uc_seed_session`, `mcp_uc_configure_proxy`, `mcp_uc_browser_launch`,
     `mcp_uc_navigate`;
   - capture pre-challenge evidence with `mcp_uc_capture_page_evidence` and
     `mcp_uc_screenshot`;
   - activate the solver through `mcp_uc_resolve_challenge` with the matching
     capability and inspect the solver path, verdict/codes, token/widget state,
     `submitted` flag, and post-challenge page;
   - capture post-solve evidence (including `challenge_stage`) and
     `mcp_uc_export_telemetry`;
   - repeat enough real attempts to prove determinism, fill-only vs
     fill-and-submit behavior, empty-reading/rejection retry behavior, and
     failure classification.
5. Verify no console errors, service worker errors, missing resources,
   permission errors, storage errors, or leaked listeners/timers remain.
6. Record real metrics: load success, activation success, solve/verified rate,
   verdict-code accuracy, submit-ownership accuracy, empty-reading/rejection
   retry behavior, latency, and failure classes.

## Phase 5 - Package and version

1. Set the final version and update manifest/README/catalog metadata; forge
   again with the final `version` so the archive name, manifest, record, and
   README stay in sync.
2. Produce the packaged artifact required by the catalog source type:
   - local unpacked directory with complete files; or
   - hosted zip/crx archive with deterministic contents and version - the
     forge writes `dist/<slug>-<version>.zip` when `package` is true
     (default).
3. Read the lowercase hex SHA-256 and exact byte size from the forge result
   (`package.sha256`, `package.size_bytes`) or recompute them from the final
   artifact.
4. Verify the archive unpacks to a valid Manifest V3 extension and loads in
   Chrome through `mcp_uc_browser_launch`/`mcp_uc_seed_session`.
5. Record packaging commands, hashes, and verification output in the extension
   documentation.

## Phase 6 - Register in the existing extensions catalog

Register the extension through the catalog mechanism that matches its source:

### External solver registry

`record.json` written by the forge is already a validated `RegistryExtension`
record at the next free priority slot; copy it into the registry
(`registry/extensions/<slug>.json`), or pass `registry_index` to the forge to
merge it into an `index.json` in place. The record fields are:

- `slug`: stable unique slug;
- `name`: extension display name;
- `version`: exact packaged version;
- `kind`: `solver` for a challenge solver;
- `source`: `local` with directory path, `store` with store id/url, or
  `artifact` with `url`, lowercase hex `sha256`, `format` (`zip`/`crx`), and
  `size_bytes`;
- `capabilities`: exact capability names supported by the extension (for
  example the observed challenge family capability);
- `priority`: rotation preference consistent with catalog ordering;
- `host_patterns`: host suffixes where the extension is allowed to run;
- `secret_fields`: required operator secret field names, empty when none;
- `bundle_patches`: required literal patches only when the packaged source
  needs autonomous defaults;
- `notes`: concise rationale and coverage statement;
- `maintainer` and `min_uc_version`: ownership and minimum compatible UC-2
  release.

Validate `schema_version` (1), `count` matching `extensions`, capability names,
coherence rules, and index JSON before publishing. Update any catalog tests
and documentation required by the registry repository.

### Built-in catalog

When the extension is bundled or local to this repository, add a complete
`SolverExtension` record to the built-in catalogue with all fields: `id`,
`slug`, `name`, `store_url`, `version`, `fragments`, `capabilities`, `priority`,
`host_patterns`, `secret_fields`, `bundle_patches`, `local_path` or `artifact`,
and `notes`. Update catalogue tests, docs, solver list expectations, and any
catalog count references.

## Phase 7 - Verify catalog integration end to end

1. Call `mcp_uc_list_solvers` and confirm the new extension appears with the
   correct slug, name, version, capability, host scope, priority, secret
   fields, and source/artifact metadata.
2. Confirm `uncovered_kinds` no longer includes the family when the extension
   is the matching solver, or that the family is now covered by the new
   record.
3. Run `mcp_uc_resolve_challenge` on the real challenge and verify the catalog
   selects and drives the new extension, reporting the expected solver and
   success signal.
4. Verify `mcp_uc_seed_session` installs/unpacks the extension and checks its
   SHA-256 when artifact-backed.
5. Re-run replay tests, live canary, and regression checks against existing
   catalog solvers to ensure no priority/rotation regression.
6. Update project documentation, catalog docs, configuration references, and
   test counts where applicable.

## Failure taxonomy

| Condition | Required response |
| :--- | :--- |
| Manifest or MV3 API error | Fix against current Context7/web docs; revalidate manifest and load. |
| Extension fails to load in Chrome | Inspect launch/extension IDs and Chrome logs; fix manifest/path/permissions; retest. |
| Solver misdetects widget | Re-capture real evidence; tighten detection to observed host/widget signatures. |
| Wrong answer or rejected verdict | Analyze real verify codes; fix solver computation or refresh logic; replay. |
| Risk block or automation detection | Inspect interaction/stealth/egress behavior; use trusted pointer/external driver where required; do not hammer. |
| Token/verify hook misses | Fix MAIN-world hook and response parsing; verify real network/fetch behavior. |
| Host scope too broad or wrong | Narrow manifest/catalog host patterns to observed challenge hosts; retest scoping. |
| Secret or credential leakage risk | Remove from extension code/storage; re-audit permissions and storage. |
| Catalog schema rejection | Fix record fields/coherence; validate index and rerun catalog checks. |
| SHA-256 or size mismatch | Recompute from final artifact; update record; verify install. |
| Existing solver regression | Restore priority/rotation behavior; isolate the new record's scope. |

## Completion criteria

The extension forge is complete only when:

- current Manifest V3 documentation and dependencies were researched through
  Context7 and live web search;
- the extension was forged with `mcp_uc_autonomous_captcha_extension_forge`
  (or extended from its output), is fully implemented with modular files and
  no placeholders, mocks, fake data, or simplified logic, and its
  `record.json` validates against the registry rules;
- it loads in real Chrome through UC-2-MCP and solves the real authorized
  challenge with proven success signals;
- real replay tests and live canary pass with no unresolved errors;
- packaged artifact hashes/sizes are verified and documented;
- the extension is registered in the existing catalog with complete metadata
  and appears correctly in `mcp_uc_list_solvers`;
- existing solvers and routes pass regression checks;
- documentation, catalog tests, and configuration match the implementation;
- all sessions/profiles are cleaned and no secrets leaked.
