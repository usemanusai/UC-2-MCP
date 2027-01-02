---
name: autonomous-evidence-delivery
description: "Use this skill whenever UC-2-MCP route results, screenshots, extracted data, or final-failure alerts must be delivered to approved chat/webhook destinations and verified. Trigger for 'send results/screenshots to Telegram', 'failure alert with pin', 'approved private group', 'forbidden public chat', 'verify delivery/pin', or 'reliable evidence routing'. It enforces destination allow-lists and forbidden-chat blocking, redacts secrets, sends evidence/alerts, pins according to policy, verifies landed/pinned state via Telegram MCP, and records structured delivery results; do not use it for route generation, credential intake, or scheduler recovery."
metadata:
  mcps: uc
---

# Autonomous evidence delivery

Deliver the right evidence to the right destination and prove it landed. The
skill owns evidence selection, redaction, destination policy, message/photo
formatting, pinning, retry, and verification through Telegram MCP or the
project's configured delivery adapter.

It is autonomous: it chooses from the approved destination policy, sends,
verifies, retries, and reports delivery status without asking a human to
route messages.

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
  messages, filenames, or logs.
- Never deliver to a public chat unless the policy explicitly allows that
  public chat; default to private/approved destinations.
- Verify landed state (message exists, expected destination, pinned when
  required) before reporting success.
- Do not spam retries: cap delivery attempts and record failures.
- Respect pin policy: pin every alert when policy says 'pin all'; never
  auto-unpin a prior pinned message unless policy explicitly requires
  'latest only.'

## Inputs

| Input | Source |
| :--- | :--- |
| Evidence bundle | `mcp_uc_screenshot`, `mcp_uc_capture_page_evidence`, `mcp_uc_export_telemetry`, route report JSON. |
| Outcome | Success, final failure, retryable failure, objective result. |
| Delivery policy | Allowed/forbidden chat ids or webhook targets, message templates, pin rules, retry cap, redaction rules. |
| Destination permissions | Telegram MCP `getMe`, `getAdmins`, `getParticipants`, `getFullChat`. |

## Tool map

### Evidence creation (UC-2-MCP)

| Tool | Use |
| :--- | :--- |
| `mcp_uc_screenshot` | Capture success/post-login/objective screenshots (PNG). |
| `mcp_uc_capture_page_evidence` | Capture selectors, verdict, snapshot, URL/title metadata for the report. |
| `mcp_uc_export_telemetry` | Export tool-call and solver statistics attached to the report. |

### Delivery and verification (Telegram MCP)

| Tool | Use |
| :--- | :--- |
| `telegram-mcp.sendMessage` | Send text alerts/reports to an approved chat. |
| `telegram-mcp.sendFile` | Send screenshot/evidence files with a caption. |
| `telegram-mcp.pinMessage` | Pin an alert when pin policy requires it. |
| `telegram-mcp.unpinMessage` | Unpin only when policy explicitly requires it. |
| `telegram-mcp.listMessages` | Read recent messages to verify delivery. |
| `telegram-mcp.searchMessages` | Search for a sent alert/evidence caption or id. |
| `telegram-mcp.getFullChat` | Verify chat metadata and `pinned_msg_id`. |
| `telegram-mcp.getAdmins` | Verify bot/account admin/pin permissions. |
| `telegram-mcp.getParticipants` | Verify destination membership. |
| `telegram-mcp.getMe` | Resolve the sending identity id/username. |

If the project uses another adapter (webhook, email, Slack), apply the same
contract to that adapter's send/verify calls.

## Destination policy

Resolve destinations from policy every time; never hardcode a chat id in
route code when config can supply it.

```json
{
  "allowed": ["-100..."],
  "forbidden": ["-100..."],
  "pin_policy": "pin_each_final_failure",
  "success_evidence": ["post_login_screenshot", "objective_screenshot", "report"],
  "failure_notice": {"enabled": true, "fields": ["target", "account_id", "attempts", "reason"]},
  "retry_cap": 2
}
```

Rules:

- Intersect configured destinations with `allowed`; subtract `forbidden`
  unconditionally.
- If the intersection is empty, fail closed and report `no_approved_destination`.
- Verify the sending account/bot is a member/admin with send/pin rights before
  bulk delivery; if missing rights, report the exact permission gap.
- Keep public and private destinations distinct in config; a forbidden chat
  must never be used as a fallback.

## Delivery flows

### Success evidence

1. Collect artifacts from the successful run:
   - `mcp_uc_screenshot` post-login and objective screenshots;
   - `mcp_uc_capture_page_evidence` summary;
   - `mcp_uc_export_telemetry` reference;
   - route report with target/account reference, result, and timestamps.
2. Redact secrets; mask credential labels (for example first characters of
   username plus domain, never password).
3. Build captions that identify target, account reference, evidence index, and
   result without secrets.
4. Send each evidence file with `telegram-mcp.sendFile` (or adapter send) to
   every approved destination.
5. Record returned message ids and statuses in the report.
6. Verify each message via `listMessages`/`searchMessages` or the adapter's
   read-back API.

### Final failure alert

Send only for terminal failures (attempts exhausted / non-retryable class),
not for retryable pending or infra-backoff attempts.

1. Build a compact alert:
   `Login failed - target <target> - account #<id> - attempts <n>/<max>`
   followed by `Reason: <classified reason>`.
2. Send with `telegram-mcp.sendMessage` to every approved destination.
3. If `pin_policy` includes failure alerts, call `telegram-mcp.pinMessage` for
   each alert message. Keep prior pins pinned unless policy explicitly says
   latest-only; never silently unpin.
4. Verify message exists and pin state via `getFullChat`/`listMessages`.
5. Store message ids/pin status in the failure event/report.

### Delivery retry and failure

| Delivery failure | Action |
| :--- | :--- |
| Send timeout/network error | Retry up to `retry_cap` with backoff; keep evidence files intact. |
| Forbidden/blocked chat | Never retry; fail closed and report policy violation. |
| Bot lacks permission | Report missing send/pin/admin right; do not attempt workaround through forbidden chat. |
| Pin fails after send | Record partial delivery (`sent=true, pinned=false`) and retry pin only. |
| Verification cannot read destination | Report `sent_unverified`; do not claim verified delivery. |
| Duplicate risk | Use an idempotency key in message/report metadata; check recent messages before resending. |

## Delivery result contract

Return a structured result for every evidence bundle:

```json
{
  "delivery_id": "delivery-<run>-<timestamp>",
  "destination": "-100...",
  "kind": "success_evidence|failure_alert",
  "sent": [{"file": "post_login.png", "message_id": 123, "ok": true}],
  "pinned": [{"message_id": 124, "ok": true}],
  "verified": true,
  "error": null,
  "redaction_checked": true
}
```

## Verification and completion

- Every approved destination has a delivery record.
- Every sent message/photo is verified or explicitly marked unverified.
- Required pins are verified; no unintended unpin occurred.
- No forbidden destination received anything.
- No secret appears in captions, filenames, logs, or reports.
- Evidence artifacts remain available at their recorded paths for audit.
