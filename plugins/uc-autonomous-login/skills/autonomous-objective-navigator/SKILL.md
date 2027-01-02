---
name: autonomous-objective-navigator
description: "Use this skill whenever authentication succeeds but the real goal is post-login: reaching a specific page/state (account, billing, cost center, API keys, settings, export), extracting data, or completing an authorized account action. Trigger for 'after login navigate to...', 'extract from the account page', 'reach the cost center/billing page', 'login works but route stops at dashboard', or 'verify the post-login objective'. It confirms authentication, discovers and ranks paths, handles modals/challenges, verifies an observable predicate, extracts declared fields, and captures proof; do not use it for the login flow itself (use autonomous-multi-target-route-synthesis) or route failure repair (use autonomous-self-healing-route)."
metadata:
  mcps: uc
---

# Autonomous objective navigator

Complete the post-login objective without a human pointing at links. After
login, discover the authenticated surface, plan a path to the requested
objective (account page, billing/cost center, API keys, settings, data export,
etc.), navigate there, verify the observable goal state, capture evidence,
and retry alternate paths when the expected state is missing.

The objective must be expressed as an observable predicate. 'Logged in' is
not enough when the task asks for a specific page or data.

## Full-execution contract

- Execute every phase and sub-phase of this skill; do not finalize with partial work, unfinished checks, or unclassified outcomes.
- Use real tool calls, real targets, real evidence, and real results. Never use mocks, fake data, dummy values, simulations, demo modes, placeholders, TODO markers, or simplified logic.
- When implementing code, write complete modular typed production code with full error handling, retries, validation, persistence, and tests. Prefer Rust for backend, CLI, state, and native helpers; research dependencies and browser-extension APIs through Context7 and live web search before implementation; use maintained Rust GUI frameworks for GUI work and custom free ports after checking availability.
- Update project documentation wherever behavior, configuration, layout, or tests change.
- Work only on authorized targets; redact secrets; close every session and clean profiles.

## Non-negotiable rules

- Work only within authorized targets and scope.
- Do not extract or store secrets beyond the explicit objective; redact
  credentials/tokens in reports.
- Do not take irreversible account actions (payments, deletions, key
  rotation, invites) unless the caller explicitly requested them and policy
  allows.
- Verify objective completion from page/DOM/visual evidence; never claim a
  page was reached without proof.
- Close sessions when finished.

## Inputs

| Input | Source |
| :--- | :--- |
| Authenticated session | Route/session id from login flow; session must already be verified by the login predicate. |
| Objective | Natural-language goal or structured predicate: target page name/URL pattern, visible text, element selector, extracted fields, or action. |
| Capability profile | Egress/fingerprint/challenge policy from `autonomous-capability-audit`. |
| Evidence requirements | Screenshot/report/delivery contract. |

## Tool map

| Tool | Navigator role |
| :--- | :--- |
| `mcp_uc_capture_page_evidence` | Discover post-login verdict, snapshot, links, forms, selectors, storage keys, and page state. |
| `mcp_uc_extract_accessibility_tree` | Understand navigation landmarks, menus, dialogs, and hidden/ignored nodes. |
| `mcp_uc_locate_element` | Resolve candidate links/buttons/fields across frames and selector tiers. |
| `mcp_uc_interact_human` | Click/type/scroll through navigation, menus, modals, search, and extraction flows. |
| `mcp_uc_navigate` | Follow direct URLs and redirects when a path is known. |
| `mcp_uc_resolve_challenge` | Clear a challenge that appears after login or on the objective page. |
| `mcp_uc_screenshot` | Capture visual proof of the reached objective and extracted state. |
| `mcp_uc_export_telemetry` | Record navigation steps, timings, and failures. |
| `mcp_uc_list_sessions` | Confirm the session/profile is the intended one before acting. |
| `mcp_uc_browser_close` | Close the session after the objective or terminal failure. |

## Objective contract

Before navigating, define the success predicate:

```json
{
  "objective_id": "obj-<target>-<timestamp>",
  "goal": "reach-cost-center-and-extract-balance",
  "success_predicate": {
    "any_of": [
      {"url_contains": "/account/costCenter"},
      {"visible_text": "Cost Center"},
      {"selector": "[data-testid=cost-center]"}
    ],
    "all_of": [
      {"authenticated": true},
      {"url_not_contains": "/login"}
    ]
  },
  "extract": [
    {"name": "balance", "from": "text-or-selector", "selector": null}
  ],
  "evidence": ["screenshot", "page_evidence", "telemetry"],
  "allowed_actions": ["navigate", "click", "scroll", "type"],
  "forbidden_actions": ["purchase", "delete", "rotate-key"]
}
```

If the caller's goal is vague, derive the most likely observable predicate
from the authenticated navigation/snapshot; record the interpretation and
confidence rather than asking a human to pick a selector.

## Navigation loop

### 1. Confirm authenticated state

- `mcp_uc_capture_page_evidence` with snapshot enabled.
- Confirm the post-login verdict and URL/title are not the login page.
- If still on login/challenge, return to the login route; do not navigate
  from an unauthenticated state.
- `mcp_uc_screenshot` to record the starting authenticated surface.

### 2. Discover paths to the objective

Build a candidate path set from:

1. Direct URL patterns derived from the goal and observed resource hosts
   (for example account/billing/settings paths).
2. Navigation links/menu items in the snapshot and accessibility tree.
3. Search boxes, command palettes, account menus, or help/support links that
   expose the target page.
4. Existing route/site map knowledge from the project or capture corpus.

Rank paths by directness and confidence. Prefer direct `mcp_uc_navigate` when
the URL is known and safe; otherwise use UI navigation via
`mcp_uc_locate_element` + `mcp_uc_interact_human`.

### 3. Execute and observe

For each candidate path:

1. `mcp_uc_navigate` or `mcp_uc_interact_human`.
2. Wait for readiness; re-capture page evidence after navigation.
3. Handle interstitials/modals/challenges:
   - modal/dialog -> inspect accessibility tree and click the relevant control;
   - new challenge -> `mcp_uc_resolve_challenge` and re-check;
   - redirect loop/error -> record and try next path.
4. Check the success predicate. If not met, extract newly discovered links and
   update the candidate set.
5. Stop when predicate passes or candidate paths are exhausted.

### 4. Verify and extract

- Verify the objective state from at least two signals when possible (URL +
  visible text/selector, or page evidence + screenshot).
- Run the declared extraction only for fields in the objective contract; keep
  values redacted if sensitive.
- Capture `mcp_uc_screenshot` (and full-page if useful) and
  `mcp_uc_capture_page_evidence` for proof.
- Export telemetry for the navigation trace.

### 5. Return result

Return an objective report:

```json
{
  "objective_id": "...",
  "status": "reached|not_reached|blocked",
  "path_taken": ["..."],
  "predicate_result": {"matched": true, "signals": []},
  "extracted": {},
  "evidence": {"screenshot": "...", "page_evidence": "...", "telemetry": "..."},
  "attempts": 1,
  "blocker": null
}
```

## Failure taxonomy

| Class | Signal | Response |
| :--- | :--- | :--- |
| `not_authenticated` | Redirected to login/challenge | Return to login route; do not continue. |
| `target_missing` | Authenticated but no path to objective found | Try search/sitemap/menus; report missing target with discovered navigation map. |
| `permission_denied` | 403/disabled page/role message | Report blocker; do not attempt privilege escalation. |
| `challenge` | Challenge appears post-login | Call `mcp_uc_resolve_challenge`; retry path once. |
| `ui_drift` | Expected link/selector missing | Re-read snapshot/accessibility tree; update path. |
| `extraction_mismatch` | Page reached but fields missing | Capture evidence; report partial extraction; try alternate selector. |
| `timeout` | Navigation/tool timeout | Retry once with adjusted wait; then report. |

## Verification and completion

- Objective predicate is proven by recorded evidence.
- Extracted values match the declared contract and contain no accidental
  secrets.
- Evidence paths are stored and referenced in the final report.
- Session is closed or handed back cleanly to the route/scheduler.
