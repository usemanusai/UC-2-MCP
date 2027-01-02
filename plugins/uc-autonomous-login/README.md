# UC autonomous login skills bundle

A plugin-ready bundle of fifteen agent-agnostic skills for building, running,
repairing, and learning from automated login routes with the UC-2-MCP server.
Each skill is a closed-loop procedure that uses UC-2-MCP tools as actuators and
live evidence as feedback, so an AI coding agent can operate without human
review between steps.

## Skills

| Skill | Purpose |
| :--- | :--- |
| `autonomous-multi-target-route-synthesis` | Build and repair complete login routes for one target or a batch/list of targets. |
| `autonomous-capability-audit` | Derive fingerprint, stealth, egress, challenge, extension, and interaction requirements from live evidence. |
| `autonomous-challenge-forge` | Detect unseen/failing challenges, capture evidence, forge/adapt a solver, replay, register, and fall back. |
| `autonomous-self-healing-route` | Diagnose drift, patch the route minimally, canary it, and roll back on regression. |
| `autonomous-identity-egress-lattice` | Allocate and verify one unique profile/fingerprint/egress binding per account attempt. |
| `autonomous-capture-learning-loop` | Turn REA captures and telemetry into a redacted corpus and validate strategy improvements. |
| `autonomous-objective-navigator` | Reach and verify the post-login objective, capture the complete REA inventory (HTML/innerHTML/outerHTML, DOM/storage/meta/links/scripts/frames, selectors, anti-bot, HAR, API/OpenAPI, accessibility, screenshots, telemetry) at landing and objective states, and deliver through the selected channel. |
| `autonomous-bulk-scheduler` | Run a durable, self-recovering queue with leases, retries, cooldowns, watchdogs, and safe backup/requeue for incomplete evidence or delivery. |
| `autonomous-evidence-delivery` | Deliver complete evidence bundles and failure alerts through any channel adapter resolved from environment variables/config first, with an optional interactive menu fallback, allow-lists, verification, and optional pinning. |
| `autonomous-credential-intake` | Discover, receive, parse (text/files/databases/documents/archives/images/OCR), normalize, deduplicate, validate, and quarantine credentials from any configured source channel. |
| `autonomous-full-login-route` | Run the complete A-Z route pipeline from intake through mapping, audit, implementation, full REA capture, verification, channel-agnostic delivery, and deployment. |
| `autonomous-rea-full-capture` | Export the full live REA capture inventory, including authenticated routes, HAR, API/OpenAPI, DOM/storage/meta/links/scripts/frames, HTML/innerHTML/outerHTML, visible text, selectors, anti-bot verdicts, screenshots, accessibility, and telemetry. |
| `autonomous-reinforcement-learning` | Turn real captures into a provenance-tagged corpus and mathematically evaluate/adapt challenge and route policies with replay, canary, and rollback. |
| `autonomous-captcha-extension-forge` | Trigger the forge for an uncovered CAPTCHA family: the discovering AI builds the Manifest V3 extension from live evidence, OCR judges and RL samples, proves it in live trials (~8/10), packages it, and registers it in the Google Chrome Extensions catalogue only when every gate passes. |
| `captcha-vision-solve` | Look at an image-grid CAPTCHA (reCAPTCHA v2/enterprise, hCaptcha, select-all-images widgets) with the agent's own vision model and click the tiles by coordinate when no solver extension produced a token. |

## Use with any AI coding agent

The canonical skill files live at `skills/<name>/SKILL.md` in the repository
root. This bundle contains synchronized copies of all fifteen skills under
`skills/` so the folder can be installed as one plugin.

- **Repository/agent skills:** copy the folders from `skills/` into
  `.agents/skills/` (or your agent's skills directory), or point the agent at
  `skills/<name>/SKILL.md` directly.
- **Capy plugin:** add this repository as a plugin using the folder
  `plugins/uc-autonomous-login` (Settings → MCP & plugins → Add your own →
  GitHub repository, or `tools.plugin.save` on the folder). The manifest
  `plugin.json` exposes the fifteen skills under the plugin's Skills list.
- **ARTEX/other skill runners:** copy the desired `skills/<name>/` folders
  into the runner's skills directory; every skill declares `mcps: uc` under
  `metadata` and names the exact UC-2-MCP tools it uses.

## Orchestration

The skills compose in loops:

1. `autonomous-credential-intake` feeds the queue; `autonomous-full-login-route`
   runs the complete intake-to-deployment pipeline when a user asks for a full
   route from scratch.
2. `autonomous-multi-target-route-synthesis` maps targets and calls
   `autonomous-capability-audit`, `autonomous-challenge-forge`,
   `autonomous-captcha-extension-forge`, and
   `autonomous-identity-egress-lattice`.
3. `autonomous-bulk-scheduler` runs the route at scale, using
   `autonomous-self-healing-route` and `autonomous-objective-navigator` on
   outcomes.
4. `autonomous-rea-full-capture` exports complete live navigation and
   authenticated-page captures; `autonomous-reinforcement-learning` and
   `autonomous-capture-learning-loop` learn from real evidence and feed
   validated improvements back.
5. `autonomous-evidence-delivery` sends verified results/alerts through the
   channel adapter selected by environment variables/config (for example
   `UC_DELIVERY_CHANNEL`, `UC_DELIVERY_ADAPTER`, `UC_DELIVERY_DESTINATION`)
   for chat, email, webhook, object storage, filesystem, or custom adapters;
   the interactive menu is only a fallback when nothing is configured and a
   human is present, and unattended runs record `delivery_unconfigured`. Full
   REA capture inventory (HAR, API/OpenAPI, DOM/storage/meta/links/scripts/
   frames, HTML/innerHTML/outerHTML, visible text, selectors, anti-bot,
   accessibility, screenshots, telemetry) is the default evidence bundle and
   is tunable via `UC_EVIDENCE_*` variables.

## Synchronization

The repository copies under `skills/` are the canonical source. After editing
a skill, refresh this bundle with:

```sh
scripts/sync-autonomous-login-bundle.sh
```

The script copies every `skills/<name>/SKILL.md` folder into this plugin folder
and removes bundle copies whose canonical skill no longer exists. It keeps the
manifest version unchanged unless edited.
