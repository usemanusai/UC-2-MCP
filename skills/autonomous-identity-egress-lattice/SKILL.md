---
name: autonomous-identity-egress-lattice
description: "Use this skill whenever one or many accounts/targets must run through UC-2-MCP with strict identity isolation: unique browser profiles/sessions, per-profile fingerprints, verified proxy/WARP/residential egress, rotation on blocks, and cleanup after each attempt. Trigger for 'allocate unique fingerprints/profiles', 'proxy/WARP/residential egress per account', 'profile reuse contamination', 'identity lease', 'rotate egress', or 'verify egress before login'. It allocates, verifies, quarantines, and cleans identity/egress leases with zero manual allocation; do not use it for route logic, challenge solving, or credential validation decisions."
metadata:
  mcps: uc
---

# Autonomous identity and egress lattice

Allocate and verify one isolated identity and one verified egress binding for
each account attempt. The lattice is the safety layer that keeps accounts from
contaminating each other and keeps network behavior deterministic.

It is fully autonomous: it allocates, verifies, rotates, and cleans up from
UC-2-MCP state and reports. It never asks a human to pick a profile or proxy
for each account.

## Full-execution contract

- Execute every phase and sub-phase of this skill; do not finalize with partial work, unfinished checks, or unclassified outcomes.
- Use real tool calls, real targets, real evidence, and real results. Never use mocks, fake data, dummy values, simulations, demo modes, placeholders, TODO markers, or simplified logic.
- When implementing code, write complete modular typed production code with full error handling, retries, validation, persistence, and tests. Prefer Rust for backend, CLI, state, and native helpers; research dependencies and browser-extension APIs through Context7 and live web search before implementation; use maintained Rust GUI frameworks for GUI work and custom free ports after checking availability.
- Update project documentation wherever behavior, configuration, layout, or tests change.
- Work only on authorized targets; redact secrets; close every session and clean profiles.

## Non-negotiable rules

- One account attempt = one isolated profile + one fingerprint identity + one
  egress binding. Never reuse a profile/session/fingerprint across accounts.
- Never store raw passwords or session cookies in the identity ledger; store
  references/hashes only.
- Never alter the host's default route or global network configuration.
- Keep challenge hosts and explicitly bypassed hosts on their configured path.
- Verify identity and egress before login; record the verification result.
- Close and clean profiles/sessions after every attempt, success or failure.

## Inputs

| Input | Source |
| :--- | :--- |
| Account/work item | Queue record from `autonomous-bulk-scheduler` or route batch. |
| Target requirements | Capability profile from `autonomous-capability-audit`: egress class, bypass hosts, headless mode, stealth timing, concurrency. |
| Proxy/egress inventory | Configured proxy endpoints/rotation rules, WARP/forwarder, or residential egress provider references. |
| Constraints | Concurrency cap, cooldown rules, allowed rotation policy, retention/cleanup policy. |

## Tool map

| Tool | Lattice role |
| :--- | :--- |
| `mcp_uc_seed_session` | Prepare isolated Chrome profile/preferences and solver packages for one identity. |
| `mcp_uc_browser_launch` | Launch Chrome with the isolated profile, per-profile fingerprint, proxy binding, and CDP session. |
| `mcp_uc_browser_stealth` | Apply stealth payload at the policy-defined time (before navigation or after challenge). |
| `mcp_uc_configure_proxy` | Load/rotate/validate proxy egress; read binding and residential ASN quality. |
| `mcp_uc_list_sessions` | Track live sessions, ports, profiles, call counts, and resolved config (`include_config`). |
| `mcp_uc_browser_close` | Close one session or all sessions and release the identity lease. |
| `mcp_uc_capture_page_evidence` | Verify live page/fingerprint/anti-bot state after launch. |
| `mcp_uc_screenshot` | Capture verification proof for the identity/egress canary when needed. |
| `mcp_uc_export_telemetry` | Record timing/call data for the identity/attempt and detect anomalies. |

## Identity lease model

Create a lease before launch and release it only after cleanup:

```json
{
  "lease_id": "lease-<account-hash>-<attempt>-<timestamp>",
  "account_ref": "hashed-or-opaque-id",
  "target": "example.com",
  "profile_path": "/workspace/.uc-mcp/profiles/<unique-id>",
  "session_id": "unique-session-id",
  "fingerprint_seed": "derived-from-profile",
  "fingerprint_expected": "recorded-from-launch",
  "egress_ref": "proxy-or-egress-reference",
  "egress_mode": "static|rotating",
  "egress_verified": false,
  "state": "allocated|launched|verified|running|closed|cleaned|quarantined"
}
```

The lease must be unique across concurrent workers. If a lease already exists
for the same profile or session, refuse to launch until it is released or
quarantined.

## Allocation procedure

### 1. Acquire and isolate

1. Receive one work item (one account, one target attempt).
2. Derive a unique profile path and session id from the account hash, target,
   attempt number, and timestamp/random suffix.
3. Call `mcp_uc_seed_session` for that profile.
4. Ensure no live session uses the same profile path (`mcp_uc_list_sessions`).

### 2. Bind egress

1. Select the egress required by the capability profile:
   - static binding for stable account sessions;
   - rotating binding only when policy allows and the route tolerates IP change;
   - residential/mobile class when the target requires it.
2. Call `mcp_uc_configure_proxy` and read the binding/ASN report.
3. Apply any `proxy_bypass` hosts required for challenge assets or direct
   dependencies.
4. If egress validation fails, do not launch: rotate/retry per policy or mark
   the work item blocked/cooldown.

### 3. Launch with identity

1. Call `mcp_uc_browser_launch` with:
   - the unique profile path;
   - per-profile fingerprint enabled according to policy;
   - the egress binding;
   - the required headless/headful mode and bypass list.
2. Record returned `fingerprint`, `fingerprint_applied`, session id, port,
   user agent, and tab pruning/foreground state.
3. If the launch reports a reused profile, fingerprint mismatch, or failed
   proxy binding, abort and quarantine the lease.

### 4. Apply stealth at policy time

- If the capability profile requires clean pre-challenge fingerprint state,
  launch with patches disabled/reduced and call `mcp_uc_browser_stealth`
  after the challenge.
- Otherwise apply stealth before navigation.
- Never change stealth settings mid-account unless `autonomous-self-healing-route`
  validates it with a fresh canary.

### 5. Verify before login

Before submitting credentials:

- Confirm the live session is the lease's session via `mcp_uc_list_sessions`.
- Confirm the page is on the expected target/entry URL and that the final URL
  and redirect chain stay on the configured official domain(s); stop on a
  lookalike or phishing-clone redirect.
- Confirm the egress/verdict state is acceptable for the route. Call
  `mcp_uc_capture_page_evidence` and check `blocked_page.suspected`,
  `blocked_page.signals`, configured `blocked_text`, and `challenge_stage`;
  do not submit credentials on a suspected block page.
- Confirm explicit selectors resolve under `strict_explicit: true` before
  typing; a fallback selector means the lease/page is not ready for the route.
- Record a verification timestamp and evidence reference (page evidence or
  telemetry). If verification fails, close and reallocate.

### 6. Run, close, clean

1. Hand the verified session to the login flow.
2. On completion/failure/interruption, call `mcp_uc_browser_close` for the
   session.
3. Remove the profile and temporary evidence according to retention policy;
   preserve only required report/screenshot artifacts.
4. Release the lease and update the account attempt record.

## Rotation and repair rules

| Signal | Action |
| :--- | :--- |
| Egress ASN/risk block or `blocked_page.suspected` | Close session; rotate egress; cooldown; allocate fresh profile for next attempt; do not submit credentials first. |
| Official-domain or redirect mismatch | Close session; record redirect chain; reject lookalike/phishing clone; repair entry URL/allow-list before retrying. |
| Proxy validation failure | Do not launch; retry binding per policy or mark blocked. |
| Fingerprint mismatch or profile reuse | Abort launch; quarantine profile; allocate a new profile. |
| Stale/leaked session | `mcp_uc_browser_close` the leaked session; clean profile; release lease. |
| Rate limit across accounts | Increase pace/cooldown; do not parallelize more aggressively. |
| Credential rejected | Close/clean; release lease; do not rotate identity to retry the same credential. |

## Concurrency and resource rules

- Respect the configured concurrency cap; count only verified running
  sessions.
- Track active leases and ports with `mcp_uc_list_sessions`; close orphaned
  sessions before claiming new work.
- Keep one Chrome/profile per active lease; never share a debug port or profile
  directory.
- Clean stale profiles/sessions on startup and after crashes.

## Verification and reporting

The lattice is healthy when:

- every active run has exactly one lease, one profile, one fingerprint, one
  egress binding;
- no profile/session id appears in more than one active lease;
- egress verification passed before credentials were submitted;
- all sessions from finished attempts are closed and profiles cleaned;
- the identity ledger contains no secrets and records cleanup status.

Report counts: leases allocated, verified, rotated, quarantined, cleaned, and
active; list unresolved egress or profile issues.
