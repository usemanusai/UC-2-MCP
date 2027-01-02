---
name: autonomous-credential-intake
description: "Use this skill whenever login credentials must be discovered, received, parsed, deduplicated, validated, quarantined, and queued for UC-2-MCP routes without manual copy/paste. Trigger for 'ingest credentials', 'read creds from chat/email/webhook/object storage/Postgres/CSV', 'accept credential files or images', 'parse txt/csv/json/sqlite/xlsx/pdf/archives/OCR', 'normalize/dedupe accounts', 'validate accounts and quarantine rejects', 'secret masking', 'idempotent checkpoints', or 'credential intake pipeline'. It owns channel-agnostic source adapters resolved from environment variables or configuration first, direct text/file intake, combo parsing, dedupe keys, masked logging, optional isolated UC-2-MCP validation, quarantine reporting, and per-source checkpoints; do not use it for running the login fleet (use autonomous-bulk-scheduler) or building the login route itself."
metadata:
  mcps: uc
---

# Autonomous credential intake

Move credentials from configured sources into the scheduler queue with no
human copy/paste. The loop is: discover sources -> read incrementally -> parse
and normalize -> deduplicate -> mask logs -> enqueue -> optionally validate with
UC-2-MCP -> quarantine rejected/malformed entries -> checkpoint.

The intake is channel-agnostic. Chat platforms, email, webhook/HTTP APIs,
upload folders, object storage, databases, files, and custom source adapters
are peers. Never assume one platform or make Telegram the default.

## Full-execution contract

- Execute every phase and sub-phase of this skill; do not finalize with partial work, unfinished checks, or unclassified outcomes.
- Use real tool calls, real targets, real evidence, and real results. Never use mocks, fake data, dummy values, simulations, demo modes, placeholders, TODO markers, or simplified logic.
- When implementing code, write complete modular typed production code with full error handling, retries, validation, persistence, and tests. Prefer Rust for backend, CLI, state, and native helpers; research dependencies and browser-extension APIs through Context7 and live web search before implementation; use maintained Rust GUI frameworks for GUI work and custom free ports after checking availability.
- Update project documentation wherever behavior, configuration, layout, or tests change.
- Work only on authorized targets; redact secrets; close every session and clean profiles.

## Non-negotiable rules

- Process only sources and credentials the operator is authorized to use.
- Never delete or mutate source messages/files/database rows during intake.
- Never print, log, caption, or commit raw credentials; store only opaque
  references or encrypted values in the project's existing secret mechanism.
- Never invent credentials or targets.
- Idempotent ingestion: re-reading a source must not duplicate work or
  consume attempts.
- Separate source errors from invalid credentials; do not quarantine an entire
  source because one row is bad.
- Preserve existing ingestion pipelines. Direct intake is an additional source
  adapter, not a replacement for any existing pipeline.
- Never assume a source channel or delivery channel; resolve it from
  environment variables or configuration first. Use a user-friendly menu only
  as an optional interactive fallback when nothing is configured and a human is
  present; unattended runs record a configuration blocker instead of waiting.

## Inputs

| Input | Source |
| :--- | :--- |
| Sources | Chat platforms (Telegram, Slack, Discord, Teams, or any connected chat MCP/API), email, webhook/HTTP uploads, shared folders, object storage, Postgres/SQL tables, CSV/JSON/text files, or configured APIs. |
| Direct intake | Text messages, pasted combo lists, uploaded files, archives, databases, documents, images/OCR, or any channel payload the adapter can retrieve. |
| Parsing policy | Accepted combo formats, target/domain mapping rules, dedupe key fields, file-type limits, archive safety limits. |
| Validation policy | Whether to live-validate before queueing; max validation concurrency; allowed targets. |
| Queue | Scheduler storage from `autonomous-bulk-scheduler`. |
| Retention/policy | Masking rules, quarantine retention, checkpoint interval, spool retention. |

## Tool map

### Source adapters

Use the connected MCP/CLI/API for the selected source channel and record its
exact tool names. The adapter contract is: `list_new`, `download_attachment`,
`read_file`, `ack_checkpoint`, `reply_with_report`. For Telegram specifically,
the connected tools include `telegram-mcp.listMessages`,
`telegram-mcp.searchMessages`, `telegram-mcp.sendMessage`, and file/download
tools; Telegram is one adapter, not a requirement. For other channels, use the
corresponding connected tools and record them in the intake report.

| Adapter operation | Required behavior |
| :--- | :--- |
| `list_new` | Fetch only new/changed items using a cursor, message id, checkpoint, or change token. |
| `download_attachment` | Retrieve uploaded files/images to a private spool without modifying the source. |
| `read_file` | Read approved local/object-store/database files with size and path safety checks. |
| `ack_checkpoint` | Persist progress only after parsing/queueing succeeds. |
| `reply_with_report` | Return masked counts/sample usernames to the source channel when the channel supports replies. |

### UC-2-MCP validation and normalization

| Tool | Use |
| :--- | :--- |
| `mcp_uc_list_solvers` | Confirm validation target challenge handling is available. |
| `mcp_uc_seed_session` | Prepare an isolated profile for a validation attempt. |
| `mcp_uc_configure_proxy` | Bind egress for validation when required. |
| `mcp_uc_browser_launch` | Launch an isolated validation session. |
| `mcp_uc_navigate` | Reach the target login page. |
| `mcp_uc_interact_human` | Submit the credential in human-shaped input flow. |
| `mcp_uc_resolve_challenge` | Clear a challenge during validation. |
| `mcp_uc_capture_page_evidence` | Determine whether validation succeeded or was rejected; use `include_snapshot: true`, `include_html: true`, and `include_text: true` when evidence is required. |
| `mcp_uc_extract_accessibility_tree` | Capture validation page structure when evidence policy requires it. |
| `mcp_uc_screenshot` | Capture validation visual evidence when policy requires it. |
| `mcp_uc_export_telemetry` | Record validation attempt telemetry. |
| `mcp_uc_browser_close` | Close validation sessions and clean profiles. |

## Supported combo and file formats

Normalize without logging raw values:

| Input shape | Normalized fields |
| :--- | :--- |
| `user:pass` | `username`, `password`, optional target from source mapping |
| `domain:user:pass` | `target`, `username`, `password` |
| `email:pass` | `username` as email, `password`, target mapping |
| JSON `{target, username, password}` | direct fields |
| CSV/TSV columns | map by configured column names |
| JSONL/key-value/SQL rows | map by configured schema or key mapping |

Supported direct-intake payloads must include, at minimum:

- text: pasted lines, `.txt`, `.csv`, `.tsv`, `.json`, `.jsonl`, `.sql`, key-value text;
- databases: `.db`, `.sqlite`, `.sqlite3` with read-only table/column discovery;
- workbooks: `.xlsx`, `.xls` with sheet/column discovery;
- documents: `.docx`, `.pptx`, `.pdf` with text/table extraction;
- archives: `.zip`, `.tar`, `.gz`, `.bz2`, `.xz`, `.7z`, `.rar` with traversal-safe extraction and depth/size caps;
- binary/unknown files: safe string extraction fallback with explicit confidence/format reporting;
- images/photos: OCR extraction with confidence and masked report output.

For every payload, record parser used, rows seen, rows parsed, invalid rows,
duplicates, inserted rows, quarantined rows, and exact parse errors. Never
silently skip a file type or claim support without a real parser test.

Rules:

- Preserve target association; do not merge credentials across targets unless
  policy explicitly allows multi-target credentials.
- Trim whitespace carefully; do not strip characters that are part of a
  password.
- Reject rows missing required fields or with unsupported shapes into the
  quarantine report with a reason, not into the active queue.
- Enforce file size, decompression ratio, archive entry count, path traversal,
  and OCR timeout limits before parsing.

## Autonomous source resolution

Resolve the source channel from environment variables or project configuration
first:

- `UC_INTAKE_SOURCES` - comma-separated source ids/adapters to enable.
- `UC_INTAKE_CHANNEL` - channel family/id (chat, email, webhook,
  object_storage, filesystem, database, custom).
- `UC_INTAKE_ADAPTER` - exact connected adapter/tool namespace.
- `UC_INTAKE_DESTINATION` - chat id, mailbox, bucket prefix, path, table, or
  API endpoint.
- `UC_INTAKE_SPOOL_DIR` - private spool directory for direct payloads.
- `UC_INTAKE_OCR_ENABLED` - `true`/`false` OCR toggle.
- `UC_INTAKE_MODE` - `auto` (default), `ask` (interactive menu only),
  `env` (require env/config, never prompt), or `disabled`.

If none is configured and the run is interactive (or `UC_INTAKE_MODE=ask`),
ask one user-friendly menu question. Do not ask for selectors or technical
parser settings.

1. Existing configured source adapter.
2. Chat platform (choose the connected adapter, for example Telegram, Slack,
   Discord, Teams, or another chat MCP/API).
3. Email mailbox/folder.
4. Webhook/HTTP upload endpoint.
5. Cloud/object storage bucket or shared folder.
6. Local filesystem/upload directory.
7. Database/table/API source.

In an unattended run with no configured source, record
`intake_unconfigured`, keep existing checkpoints, and continue with any other
configured sources instead of waiting for human input. After resolution,
record the channel, adapter, cursor/checkpoint key, and supported payload types.
If the selected adapter is unavailable, report the exact missing MCP server,
CLI, API, or credential and do not fabricate intake.

## Direct text/file intake pipeline

When a source supports direct user messages or uploads:

1. Receive text or attachment through the selected adapter; never modify or
   delete the source message/file.
2. Write the raw payload to a private spool directory with a unique job id,
   source reference, timestamp, and content hash. Use restrictive permissions.
3. Parse the payload with the appropriate parser and OCR fallback; record the
   parser, format, confidence, and errors.
4. Normalize, deduplicate, mask, and enqueue through the same pipeline as every
   other source. Tag the queue item with `source`, `priority`, and
   `max_attempts` according to policy.
5. Run a crash-safe spool worker: claim a job atomically, process it, write an
   idempotent ingest ledger entry, and only then mark the spool job complete.
   Recover stale spool claims on startup without duplicating queue rows.
6. Reply with a masked report: combos found, inserted, duplicates, invalid,
   sample masked usernames, queue counts, and exact errors. Never include
   passwords or raw credential lines.
7. When the source channel has menus/commands, update the existing menu,
   command, help, and autocomplete surfaces so the new intake path is
   discoverable and consistent with the existing channel UI. Do not create a
   separate parallel menu system.

## Intake procedure

### 1. Discover and checkpoint

1. Read source configuration: channel ids, table names, file paths, bucket
   prefixes, cursor keys, spool paths.
2. Load the last checkpoint per source from the ingest log/state store.
3. Fetch only new/changed items; never re-read the full source every loop when
   a cursor/id is available.
4. If a source is unreachable, log a source error, keep the checkpoint, and
   continue with other sources.

### 2. Parse and deduplicate

1. Normalize each row to a candidate record with source ref, target, username,
   password reference, and raw source id.
2. Compute a dedupe key from target + username + password fingerprint (for
   example a keyed hash; never store the raw key in logs).
3. Check existing queue and ingest log for the dedupe key; skip duplicates.
4. Mask username/credential labels for reports; never write raw password to
   logs.

### 3. Optional live validation

If validation is enabled before queueing:

1. For each candidate, allocate an isolated identity/egress via
   `autonomous-identity-egress-lattice`.
2. Run the target login route with UC-2-MCP tools:
   `mcp_uc_seed_session` -> `mcp_uc_configure_proxy` -> `mcp_uc_browser_launch`
   -> `mcp_uc_navigate` -> `mcp_uc_capture_page_evidence` (check
   `challenge_stage`, `blocked_page`, and official-domain redirects) ->
   `mcp_uc_locate_element` with `strict_explicit: true` ->
   `mcp_uc_interact_human` -> challenge tools according to `challenge_stage`
   (inline form CAPTCHA before submit, page challenge before form, post-submit
   challenge after submit) -> `mcp_uc_capture_page_evidence` ->
   `mcp_uc_browser_close`.
3. Classify:
   - `valid`: multi-signal authenticated success predicate observed on the
     official domain with no configured `failure_text` marker and no
     logged-out marketing-homepage false positive;
   - `rejected`: challenge cleared, official domain confirmed, and login
     rejected with a configured `failure_text`/`failure_url_contains` marker;
   - `blocked_page`: `blocked_page.suspected` or `blocked_text` matched (rotate
     egress/cooldown; do not mark credential invalid);
   - `challenge_infra`: challenge/OCR/submit-ownership/infra failure (retry
     validation later, do not mark credential invalid);
   - `domain_mismatch`: final host/redirect outside the official domain
     (reject lookalike/phishing clone, do not validate credentials);
   - `unsupported`: target/capability gap (quarantine with reason).
4. Record validation evidence/report reference and duration.

Validation must be capped and paced; never let credential validation starve
the main route queue or reuse identities.

### 4. Enqueue or quarantine

- Valid/pending candidates go to the scheduler queue with source reference,
  target, credential reference, priority, and status `pending`.
- Malformed/unsupported entries go to a quarantine table/report with exact
  reason.
- Rejected credentials are marked/quarantined according to policy; never
  requeued as fresh credentials without an explicit retry policy change.
- Write an ingest log entry per source pass: seen, parsed, duplicates, queued,
  quarantined, validated, errors, checkpoint.

### 5. Verify and report

Confirm:

- queue counts increased only by newly inserted unique items;
- source messages/files were not modified or deleted;
- no raw credentials appear in logs, reports, queue debug output, or masked
  sample output;
- checkpoints advanced and are persisted;
- spool inbox/outbox is clean or contains only explicitly retryable jobs;
- every supported parser was exercised against real files;
- existing ingestion pipelines still run and are unchanged;
- source errors and quarantine reasons are explicit.

## Failure taxonomy

| Condition | Handling |
| :--- | :--- |
| Malformed row | Quarantine with field/format reason; continue batch. |
| Duplicate credential | Skip; record duplicate count; do not enqueue. |
| Missing target mapping | Quarantine with `missing_target`; do not guess target. |
| Source unreachable | Log source error; keep checkpoint; retry next interval. |
| No source configured | Interactive: optional menu; unattended: record `intake_unconfigured` and continue/block without waiting. |
| Unsupported file type/parser error | Record format and parser error; quarantine payload; never silently drop. |
| OCR failure/low confidence | Record confidence and failure; do not fabricate extracted rows. |
| Archive unsafe/too large | Reject with exact safety limit reason; never extract outside spool root. |
| Spool worker crash/stale claim | Recover claim atomically; reprocess idempotently without duplicate queue rows. |
| Validation timeout/infra | Leave candidate pending for validation retry; do not mark rejected. |
| Validation rejected | Quarantine/mark rejected with evidence; do not loop; confirm official domain and `failure_text` before marking rejected. |
| Validation blocked page or challenge stage mismatch | Do not mark rejected; rotate egress/cooldown or rerun with the correct `challenge_stage` policy. |
| Validation marketing homepage or domain mismatch | Do not mark valid or rejected; repair route/predicate or reject lookalike domain and revalidate. |
| Secret leaked to log candidate | Redact immediately, fix formatter, report incident path without repeating value. |

## Completion criteria

- Every source pass has a checkpoint and ingest stats.
- New unique candidates are queued; duplicates/malformed/rejected are accounted
  for separately.
- Direct text/file intake supports the full documented format matrix and has
  real parser/OCR/archive tests.
- The spool worker is crash-safe, idempotent, and verified end-to-end against
  the queue.
- Validation (if enabled) used isolated identities and classified outcomes
  correctly.
- Existing ingestion pipelines are preserved and verified unchanged.
- No source data was deleted or mutated.
- No raw secret is present in persisted logs/reports/queue records.
