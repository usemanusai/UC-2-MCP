---
name: autonomous-bulk-scheduler
description: "Use this skill whenever many accounts or targets must run through UC-2-MCP continuously or in bulk with no operator babysitting. Trigger for '24/7 bulk login', 'run 200 accounts', 'durable queue', 'retries/backoff/cooldowns', 'worker stuck on timeouts or stale claims', 'heartbeat/watchdog', 'crash recovery', or 'self-recovering scheduler'. It owns atomic claims, isolated child attempts, credential-vs-infra accounting, cooldown/backoff, session/profile cleanup, heartbeats, and recovery; do not use it for route logic or identity allocation details, which it delegates to the route synthesis and identity/egress skills."
metadata:
  mcps: uc
---

# Autonomous bulk scheduler

Run a fleet of login attempts as a self-healing worker. The scheduler owns the
queue, leases, attempt accounting, retry policy, cooldown state, process
supervision, and observability. It never asks a human to restart a stuck
account or choose which failure is retryable.

## Full-execution contract

- Execute every phase and sub-phase of this skill; do not finalize with partial work, unfinished checks, or unclassified outcomes.
- Use real tool calls, real targets, real evidence, and real results. Never use mocks, fake data, dummy values, simulations, demo modes, placeholders, TODO markers, or simplified logic.
- When implementing code, write complete modular typed production code with full error handling, retries, validation, persistence, and tests. Prefer Rust for backend, CLI, state, and native helpers; research dependencies and browser-extension APIs through Context7 and live web search before implementation; use maintained Rust GUI frameworks for GUI work and custom free ports after checking availability.
- Update project documentation wherever behavior, configuration, layout, or tests change.
- Work only on authorized targets; redact secrets; close every session and clean profiles.

## Non-negotiable rules

- One account attempt runs in an isolated child process/session with a hard
  timeout and a unique identity from
  `autonomous-identity-egress-lattice`.
- Never let two workers claim the same work item; use an exclusive lock and
  atomic claim.
- Separate credential attempts from infrastructure retries; an infra failure
  must not consume a credential attempt.
- Never log credentials or session secrets; reports store references only.
- Persist state before/after every transition so crashes recover cleanly.
- Close sessions and clean profiles on every outcome, including crashes.

## Inputs

| Input | Source |
| :--- | :--- |
| Work items | Credential intake (`autonomous-credential-intake`) or batch target list. |
| Route implementation | `autonomous-multi-target-route-synthesis` output. |
| Runtime profile | `autonomous-capability-audit` output. |
| Policy | Concurrency, pace, max attempts, max infra attempts, cooldowns, retention, delivery policy. |
| Destination config | Approved delivery destinations from `autonomous-evidence-delivery`. |

## Tool map

| Tool | Scheduler role |
| :--- | :--- |
| `mcp_uc_list_sessions` | Inspect live sessions/profiles/config; detect leaks and orphaned sessions. |
| `mcp_uc_list_solvers` | Verify solver availability before claiming/starting work. |
| `mcp_uc_seed_session` | Prepare the isolated profile for a claimed attempt. |
| `mcp_uc_configure_proxy` | Bind/validate egress for the attempt. |
| `mcp_uc_browser_launch` | Launch the isolated browser session. |
| `mcp_uc_browser_close` | Close sessions during cleanup/recovery. |
| `mcp_uc_navigate` | Entry point for the route's login flow. |
| `mcp_uc_capture_page_evidence` | Determine outcome and failure class for the attempt; enable snapshot and HAR/API/OpenAPI flags for complete evidence. |
| `mcp_uc_capture_network` | Capture redacted HAR 1.2 and API/OpenAPI artifacts for the attempt before cleanup. |
| `mcp_uc_resolve_challenge` | Challenge handling within the attempt. |
| `mcp_uc_screenshot` | Evidence capture on success/terminal failure. |
| `mcp_uc_export_telemetry` | Record tool/solver telemetry for diagnosis. |

## Queue data model

Use the host project's existing storage (SQLite/Postgres/file) with this
minimum contract:

```json
{
  "id": "work-item-id",
  "target": "example.com",
  "account_ref": "opaque-or-hashed-id",
  "credential_ref": "secret-reference",
  "status": "pending|in_progress|success|failed",
  "attempts": 0,
  "max_attempts": 3,
  "infra_attempts": 0,
  "max_infra_attempts": 40,
  "priority": 1,
  "next_attempt_at": 0,
  "claimed_at": null,
  "last_error": null,
  "report_path": null,
  "created_at": 0,
  "updated_at": 0
}
```

Add an `events` ledger for transitions and an `ingest_log`/checkpoint table for
source adapters. Never store raw passwords in the queue; store a reference or
encrypted secret only if the existing project already has that facility.

## Scheduler loop

### 1. Startup and recovery

1. Acquire the single-instance worker lock; if another worker holds it, exit
   cleanly instead of running a duplicate.
2. Initialize storage and run migrations.
3. Recover stale `in_progress` claims older than the lease timeout:
   - if attempts remain, return to `pending` with backoff;
   - if attempts exhausted, mark `failed` with a classified reason.
4. Close orphaned browser sessions (`mcp_uc_list_sessions`,
   `mcp_uc_browser_close`) and clean stale profiles/evidence.
5. Emit heartbeat/ready state for the watchdog.

### 2. Heartbeat and maintenance

Each loop:

1. Write a heartbeat with timestamp, pid, state, active work item, elapsed
   time, and queue counts.
2. Periodically run maintenance: stale profile cleanup, evidence retention,
   session leak scan, ingest thread health.
3. Check cooldown state; sleep until cooldown expires instead of hammering.
4. If no pending work is due, sleep briefly and re-check.

### 3. Claim

Atomically claim the next eligible `pending` item ordered by priority and
`next_attempt_at`:

```sql
UPDATE work_items
SET status='in_progress', claimed_at=?, attempts=attempts+1, updated_at=?
WHERE id = (
  SELECT id FROM work_items
  WHERE status='pending' AND next_attempt_at <= ?
  ORDER BY priority DESC, next_attempt_at ASC, id ASC
  LIMIT 1
)
```

Read back the row; if another worker won the race, continue.

### 4. Run one attempt

Spawn a fresh child worker/process with a hard timeout:

1. Pass the work item id, target, credential reference, profile path, session
   id, route version, and runtime profile.
2. Inside the child, run the route through UC-2-MCP with unique identity and
   egress.
3. Parent updates heartbeat during the attempt and enforces timeout.
4. On timeout/interruption, terminate the child process group, release the
   claim, and clean the session/profile.

Never run attempts in the parent process; a browser hang or crash must not
kill the scheduler.

### 5. Classify and finalize

Classify the outcome before writing state:

| Outcome | Queue state | Attempt accounting | Next action |
| :--- | :--- | :--- | :--- |
| Login success with complete evidence | `success` | credential attempt consumed | Deliver complete REA capture inventory (bridge fields + HAR/API/OpenAPI/DOM/storage/selectors/anti-bot/accessibility/screenshots/telemetry) through selected channel; close/clean. |
| Login success but required evidence missing/truncated | `pending` (or `failed` after capture retry cap) | credential attempt consumed | Re-capture or requeue the capture stage; never mark success on screenshot-only/partial evidence. |
| Login success but delivery failed/unverified | `pending` (or `failed` after delivery retry cap) | credential attempt consumed | Retry delivery through selected channel adapter; record exact adapter error; preserve evidence. |
| Credential rejected after challenge cleared | `failed` if attempts exhausted, else `pending` | credential attempt consumed | Backoff; quarantine/reject credential after max. Confirm localized `failure_text` markers and official-domain URL before classifying. |
| Challenge/infra failure | `pending` (or `failed` after max infra) | credential attempt not consumed | Exponential backoff; cooldown on risk/rate-limit; honor `challenge_stage` and OCR reload retries. |
| Inline form CAPTCHA misclassified or OCR unreadable/rejected | `pending` (or `failed` after max challenge attempts) | credential attempt not consumed | Requeue with stage-aware policy: type credentials first, reload for a fresh challenge, honor `retry_text` and submit ownership. |
| Blocked page / egress risk block (`blocked_page.suspected`/`blocked_text`) | `pending` with cooldown (or `failed` after egress policy cap) | credential attempt not consumed | Rotate/rebind egress, cool down, allocate fresh profile; never submit credentials on the block page. |
| Marketing homepage false positive | `pending` for re-verification (or `failed` if route predicate is wrong) | credential attempt consumed | Require multi-signal official-domain success; repair predicate and re-canary before retrying. |
| Official-domain/redirect mismatch | `failed` | credential attempt not consumed | Record chain; reject lookalike/phishing clone; repair entry URL/allow-list. |
| Interrupted/stopped | `pending` | attempt released | Reclaim on next loop. |
| Worker crash/timeout | `pending` (or `failed` after max infra) | credential attempt not consumed | Release claim with backoff; cleanup. |
| Unsupported capability | `failed` | no retry loop | Record capability gap. |

Persist result, report path, error reason, duration, and next_attempt_at
atomically. Emit an event row for every transition.

### 6. Pace and cleanup

After each attempt:

- call `mcp_uc_browser_close` and clean the profile/evidence per retention;
- wait the configured pace/cooldown;
- re-check queue counts and heartbeat before claiming again.

## Bulk reset and requeue safety

When a user or policy requires restarting a batch or requeueing completed items
(for example because a required evidence capture was missing):

1. Back up the queue/state database before mutation and record the backup path.
2. Preserve existing evidence, event history, and delivery records; never delete
   them to force a clean rerun.
3. Reset only the explicitly selected scope/status and clear attempts/cooldowns
   according to policy; record before/after counts.
4. Verify item ordering, claimability, and service health after restart.
5. Confirm the new run produces the complete required evidence bundle and
   verified delivery before declaring success.

## Retry and cooldown policy

- Credential attempts: default 2-3 attempts per credential, with backoff
  between attempts; after exhaustion mark `failed` and quarantine.
- Infra attempts: separate counter with higher cap; exponential backoff; risk
  or rate-limit codes trigger a global cooldown and fresh identity/egress for
  the next attempt.
- Challenge attempts: separate counter; inline CAPTCHA OCR no-reading/rejection
  reloads count against the challenge attempt cap, not the credential cap.
- Never retry a credential rejection by rotating identity or changing target,
  and never classify a blocked page, unresolved challenge, or marketing
  homepage as a credential rejection or success.
- Cap concurrency to protect the target and local resources; back off on
  repeated infra/risk failures.

## Failure and recovery matrix

| Signal | Scheduler response |
| :--- | :--- |
| Stale `in_progress` claim | Recover on startup/loop per lease timeout; requeue or fail. |
| Orphan browser session | Close via `mcp_uc_browser_close`; clean profile. |
| Worker process timeout | Kill process group; release claim with infra backoff; cleanup. |
| MCP server unavailable | Back off, probe health, retry; do not burn credential attempts. |
| Rate-limit/risk cooldown | Sleep until cooldown; reset streak after successful pass. |
| Disk/evidence pressure | Prune according to retention; keep reports/evidence required by policy. |
| Missing/truncated REA evidence | Re-capture with higher limits or requeue capture stage; do not mark success. |
| Blocked-page signal or egress block | Pause the target/egress pool, cool down, rotate egress, and re-check `blocked_page` before the next claim. |
| Challenge stage mismatch or OCR retry loop | Inspect `challenge_stage`, `retry_text`, and solver `submitted` flag; reload fresh challenge and stop after the challenge cap. |
| Delivery channel unavailable | Resolve channel from environment/config first; interactive menu only when available; unattended records `delivery_unconfigured`; record exact missing adapter/permission; do not silently substitute. |
| Repeated crash loop | Backoff and mark items infra-failed after cap; report. |

## Observability and reporting

Expose at least:

- queue counts by status and source;
- active work item, attempt, elapsed time, pid;
- success/failure rates, failure classes, infra streak, cooldown remaining;
- heartbeat freshness and worker uptime;
- evidence/report paths for recent items.

The scheduler is healthy when the heartbeat is fresh, the lock is held by one
worker, claims advance, retries follow policy, sessions are cleaned, and no
credential secret appears in logs or state files.

## Completion criteria

- All queued items are terminal or have a scheduled retry within policy.
- Every attempt has an outcome, report path (where required), and failure class.
- Every successful item has the complete REA evidence bundle and verified
  delivery through the selected channel, or an explicit unavailable/undelivered
  record with reason.
- No stale claims, leaked sessions, or unclean profiles remain.
- Metrics and heartbeat reflect the final state.
