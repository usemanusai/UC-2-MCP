---
name: autonomous-captcha-extension-forge
description: "Trigger and playbook for a CAPTCHA family no catalogue record covers: call mcp_uc_autonomous_captcha_extension_forge action \"trigger\" to receive this SKILL.md, then, as the AI that discovered the family, capture live REA evidence, read the challenge with the existing local OCR judge panel, develop the complete Manifest V3 Google Chrome extension yourself, record real observations into the autonomous-reinforcement-learning knowledge base (visual screenshots, timing, arithmetic, logic, OCR links), replay policies, prove the extension in live trials (~8/10), and register it in the existing Google Chrome Extensions catalogue (uc-solver-registry) only when every gate passes. Fully compatible with ARTEX; Rust preferred for any native helper; no mocks or placeholders. For a solver adapter that does not require a new Google Chrome extension, use autonomous-challenge-forge."
metadata:
  mcps: uc
---

# Autonomous CAPTCHA extension forge

When UC-2-MCP meets a CAPTCHA family that no catalogue record handles, the
discovering AI - you - builds the Google Chrome extension solver itself. The
`mcp_uc_autonomous_captcha_extension_forge` tool is the **trigger** and the
**laboratory**, not a template generator: `action: "trigger"` serves this
SKILL.md, creates the forge workspace and reports which catalogue records
already claim the family; every later action records real data, validates what
you wrote, and gates admission into the existing Google Chrome Extensions
catalogue (`usemanusai/uc-solver-registry`).

The process is:

trigger -> live REA capture -> OCR judge readings -> extension design and
implementation -> real observations into the reinforcement-learning knowledge
base -> policy replay -> live canary trials (~8/10) -> validation -> packaging ->
catalogue registration -> end-to-end verification and rollback on regression.

Do not stop at a design, skeleton, prototype, or partial extension. Do not
finalize until the extension you wrote loads in real Chrome, solves the real
authorized challenge, is proven by live trials under a promoted policy, and is
registered in the catalogue (or a real blocker is reported honestly).

## Full-execution contract

- Complete every phase and sub-phase; never finalize with missing files,
  stubbed methods, or unresolved errors.
- Use real captured challenge evidence, real browser sessions, real extension
  loading, and real verification results. Never use mocks, fake data, dummy
  values, simulations, demo modes, placeholders, `TODO` markers, or simplified
  logic.
- You are the author of the extension: the forge never writes solver code for
  you. Write the manifest, service worker, content scripts, popup, icons and
  README in the workspace's `extension/` directory from what you observed.
- Use the `autonomous-reinforcement-learning` skill for the learning loop:
  record every real observation as a sample, map every visual screenshot
  signature (dHash/aHash clusters), check timing and arithmetic, replay policy
  candidates, and only promote a policy whose offline gate passed and whose
  live trials are proven (~8/10).
- Use the existing local OCR tier and its shipped 11-judge panel (plus the
  8-judge confirming panel) through `action: "ocr"`; record its votes, share,
  agreement, score and candidate shortlist, and link the readings to samples.
- Use live REA capture data through `action: "capture"` on a headful Chrome
  session: page snapshot, HAR 1.2, API inventory, OpenAPI 3.1, and real
  screenshots. Never a headless browser for live verification.
- Before writing any extension or dependency code, research the current Chrome
  Extensions Manifest V3 APIs and every dependency through Context7
  (`resolve-library-id` then `query-docs`) and live web search. Do not rely on
  training-history API behavior.
- Write complete production code: modular folders, typed interfaces, full error
  handling, retries, timeouts, storage schema, messaging protocol, validation,
  and tests. Use current Manifest V3 patterns and the minimum permissions needed
  for the challenge host scope.
- Prefer Rust for any native helper, local bridge, CLI, packaging tool, or
  backend component. Use JavaScript or TypeScript for Chrome extension runtime
  code where the browser platform requires it. Research Rust crates through
  Context7 and live web search before adding them. Use custom free ports after
  checking availability; never use common default ports.
- Never include remote code, `eval`, `new Function`, obfuscated payloads,
  embedded credentials, credential exfiltration, or unnecessary host
  permissions. The extension must be auditable and scoped to the authorized
  challenge hosts.
- Fully compatible with ARTEX: the tool runs as the `mcp__uc__` stdio/HTTP MCP
  server inside the per-task container, uses the task's egress and headful
  Chrome display, and records every action in telemetry. Add
  `mcp__uc__mcp_uc_autonomous_captcha_extension_forge` to the worker's
  anti-polling override list where the deployment keeps one.
- Update the project documentation and catalogue metadata for every extension
  file, manifest field, storage key, capability, host pattern, secret field,
  and version change.
- Close every browser session and clean temporary profiles after tests.

## Inputs

| Input | Source |
| :--- | :--- |
| Discovered family | The `mcp_uc_resolve_challenge` / `mcp_uc_list_solvers` answer that reported the uncovered or failing family, plus the `captcha_kind` you pass to `trigger` (a uc-captcha kind or alias, `auto`, or the name of a new family). |
| Live evidence | `action: "capture"` on the live headful Chrome session (`mcp_uc_browser_launch`, `mcp_uc_navigate`) or the full `autonomous-rea-full-capture` inventory. |
| OCR readings | `action: "ocr"` over the captured screenshots and any challenge images you saved into the workspace. |
| Learning corpus | `action: "sample"` for every real observation: outcome, verdict, timing, arithmetic check, screenshot, OCR reading, policy. |
| Existing catalogue | `mcp_uc_list_solvers`, `trigger`'s `catalogue.records`, and the `uc-solver-registry` schema. |
| Registration target | A `uc-solver-registry` checkout (`registry_dir`) or a local `index.json` (`registry_index`); optionally an `artifact_url` for a hosted package. |

## Workspace layout

`trigger` creates one workspace per slug under the forge root
(`UC_MCP_FORGE_ROOT`, default `<profile root's parent>/uc-mcp-forge`), or at
`workspace_dir` when you pass it:

```text
<forge_root>/<slug>/
  session.json            family, metadata, counters, status, gates
  evidence/               live REA capture
    page-evidence.json    full redacted page evidence record
    summary.json          compact capture summary with artifact digests
    screenshots/          shot-NNNN.png (headful Chrome screenshots)
    network/              har.json, api.json, openapi.json
  ocr/readings.jsonl      one OCR judge-panel reading per image
  knowledge/samples.jsonl real observations (the RL corpus)
  knowledge/visuals.json  visual-signature clusters (dHash/aHash) over every screenshot
  knowledge/policies.json policy candidates, status and replay gates
  knowledge/replay.json   latest offline replay evaluation
  trials.jsonl            live canary trial ledger
  extension/              the Manifest V3 extension YOU write
  dist/<slug>-<version>.zip  deterministic package with pinned SHA-256
  record.json             the uc-solver-registry record written at registration
  registration.json       register / rollback history
```

## UC-2-MCP tool map

| Tool / action | Forge role |
| :--- | :--- |
| `mcp_uc_autonomous_captcha_extension_forge` `action: "trigger"` (default) | Serve this SKILL.md and the related skills, create or load the session, report catalogue coverage and the next priority preview, auto-capture when a browser session is live, auto-OCR when `images` are given. |
| `action: "capture"` | Capture live REA page evidence from the headful Chrome session: snapshot, HAR, API, OpenAPI, screenshot under `evidence/`. |
| `action: "ocr"` | Run the existing local OCR tier with its shipped 11-judge panel; record votes, share, agreement, score and the candidate shortlist under `ocr/readings.jsonl`. |
| `action: "sample"` | Record one real observation into `knowledge/samples.jsonl`: outcome, verdict class, timing, arithmetic check, reward, visual cluster and linked OCR reading. |
| `action: "evaluate"` | Create/update a policy candidate over the OCR gate, math check, timing, interaction and verdict vocabulary, then replay every policy over the real samples and write `knowledge/replay.json`. |
| `action: "trial"` | Record one live canary trial for the current version; a policy is promoted only when its offline gate passed and its trials are proven (~8/10). |
| `action: "validate"` | Static validation of the extension you wrote: Manifest V3, referenced files exist, real PNG icons with matching dimensions, no remote code or eval, no embedded credentials, catalogue-valid session metadata. |
| `action: "package"` | Build `dist/<slug>-<version>.zip` deterministically (sorted entries, fixed timestamps, Deflated) and pin its SHA-256 and byte size. |
| `action: "register"` | Admit the proven extension into the catalogue (`registry_dir` or `registry_index`) after every gate passes; writes `record.json` and the registration history. |
| `action: "rollback"` | Remove a registered record from the catalogue, rebuild the index and README table, and keep the workspace for further training. |
| `action: "status"` | Report the session, knowledge summary, policies, trial gate and every blocking reason. |
| `mcp_uc_browser_launch` / `mcp_uc_navigate` | Keep a headful Chrome session on the authorized challenge page for capture, live trials, and verification. |
| `mcp_uc_capture_page_evidence` | The same REA evidence the forge records, for ad-hoc inspection outside the workspace. |
| `mcp_uc_resolve_challenge` | Exercise the route and the new extension; read the solver path, verdict/codes, `submitted` flag, and `challenge_stage`. |
| `mcp_uc_seed_session` | Prepare isolated profiles and install/unpack extension packages. |
| `mcp_uc_list_solvers` | Inspect catalogue records and verify the new record after restart (`UC_SOLVER_REGISTRY` points at the rebuilt index). |
| `mcp_uc_list_sessions` | Verify sessions/profiles and detect leaks. |
| `mcp_uc_configure_proxy` | Bind/validate egress for capture and live trials. |
| `mcp_uc_browser_stealth` | Test stealth timing with the extension active. |
| `mcp_uc_extract_accessibility_tree` | Inspect widget structure and frames during development. |
| `mcp_uc_locate_element` | Resolve widget elements/frames and test selectors. |
| `mcp_uc_interact_human` | Perform human-shaped actions for verification or fallback paths. |
| `mcp_uc_screenshot` | Capture pre/post challenge visual evidence. |
| `mcp_uc_export_telemetry` | Export tool-call and solver statistics for verification. |
| `mcp_uc_browser_close` | Close sessions and release resources. |

Related skills: `autonomous-reinforcement-learning` (the learning, reward,
policy replay and promotion rules), `autonomous-rea-full-capture` (the complete
REA inventory), `autonomous-challenge-forge` (solver adapters that are not a
new Chrome extension). `trigger` returns their names, descriptions and digests;
pass `include_related_skills: true` to include their full text.

## Phase 1 - Trigger the forge and read the discovered family

1. Call `mcp_uc_autonomous_captcha_extension_forge` with `action: "trigger"`,
   `slug` (kebab-case, 2-64 characters), `captcha_kind` (the canonical kind or
   alias you observed, `auto` for a general extension, or the name of a new
   family), `host_patterns` for the observed challenge hosts, `capabilities`
   and `secret_fields` when the family needs them, and optionally
   `workspace_dir`.
2. Read the returned `skill.content` (this file), `family`, `catalogue`
   (records already claiming the capability, or none), `priority_preview`,
   `vocabularies`, `gates`, and `workspace` paths.
3. Inspect the existing catalogue with `mcp_uc_list_solvers` and the
   `uc-solver-registry` schema. Research current Manifest V3 APIs and any
   dependency through Context7 and live web search; record each constraint in
   your design notes inside the workspace (not in the extension package).
4. Keep the session metadata in sync by re-triggering with updated
   `version`, `name`, `description`, `host_patterns`, `capabilities`,
   `secret_fields` or `priority`. A slug stays bound to its first family.

## Phase 2 - Capture live REA evidence from the headful session

1. Launch or reuse a headful Chrome session on the authorized challenge host
   (`mcp_uc_browser_launch`, `mcp_uc_navigate`). Never use a headless browser
   for live evidence or trials.
2. Call `action: "capture"` with the browser `session_id` (or pass
   `session_id`/`target_url` at `trigger` time for auto-capture). The forge
   records `evidence/page-evidence.json`, `evidence/summary.json`, the HAR 1.2,
   API inventory and OpenAPI 3.1 under `evidence/network/`, and a real
   screenshot under `evidence/screenshots/shot-NNNN.png`.
3. Read the evidence: challenge stage, blocked-page signals, selectors, login
   form, frames, scripts, resource hosts, network endpoints and the screenshot
   visual fingerprint. Capture again after every meaningful state change
   (challenge shown, after a solve attempt, after success or rejection).
4. When the challenge needs deeper inspection, use `mcp_uc_extract_accessibility_tree`,
   `mcp_uc_locate_element` and `mcp_uc_screenshot` against the same session.

## Phase 3 - Read the challenge with the local OCR judge panel

1. Call `action: "ocr"` with `images` (absolute or workspace-relative paths)
   and any `previous_answers` context; an empty `images` list reads every
   captured screenshot.
2. The existing local OCR tier runs with its shipped 11-judge panel and the
   8-judge confirming panel when enabled. Each reading records `text`,
   `score`, `variant`, `mode`, `elapsed_ms`, `agreement`, `votes`, `share`,
   `candidates` (the judge shortlist), the tier configuration and the image
   fingerprint under `ocr/readings.jsonl`.
3. Use the readings to understand what the challenge asks (text, numeric,
   arithmetic, tile labels, prompt wording) and to choose the OCR gate your
   policy will require (`min_votes`, `min_share`, `min_score`,
   `require_reading`). When the backend declines an image, the refusal reason
   and the candidate shortlist are recorded - never invent a reading.

## Phase 4 - Design and write the Manifest V3 extension yourself

Write the extension into the workspace's `extension/` directory. You own every
file; the forge only validates, packages and registers it.

1. Design the extension before coding:
   - **Identity:** `name`, `slug`, `version` (must equal the session version),
     `description`, icons, `manifest_version: 3`.
   - **Permissions:** minimum required permissions and `host_permissions`
     scoped to the observed challenge hosts. Avoid `<all_urls>` unless the
     challenge truly appears across arbitrary hosts.
   - **Background:** service worker with `chrome.runtime.onInstalled`,
     message handling, storage changes, alarms/retries and cleanup. No
     persistent in-memory assumptions.
   - **Content scripts:** isolated-world script for DOM/state and messaging;
     MAIN-world script only when page-world hooks are required (for example
     fetch/XHR response capture or token/verify-code observation). Declare
     `all_frames` and `run_at` explicitly.
   - **UI:** popup/options page for operator configuration (BYOK provider,
     model, key stored in `chrome.storage.local` by the operator; never
     embedded in the package) and status.
   - **Messaging:** typed request/response protocol between content scripts,
     service worker and popup, with request ids, timeouts, validation and
     error propagation.
   - **Storage:** versioned schema in `chrome.storage.local`; document every
     key; validate and migrate stored values.
   - **Solver pipeline:** detect widget, family and `challenge_stage`; capture
     the required images/DOM/geometry; compute the solution (visual model,
     arithmetic check, tile labels from the OCR readings, gap/piece geometry);
     drive the interaction with human-shaped pointer/typing where the page
     requires it; read the token/verify response; distinguish success, wrong
     answer, empty reading, rejection text, risk block, expired instance and
     infrastructure error; verify the success signal; refresh/retry ambiguous
     instances with bounded attempts; clean up observers and timers.
   - **Host scoping and security:** activate only on configured target hosts;
     no remote code, no `eval`, no `new Function`, no embedded credentials,
     no data exfiltration, CSP-compliant code.
2. Write modular files, for example:
   - `manifest.json` - Manifest V3, scoped `host_permissions`, `storage`;
   - `src/background.js` - service worker: settings, messaging, solve
     statistics, retry policy;
   - `src/content.js` - content script for every frame;
   - `src/solver.js` - the solver logic you designed from the evidence;
   - `src/popup.html`, `src/popup.css`, `src/popup.js` - operator popup;
   - `icons/icon16.png`, `icons/icon48.png`, `icons/icon128.png` - real PNGs
     with those exact dimensions;
   - `README.md` - operator documentation.
3. Any native helper, local bridge, CLI, packaging tool or backend component is
   written in Rust (a new crate or module in the project, not a throwaway
   script). Chrome runtime code stays JavaScript/TypeScript.
4. If the challenge changes, capture again, read again, and extend the
   extension files; re-run `action: "validate"` until it reports `valid: true`
   with no problems.

## Phase 5 - Record real observations into the reinforcement-learning knowledge base

Follow the `autonomous-reinforcement-learning` skill. Every real attempt -
from the extension, the local OCR tier, the route, or a manual probe - becomes
one sample through `action: "sample"`:

1. Required: `outcome` (`solved`, `rejected`, `wrong_answer`, `risk_block`,
   `expired`, `no_reading`, `infra_error`, `credential_rejection`,
   `false_success`).
2. Record the evidence you actually have: `screenshot` (fingerprinted into
   `knowledge/visuals.json`; similar screenshots cluster by dHash/aHash so
   every visual layout of the family is mapped), `url`/`host`, `prompt`,
   `verdict`/`verdict_code`, `math_expression`, `answer`, `expected_answer`,
   `solve_ms`/`capture_ms`/`verify_ms`/`total_ms`, `attempts`, `retries`,
   `challenge_stage`, `solver_path`, `policy_id`, `ocr_reading_id` (or the
   latest reading for the same screenshot), and `notes`.
3. The forge computes and stores the verdict class, the arithmetic check
   (`uc_captcha::puzzle::extract_arithmetic_expression`/`evaluate_arithmetic`),
   the deterministic reward and its components, the visual cluster, and the
   linked OCR summary. `credential_rejection` is excluded from solver reward;
   `false_success` is invalid for training.
4. Read the `knowledge` summary returned by each sample (outcomes, mean
   reward, mean solve time, math accuracy, visual clusters). Record enough
   real samples that every visual cluster and failure class is represented -
   at least five valid samples before any policy can pass the offline gate.

## Phase 6 - Evaluate policies and prove the extension in live trials (~8/10)

1. Use `action: "evaluate"` to create or update a policy candidate with
   `policy: {name, description, params, parent}`. Parameters cover the OCR
   gate (`ocr.require_reading`, `min_votes`, `min_share`, `min_score`), the
   arithmetic gate (`math.require_correct`), timing (`timing.solve_timeout_ms`,
   `settle_ms`, `poll_ms`), interaction (`interaction.pointer`, `click_order`,
   `submit`) and the verdict vocabulary (`verdict.success_codes`,
   `risk_codes`, `wrong_codes`). With no `policy`, `evaluate` replays every
   existing policy.
2. Read the replay result: per-policy precision, recall, accuracy, Wilson
   lower bound, success rate, mean/p50/p90 solve time, OCR vote statistics,
   math accuracy, visual cluster coverage, rejections by gate, and the offline
   gate verdict (`passed`, `reasons`, `thresholds`: at least 5 real samples,
   precision >= 0.8, recall >= 0.5, math accuracy >= 0.9, recall regression
   tolerance 0.05 against the baseline). A passing candidate becomes `canary`;
   a failing one with enough samples becomes `quarantined`.
3. Run live canary trials against the real challenge with the extension loaded
   in headful Chrome and record each one with `action: "trial"`:
   `success`, `verdict`/`verdict_code`, `solve_ms`, `total_ms`, `screenshot`,
   `ocr_text`, `policy_id` (defaults to the promoted policy or the baseline),
   `url`, `attempt`, `notes`. A trial whose verdict contradicts its outcome is
   rejected - record the real outcome.
4. The trial gate needs at least 10 live trials for the current version and
   policy with a success rate of at least 0.8 (~8/10). A policy is promoted
   only when its offline gate passed and its trials are proven; promoting a new
   policy supersedes the previous one and records the rollback target. Never
   fabricate or cherry-pick trials: the ledger is append-only and auditable.
5. Repeat Phase 4/5/6 until the promoted policy is proven on the real
   challenge with zero unresolved errors. If the extension regresses, record
   the failing trials and samples, fix the extension, bump `version` with a
   re-trigger (trials count per version), and prove the new version.

## Phase 7 - Validate, package and register into the Google Chrome Extensions catalogue

1. Run `action: "validate"`. It must return `valid: true`. It checks
   `manifest.json` (Manifest V3, name, version matching the session,
   description, background service worker, popup, content scripts, web
   accessible resources, CSP), that every referenced file exists inside
   `extension/`, that every icon is a real PNG with the declared dimensions,
   that no source file contains remote code (`importScripts`/`<script src>`
   from http(s), `eval`, `new Function`, `document.write`) or embedded
   credential material, and that the session's slug, version, host patterns,
   capabilities and secret fields are catalogue-valid (a solver record cannot
   claim `capture`; the known family's required capability must be claimed).
2. Run `action: "package"`. It writes `dist/<slug>-<version>.zip`
   deterministically and pins `sha256` and `size_bytes` on the session. The
   archive carries the extension files at its root (manifest first-class,
   no workspace files, no hidden files).
3. Run `action: "register"` with either:
   - `registry_dir`: a `uc-solver-registry` checkout. The forge writes
     `registry/extensions/<slug>.json`, rebuilds `registry/index.json` from
     every record (priority then slug, canonical JSON: sorted keys, two-space
     indent, trailing newline) and refreshes the README records table between
     `<!-- records:start -->` and `<!-- records:end -->` exactly like
     `npm run build`; or
   - `registry_index`: a local `index.json` to merge the record into.
   Pass `artifact_url` (https) to make the record an `artifact` source pinned
   to the package digest, or omit it for a `local` source pointing at
   `extension/`. `priority` defaults to the next free even slot after the
   built-in and target records; `notes` defaults to a generated summary
   (1-600 characters) and `reason` is recorded in the registration history.
4. Registration refuses unless: validation passes, a policy is promoted, the
   promoted policy's live trial gate is proven for the current version, the
   slug is not a built-in record or already registered, the priority is free,
   and the composed catalogue passes `uc_env::registry::validate_index`.
5. In the registry checkout run `npm run validate`, `npm run build:check` and
   `npm test`; fix anything they report and open the catalogue pull request
   with the extension package and record. For a hosted artifact, publish the
   zip at `artifact_url` first so CI's digest check passes.

## Phase 8 - Verify the catalogue integration end to end

1. Restart the MCP server (or run it with `UC_SOLVER_REGISTRY` pointing at the
   rebuilt `index.json`) so `mcp_uc_list_solvers` loads the new record, and
   confirm the slug, name, version, capabilities, host patterns, priority,
   secret fields and source metadata.
2. Confirm `mcp_uc_resolve_challenge` selects and drives the new extension on
   the real challenge and reports the expected solver and success signal.
3. Verify `mcp_uc_seed_session` installs/unpacks the extension and checks its
   SHA-256 when artifact-backed; verify the unpacked zip loads in real Chrome
   through `mcp_uc_browser_launch`.
4. Run `action: "status"` and confirm `gates.ready_to_register` is true, the
   session status is `registered`, and the registration history records the
   event.
5. If the record causes a regression or the extension fails after
   registration, run `action: "rollback"` (with the same `registry_dir` /
   `registry_index`, or omit them to reuse the recorded target). Rollback
   removes the record, rebuilds the index and README table, records the
   rollback event, and keeps the workspace for further training.
6. Update project documentation, catalogue docs, configuration references, and
   test counts where applicable; clean sessions and profiles.

## Failure taxonomy

| Condition | Required response |
| :--- | :--- |
| Manifest or MV3 API error | Fix against current Context7/web docs; revalidate with `action: "validate"` and load. |
| Extension fails to load in Chrome | Inspect launch/extension IDs and Chrome logs; fix manifest/path/permissions; retest headful. |
| Solver misdetects widget | Re-capture real evidence; tighten detection to the observed host/widget signatures; revalidate. |
| Wrong answer or rejected verdict | Read the verdict class and live trial ledger; fix solver computation or refresh logic; record the failing samples and trials. |
| Risk block or automation detection | Inspect interaction/stealth/egress behavior; use trusted pointer/external driver where required; do not hammer. |
| OCR reading missing or refused | Check the recorded tier configuration and candidate shortlist; install `requirements-ocr.txt` or set `UC_OCR_COMMAND`; never invent a reading. |
| Policy offline gate fails | Read `knowledge/replay.json` reasons (samples, precision, recall, math accuracy, regression); record more real samples or fix the gate parameters. |
| Trial gate not proven | Record the remaining real live trials; the gate needs >= 10 trials at >= 0.8 for the current version and promoted policy. |
| Token/verify hook misses | Fix MAIN-world hook and response parsing; verify real network/fetch behavior. |
| Host scope too broad or wrong | Narrow manifest/catalogue host patterns to the observed challenge hosts; retest scoping. |
| Secret or credential leakage risk | Remove from extension code/storage; re-audit permissions and storage; validation rejects embedded credentials. |
| Catalogue schema rejection | Fix record fields/coherence; re-run `action: "validate"` and the registry scripts. |
| SHA-256 or size mismatch | Recompute from the final package with `action: "package"`; update the record and artifact URL. |
| Existing solver regression | Roll back the record; restore priority/rotation behavior; isolate the new record's scope. |

## Completion criteria

The extension forge is complete only when:

- the trigger served this skill and the discovering AI wrote the complete
  Manifest V3 extension in `extension/` with modular files, no placeholders,
  mocks, fake data, or simplified logic;
- live REA capture evidence and local OCR judge-panel readings (11-judge panel,
  with the 8-judge confirming panel) are recorded in the workspace;
- real observations are recorded as RL samples with visual-signature clusters,
  timing, arithmetic checks and linked OCR readings;
- a policy is promoted with a passing offline gate and proven live trials
  (~8/10) for the current version;
- `action: "validate"` reports `valid: true`, `action: "package"` pins the
  SHA-256 and size, and `action: "register"` wrote the record into the
  catalogue with `npm run validate`, `npm run build:check` and `npm test`
  passing in the registry checkout;
- the extension loads in real Chrome and solves the real authorized challenge
  with proven success signals;
- `mcp_uc_list_solvers` exposes the new record after the registry index is
  loaded;
- existing solvers and routes pass regression checks;
- documentation, catalogue tests, and configuration match the implementation;
- all sessions/profiles are cleaned and no secrets leaked.
