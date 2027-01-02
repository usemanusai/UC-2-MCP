---
name: autonomous-evidence-delivery
description: "Use this skill whenever UC-2-MCP route results, full REA capture bundles, screenshots, extracted data, or final-failure alerts must be delivered to an approved destination and verified. Trigger for 'deliver results', 'send evidence', 'choose a delivery channel', 'delivery configuration', 'send to Slack/email/webhook/object storage/Telegram', 'failure alert with pin', 'approved destination', 'forbidden destination', 'verify delivery', or 'reliable evidence routing'. It resolves the delivery channel autonomously from environment variables or project configuration first, uses an optional user-friendly menu only as an interactive fallback when nothing is configured, enforces destination allow-lists and forbidden-destination blocking, redacts secrets, delivers complete evidence bundles through the selected adapter, verifies landed state, and records structured delivery results; do not use it for route generation, credential intake, or scheduler recovery."
metadata:
  mcps: uc
---

# Autonomous evidence delivery

Deliver the right evidence to the right destination and prove it landed. The
skill owns evidence selection, redaction, destination policy, channel adapter
selection, formatting, pinning when the channel supports it, retry, and
verification. It is channel-agnostic: Telegram, Slack, Discord, Teams, email,
webhook/HTTP APIs, cloud object storage, local filesystem/artifact stores, and
custom adapters are all peers. Never assume a channel or make Telegram the
default.

It is autonomous by default: resolve the channel and destination from
environment variables or project configuration, then send, verify, retry, and
report delivery status without asking a human. A user-friendly menu is only an
optional interactive fallback when no environment/config channel exists and a
human is present; unattended runs fail closed with an explicit
`delivery_unconfigured` record instead of waiting for input.

## Full-execution contract

- Execute every phase and sub-phase of this skill; do not finalize with partial work, unfinished checks, or unclassified outcomes.
- Use real tool calls, real targets, real evidence, and real results. Never use mocks, fake data, dummy values, simulations, demo modes, placeholders, TODO markers, or simplified logic.
- When implementing code, write complete modular typed production code with full error handling, retries, validation, persistence, and tests. Prefer Rust for backend, CLI, state, and native helpers; research dependencies and browser-extension APIs through Context7 and live web search before implementation; use maintained Rust GUI frameworks for GUI work and custom free ports after checking availability.
- Update project documentation wherever behavior, configuration, layout, or tests change.
- Work only on authorized targets; redact secrets; close every session and clean profiles.

## Non-negotiable rules

- Deliver only to destinations on the configured allow-list. Hard-block every
  forbidden destination even if another config includes it.
- Never send credentials, tokens, cookies, or full secret values in captions,
  messages, filenames, logs, or reports.
- Never assume a delivery channel and never default to one. Resolve the channel
  from environment variables, project configuration, or an explicit request.
  Ask the optional channel menu only when no configuration exists and the run
  is interactive; in unattended runs record `delivery_unconfigured` and fail
  closed.
- Never deliver to a public destination unless policy explicitly allows that
  destination; default to private or approved destinations.
- Verify landed state (item exists, expected destination, pinned when required
  and supported) before reporting success.
- Do not spam retries: cap delivery attempts and record failures.
- Respect pin policy: pin every alert when policy says 'pin all'; never
  auto-unpin a prior pinned item unless policy explicitly requires 'latest
  only.' If the selected channel has no pin capability, record
  `pinned: not_supported` instead of failing delivery.
- Deliver complete evidence by default, not screenshot-only evidence. Use the
  complete REA capture inventory from `autonomous-rea-full-capture` and
  `autonomous-objective-navigator`: bridge fields plus full-spectrum HAR,
  API/OpenAPI, DOM/storage, selector corpus, passive anti-bot, accessibility,
  screenshots, and telemetry.

## Autonomous channel resolution

Resolve the channel in this order:

1. Environment variables for the route/runtime (the autonomous default):
   - `UC_DELIVERY_CHANNEL` - channel family/id (chat, email, webhook,
     object_storage, filesystem, custom, or an adapter-specific id).
   - `UC_DELIVERY_ADAPTER` - exact connected adapter/tool namespace (for
     example `telegram-mcp`, `slack-mcp`, `smtp`, `s3`, `local`).
   - `UC_DELIVERY_DESTINATION` - destination id, address, URL, bucket prefix,
     or path.
   - `UC_DELIVERY_ALLOWED` - comma-separated allow-list.
   - `UC_DELIVERY_FORBIDDEN` - comma-separated forbidden list.
   - `UC_DELIVERY_PIN_POLICY` - `none`, `pin_each_final_failure`, or
     `pin_latest_final_failure`.
   - `UC_DELIVERY_RETRY_CAP` - integer retry cap.
   - `UC_DELIVERY_MODE` - `auto` (default), `ask` (interactive menu only),
     `env` (require env/config, never prompt), or `disabled`.
2. Project configuration for the same fields when an environment variable is
   unset.
3. Explicit channel and destination in the current request.
4. Only if none of the above exists and the run is interactive (or
   `UC_DELIVERY_MODE=ask`), ask one user-friendly menu question.

Menu choices (interactive fallback only):

1. Existing configured project channel/adapter.
2. Direct-message/chat platform (choose the connected adapter, for example
   Telegram, Slack, Discord, Teams, or another chat MCP/API).
3. Email.
4. Webhook or HTTP API endpoint.
5. Cloud/object storage (S3-compatible, GCS, Azure Blob, Drive, or another
   configured store).
6. Local filesystem, artifact directory, or shared workspace path.
7. No external delivery; return artifact paths and the report only.

After resolution, record the chosen channel, destination, adapter tool names,
and verification method in the delivery record. If the selected channel has no
connected adapter, report the exact missing MCP server, CLI, API, credential,
or permission and stop that delivery path; never silently substitute another
channel. In unattended mode with no channel configured, write a structured
`delivery_unconfigured` blocker and continue/return the artifact paths rather
than hanging.

## Inputs

| Input | Source |
| :--- | :--- |
| Evidence bundle | `mcp_uc_screenshot`, `mcp_uc_capture_page_evidence` with `include_snapshot: true` and `include_har`/`include_api`/`include_openapi`, `mcp_uc_capture_network`, `mcp_uc_extract_accessibility_tree`, `mcp_uc_export_telemetry`, complete capture manifest (native HAR 1.2, API/OpenAPI/GraphQL/WebSocket/SSE, DOM/storage, selector maps, anti-bot verdict, `challenge_stage`, `blocked_page`, strict explicit-selector results, multi-signal official-domain post-login verification, snapshot fields), route report JSON. |
| Outcome | Success, final failure, retryable failure, objective result. |
| Delivery policy | Environment/config-selected channel, allowed/forbidden destinations, message templates, pin rules, retry cap, redaction rules, artifact packaging rules. |
| Channel adapter | Connected MCP/CLI/API for the chosen channel; adapter capabilities and verification method. |

## Evidence capture configuration

Full REA evidence is the autonomous default. Route/runtime environment variables
may tune it without changing the skill:

| Variable | Default | Purpose |
| :--- | :--- | :--- |
| `UC_EVIDENCE_CAPTURE_MODE` | `full_rea` | `full_rea` captures the complete REA bundle; `screenshot_only` is explicit opt-in only. |
| `UC_EVIDENCE_INCLUDE_HTML` | `true` | Capture `snapshot.html.innerHTML`/`outerHTML`, lengths, truncation, and SHA-256. |
| `UC_EVIDENCE_INCLUDE_TEXT` | `true` | Capture visible text, lengths, truncation, forms, meta, links, scripts, frames, storage keys/sizes, cookie names, DOM summary, resource hosts, and post-login verdict. |
| `UC_EVIDENCE_INCLUDE_SELECTORS` | `true` | Capture login-form fields and live selector map (all selector strategies, uniqueness/visibility, live-map freshness). |
| `UC_EVIDENCE_INCLUDE_ANTI_BOT` | `true` | Capture passive anti-bot verdict fields (presence, blocking, requires-human, categories, vendors, token count, summary, scan time). |
| `UC_EVIDENCE_INCLUDE_HAR` | `true` | Capture the complete redacted HAR 1.2 archive with `mcp_uc_capture_network` / `include_har: true`. |
| `UC_EVIDENCE_INCLUDE_API` | `true` | Capture complete API/OpenAPI/GraphQL/WebSocket/SSE artifacts with `mcp_uc_capture_network` / `include_api: true` / `include_openapi: true`. |
| `UC_EVIDENCE_MAX_BODY_BYTES` | `2000000` | Per-request/response body cap for network capture; raise instead of silently losing bodies. |
| `UC_EVIDENCE_MAX_NETWORK_ENTRIES` | `1000` | Retained HTTP entry cap for network capture; raise for long exploration runs. |
| `UC_EVIDENCE_INCLUDE_ACCESSIBILITY` | `true` | Capture the full accessibility tree. |
| `UC_EVIDENCE_INCLUDE_SCREENSHOTS` | `true` | Capture viewport/full-page screenshots as part of the bundle. |
| `UC_EVIDENCE_INCLUDE_TELEMETRY` | `true` | Export tool-call and solver telemetry. |
| `UC_EVIDENCE_MAX_HTML_BYTES` | high enough for full page | Raise instead of silently truncating HTML; record `html_truncated` if the target exceeds it. |

Never use these variables to drop required evidence silently; record the
effective settings in the capture/delivery report.

## Tool map

### Evidence creation and collection (UC-2-MCP)

| Tool | Use |
| :--- | :--- |
| `mcp_uc_capture_page_evidence` | Capture the full REA bridge response: login-form fields/selectors, passive anti-bot verdict, live selector map, post-login verdict, and complete page snapshot (`html` with innerHTML/outerHTML/lengths/truncation/hash, text with lengths/truncation, forms, meta, links, scripts, frames, storage keys/sizes, cookie names, DOM summary, resource hosts). Always set `include_snapshot: true`, `include_html: true`, and `include_text: true`; set `include_har: true`, `include_api: true`, and `include_openapi: true` to include the native network artifacts in the same record. |
| `mcp_uc_capture_network` | Capture redacted HAR 1.2, API/OpenAPI/GraphQL/WebSocket/SSE artifacts and persist `har.json`/`api.json`/`openapi.json` with `output_dir` for bundle delivery. |
| `mcp_uc_extract_accessibility_tree` | Capture the full accessibility node graph for each delivered state. |
| `mcp_uc_screenshot` | Capture viewport and full-page screenshots as part of the bundle, never as the only artifact. |
| `mcp_uc_export_telemetry` | Export tool-call and solver statistics attached to the report. |

### Channel adapter contract

Every channel adapter must expose or implement these operations. Discover the
connected tools dynamically and record the exact tool names used.

| Adapter operation | Required behavior |
| :--- | :--- |
| `discover` | Identify the connected MCP server, CLI, API, or filesystem and its available send/verify operations. |
| `validate_destination` | Confirm destination exists, is on the allow-list, is not forbidden, and is reachable. |
| `get_permissions` | Confirm send, upload, and pin/thread rights when those capabilities are required. |
| `send_message` | Deliver text/report payloads to the destination. |
| `send_file` | Deliver screenshots, HTML/DOM artifacts, manifests, archives, or report files, or return a durable link/reference when direct file transfer is unsupported. |
| `pin_message` | Pin when policy requires it and the channel supports pinning; otherwise return `not_supported`. |
| `read_back` | Verify the delivered item exists at the expected destination and matches the expected artifact/caption/idempotency key. |
| `capabilities` | Report supported payloads, size limits, file types, pin/thread support, and verification limits. |

### Telegram adapter example (not a default)

When Telegram is the selected channel, map the adapter to the connected
Telegram MCP tools: `telegram-mcp.getMe`, `telegram-mcp.getFullChat`,
`telegram-mcp.getAdmins`, `telegram-mcp.getParticipants`,
`telegram-mcp.sendMessage`, `telegram-mcp.sendFile`,
`telegram-mcp.pinMessage`, `telegram-mcp.unpinMessage`,
`telegram-mcp.listMessages`, and `telegram-mcp.searchMessages`. For any other
selected channel, use that channel's connected MCP/CLI/API tools and record
their exact names. Do not hardcode Telegram tools into route code when another
channel is selected.

## Destination policy

Resolve destinations from policy every time; never hardcode a destination in
route code when config can supply it.

```json
{
  "channel": "selected-channel-id",
  "adapter": "connected-adapter-name",
  "destination": "resolved-destination-reference",
  "allowed": ["destination-a"],
  "forbidden": ["destination-b"],
  "pin_policy": "pin_each_final_failure",
  "success_evidence": [
    "full_rea_capture",
    "login_form",
    "live_map",
    "challenge_verdict",
    "challenge_stage",
    "blocked_page",
    "selector_verification",
    "official_domain_verification",
    "post_login_verification",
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
    "telemetry",
    "report"
  ],
  "failure_notice": {"enabled": true, "fields": ["target", "account_id", "attempts", "reason"]},
  "retry_cap": 2,
  "packaging": "archive_or_manifest_per_channel_capabilities"
}
```

Rules:

- Intersect configured destinations with `allowed`; subtract `forbidden`
  unconditionally.
- If the intersection is empty, fail closed and report
  `no_approved_destination`.
- Verify the sending identity has the required permissions before bulk
  delivery; if missing rights, report the exact permission gap.
- Keep public and private destinations distinct in config; a forbidden
  destination must never be used as a fallback.
- If the channel cannot carry full artifacts, deliver a compact report plus a
  durable artifact location/link and record `artifact_transfer: link_only` or
  `report_only`; never claim the full bundle was attached when it was not.

## Delivery flows

### Success evidence

1. Collect the complete evidence bundle from the successful run:
   - complete REA capture artifacts: login-form fields/selectors, live
     selector map, passive anti-bot verdict, `challenge_stage`, `blocked_page`
     diagnostic, HTML/innerHTML/outerHTML/lengths/truncation/hash, visible
     text/lengths/truncation, forms, meta, links, scripts, frames, storage
     keys/sizes, cookie names, DOM summary, resource hosts, post-login verdict,
     HAR, API/OpenAPI/GraphQL/WebSocket/SSE artifacts, accessibility tree,
     viewport/full-page screenshots, telemetry, navigation trace, and replay
     manifest;
   - route report with target/account reference, result, timestamps,
     official-domain redirect verification, strict explicit-selector results,
     multi-signal post-login verification, challenge-stage handling, and
     delivery contract.
2. Redact secrets; mask credential labels (for example first characters of
   username plus domain, never password). Preserve `html`, `innerHTML`, and
   `outerHTML` as redacted artifacts or redacted manifest entries; never drop
   them silently.
3. Build captions/manifests that identify target, account reference, evidence
   index, channel, and result without secrets.
4. Package artifacts according to the selected channel's capabilities: direct
   files, archive plus manifest, object-store links, or report plus durable
   artifact path. Record exactly what was transferred.
5. Send through the selected adapter to every approved destination.
6. Record returned message/item ids, URLs, paths, hashes, and statuses.
7. Verify each delivery through the adapter's `read_back` operation.

### Final failure alert

Send only for terminal failures (attempts exhausted / non-retryable class),
not for retryable pending or infra-backoff attempts.

1. Build a compact alert:
   `Login failed - target <target> - account #<id> - attempts <n>/<max>`
   followed by `Reason: <classified reason>` (for example selector drift,
   challenge failure, inline-CAPTCHA misclassification, OCR rejection,
   credential rejection, egress/risk block, official-domain mismatch, or
   marketing-homepage false positive).
2. Send through the selected adapter to every approved destination.
3. If `pin_policy` includes failure alerts and the adapter supports pinning,
   pin each alert. Keep prior pins pinned unless policy explicitly says
   latest-only; never silently unpin. If pinning is unsupported, record
   `pinned: not_supported`.
4. Verify the alert exists and pin/thread state through `read_back` or the
   adapter's equivalent.
5. Store message/item ids and pin status in the failure event/report.

### Delivery retry and failure

| Delivery failure | Action |
| :--- | :--- |
| Send timeout/network error | Retry up to `retry_cap` with backoff; keep evidence files intact. |
| Forbidden/blocked destination | Never retry; fail closed and report policy violation. |
| Missing send/pin permission | Report the exact missing right; do not attempt workaround through a forbidden destination. |
| Pin fails after send | Record partial delivery (`sent=true, pinned=false`) and retry pin only when supported. |
| Verification cannot read destination | Report `sent_unverified`; do not claim verified delivery. |
| Duplicate risk | Use an idempotency key in message/report metadata; check recent items before resending. |
| Channel cannot carry full artifacts | Deliver report plus durable artifact link/path; record `artifact_transfer: link_only` or `report_only`. |
| Missing required evidence artifact | Stop delivery, classify `evidence_incomplete`, and return to capture/route step; never deliver screenshot-only evidence as a complete bundle. |

## Delivery result contract

Return a structured result for every evidence bundle:

```json
{
  "delivery_id": "delivery-<run>-<timestamp>",
  "channel": "selected-channel-id",
  "adapter": "connected-adapter-name",
  "destination": "resolved-destination-reference",
  "kind": "success_evidence|failure_alert",
  "artifact_transfer": "full|archive|link_only|report_only",
  "sent": [
    {"artifact": "manifest.json", "item_id": "123", "ok": true},
    {"artifact": "post_login.html", "item_id": "124", "ok": true}
  ],
  "pinned": [{"item_id": "125", "ok": true}],
  "verified": true,
  "error": null,
  "redaction_checked": true
}
```

## Verification and completion

- The selected channel and destination are recorded from environment/config or
  an explicit request; the interactive menu was used only as a fallback when
  no configuration existed and a human was present.
- Unattended runs with no configured channel record `delivery_unconfigured`
  instead of blocking on input.
- Every approved destination has a delivery record.
- Every sent item/file/link is verified or explicitly marked unverified.
- The complete REA capture inventory (bridge fields, DOM/storage/meta/links/
  scripts/frames/DOM summary/resource hosts/post-login, selector maps,
  anti-bot verdict, `challenge_stage`, `blocked_page`, strict selector
  verification, official-domain and multi-signal post-login verification, HAR,
  API/OpenAPI, accessibility, screenshots, telemetry) is delivered or its
  durable location is recorded; screenshot-only delivery is not reported as
  complete evidence.
- Required pins are verified or explicitly marked `not_supported`; no
  unintended unpin occurred.
- No forbidden destination received anything.
- No secret appears in captions, filenames, logs, or reports.
- Evidence artifacts remain available at their recorded paths or durable
  locations for audit.
