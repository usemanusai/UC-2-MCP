---
name: autonomous-credential-intake
description: "Use this skill whenever login credentials must be discovered, parsed, deduplicated, validated, quarantined, and queued for UC-2-MCP routes without manual copy/paste. Trigger for 'ingest credentials', 'read creds from Telegram/Postgres/CSV', 'normalize/dedupe accounts', 'validate accounts and quarantine rejects', 'secret masking', 'idempotent checkpoints', or 'credential intake pipeline'. It owns source adapters, combo parsing, dedupe keys, masked logging, optional isolated UC-2-MCP validation, quarantine reporting, and per-source checkpoints; do not use it for running the login fleet (use autonomous-bulk-scheduler) or building the login route itself."
metadata:
  mcps: uc
---

# Autonomous credential intake

Move credentials from configured sources into the scheduler queue with no
human copy/paste. The loop is: discover sources -> read incrementally -> parse
and normalize -> deduplicate -> mask logs -> enqueue -> optionally validate with
UC-2-MCP -> quarantine rejected/malformed entries -> checkpoint.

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

## Inputs

| Input | Source |
| :--- | :--- |
| Sources | Telegram chats via Telegram MCP, Postgres/SQL tables, CSV/JSON/text files, or configured APIs. |
| Parsing policy | Accepted combo formats, target/domain mapping rules, dedupe key fields. |
| Validation policy | Whether to live-validate before queueing; max validation concurrency; allowed targets. |
| Queue | Scheduler storage from `autonomous-bulk-scheduler`. |
| Retention/policy | Masking rules, quarantine retention, checkpoint interval. |

## Tool map

### Source adapters

| Tool | Use |
| :--- | :--- |
| `telegram-mcp.listMessages` | Read recent messages from configured source chats incrementally. |
| `telegram-mcp.searchMessages` | Find credential-format messages by query when scanning a chat. |
| SQL/DB client | Read validation/credential tables with a cursor/checkpoint. |
| File reader | Read configured combo/CSV/JSON files from approved paths. |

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
| `mcp_uc_capture_page_evidence` | Determine whether validation succeeded or was rejected. |
| `mcp_uc_screenshot` | Capture validation evidence when policy requires it. |
| `mcp_uc_export_telemetry` | Record validation attempt telemetry. |
| `mcp_uc_browser_close` | Close validation sessions and clean profiles. |

## Supported combo formats

Normalize without logging raw values:

| Input shape | Normalized fields |
| :--- | :--- |
| `user:pass` | `username`, `password`, optional target from source mapping |
| `domain:user:pass` | `target`, `username`, `password` |
| `email:pass` | `username` as email, `password`, target mapping |
| JSON `{target, username, password}` | direct fields |
| CSV columns | map by configured column names |

Rules:

- Preserve target association; do not merge credentials across targets unless
  policy explicitly allows multi-target credentials.
- Trim whitespace carefully; do not strip characters that are part of a
  password.
- Reject rows missing required fields or with unsupported shapes into the
  quarantine report with a reason, not into the active queue.

## Intake procedure

### 1. Discover and checkpoint

1. Read source configuration: chat ids, table names, file paths, cursor keys.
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
   -> `mcp_uc_navigate` -> `mcp_uc_interact_human` -> challenge tools if needed ->
   `mcp_uc_capture_page_evidence` -> `mcp_uc_browser_close`.
3. Classify:
   - `valid`: authenticated success predicate observed;
   - `rejected`: challenge cleared but login rejected;
   - `challenge_infra`: challenge/infra failure (retry validation later, do not
     mark credential invalid);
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
- no raw credentials appear in logs, reports, or queue debug output;
- checkpoints advanced and are persisted;
- source errors and quarantine reasons are explicit.

## Failure taxonomy

| Condition | Handling |
| :--- | :--- |
| Malformed row | Quarantine with field/format reason; continue batch. |
| Duplicate credential | Skip; record duplicate count; do not enqueue. |
| Missing target mapping | Quarantine with `missing_target`; do not guess target. |
| Source unreachable | Log source error; keep checkpoint; retry next interval. |
| Validation timeout/infra | Leave candidate pending for validation retry; do not mark rejected. |
| Validation rejected | Quarantine/mark rejected with evidence; do not loop. |
| Secret leaked to log candidate | Redact immediately, fix formatter, report incident path without repeating value. |

## Completion criteria

- Every source pass has a checkpoint and ingest stats.
- New unique candidates are queued; duplicates/malformed/rejected are accounted
  for separately.
- Validation (if enabled) used isolated identities and classified outcomes
  correctly.
- No source data was deleted or mutated.
- No raw secret is present in persisted logs/reports/queue records.
