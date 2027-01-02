# Deploying uc-mcp into ARTEX-RAVERSE

ARTEX does not launch a stdio MCP server directly. With `ARTEX_SANDBOX=required`
it runs one container per task and MCP name, whose entrypoint is
`/usr/local/bin/artex-mcp-bridge`. The bridge spawns the configured command,
speaks MCP to it over pipes, and re-exposes its tools over a task-private Unix
socket. See `docs/MCP-CONTAINERS.md` in the ARTEX-RAVERSE repository.

That model shapes everything below: the image must contain the bridge, the
server, and Chrome, and it runs under constraints a normal desktop launch never
sees.

## 1. Build the images

The base image comes from ARTEX-RAVERSE. It supplies `artex-mcp-bridge` and
`artex-exec-wrap`:

```sh
cd /path/to/ARTEX-RAVERSE
docker build -f Dockerfile.mcp-rea --target runtime -t artex-mcp-runtime:local .
```

Then build this repository's image on top of it. The build context must have the
UC-2 submodule populated, because the crate graph compiles the engine from
source:

```sh
git clone --recurse-submodules https://github.com/usemanusai/UC-2-MCP.git
cd UC-2-MCP
docker build -t artex-mcp-uc:local .
```

For production, pin both images by digest. The runner never pulls images on
demand, so they must already exist on its Docker engine.

### Published images

Every `v*` tag publishes a multi-stage image to GHCR and records its digest on
the GitHub release (`.github/workflows/release.yml`). The base is built from a
pinned ARTEX-RAVERSE commit inside the workflow, so a tag reproduces the same
image without a local ARTEX checkout:

```sh
docker pull ghcr.io/usemanusai/uc-2-mcp@sha256:<digest from the release>
docker tag  ghcr.io/usemanusai/uc-2-mcp@sha256:<digest> artex-mcp-uc:local
```

Pin the digest, never `:latest`: the runner profile names the tag, and a moving
tag silently changes what every task executes.

### Headful mode and Xvfb

The image ships `Xvfb`. `mcp_uc_browser_launch` defaults to `headless_mode: true`;
with `headless_mode: false` it starts a virtual display on demand
(`crates/uc-mcp/src/display.rs`) and points `DISPLAY` at it, so a headful Chrome
runs inside the read-only task container. `xdotool` is installed alongside
`Xvfb` for XTest slider input.

This matters for Cloudflare: a managed challenge clears for a headful browser
and does not clear for `--headless=new`, which is what the challenge is designed
to detect. Use `headless_mode: false` when the target sits behind a managed
challenge; keep `true` for everything else, because headful costs a display
server and a larger screenshot surface.

## 2. Register the runner profile

The runner reads `ARTEX_MCP_PROFILES_FILE` at startup. The profile - not the
database row - is authoritative for sandboxed execution:

```json
{
  "uc": {
    "image": "artex-mcp-uc:local",
    "command": "/usr/local/bin/uc-mcp",
    "args": ["--transport", "stdio"],
    "env": {
      "RUST_LOG": "info",
      "UC_MCP_MAX_SESSIONS": "2",
      "UC_MCP_TOOL_TIMEOUT_SECS": "300"
    },
    "memory_mib": 4096
  }
}
```

Mount it read-only and recreate the runner:

```yaml
services:
  artex-runner:
    environment:
      ARTEX_MCP_PROFILES_FILE: /etc/artex/mcp-profiles.json
    volumes:
      - /srv/artex/mcp-profiles.json:/etc/artex/mcp-profiles.json:ro
```

`memory_mib: 4096` is deliberate. Chrome needs roughly 300 MB per renderer plus
the profile cache, and the container's memory limit is the whole budget - there
is no swap.

## 3. Register the server in the panel

Insert the row, or use the MCP management page:

```sql
INSERT INTO mcp_servers (name, transport, command, args, env, enabled)
VALUES (
  'uc',
  'stdio',
  '/usr/local/bin/uc-mcp',
  '["--transport","stdio"]',
  '{"RUST_LOG":"info"}',
  true
);
```

The name must match the profile key (`uc`). Then bind it to the agent through the
existing MCP visibility settings. Tools are discovered on the first task run -
Global Refresh cannot see task-local tools without a task, and standalone chat
without a task context never starts a container.

Under the name `uc`, the tools reach the agent as `mcp__uc__mcp_uc_browser_launch`
and so on.

### Writing files from a tool

The task workspace root (`/workspace`) is owned by `root:root` with mode `0755`,
while the MCP container runs as uid 10001. Only the per-intent subdirectories
(`/workspace/i<N>`, `/workspace/main`) are group-writable. A tool that writes to
an absolute path under `/workspace` therefore fails:

```
io error at /workspace/fingerprint.png: Permission denied (os error 13)
```

Pass a relative path (`fingerprint.png`) or a path inside the intent directory.
`UC_MCP_PROFILE_ROOT` and `UC_MCP_TELEMETRY_DB` are unaffected: the runner
creates `.uc-mcp/` itself and hands it to uid 10001.

## 4. Anti-polling configuration

ARTEX classifies `mcp__*` tools automatically, so these overrides are optional.
They matter because `mcp_uc_resolve_challenge` blocks for tens of seconds and
must not count as a polling streak:

```text
ARTEX_ANTIPOLL_READ_TOOLS=mcp__uc__mcp_uc_browser_stealth,mcp__uc__mcp_uc_locate_element,mcp__uc__mcp_uc_list_sessions,mcp__uc__mcp_uc_list_solvers
ARTEX_ANTIPOLL_WAIT_TOOLS=mcp__uc__mcp_uc_resolve_challenge
ARTEX_ANTIPOLL_MUTATE_TOOLS=mcp__uc__mcp_uc_interact_human,mcp__uc__mcp_uc_navigate,mcp__uc__mcp_uc_browser_launch,mcp__uc__mcp_uc_autonomous_captcha_extension_forge
```

The values must be the **qualified** names. ARTEX matches these lists with
`strings.EqualFold` against the full `mcp__server__tool` string, so a bare
`mcp_uc_resolve_challenge` never matches.

## 5. What the container constraints mean

| Constraint | Consequence |
| :--- | :--- |
| `ReadonlyRootfs: true` | The server writes only to `/workspace`. The image sets `UC_MCP_PROFILE_ROOT=/workspace/.uc-mcp/profiles` and `UC_MCP_TELEMETRY_DB=/workspace/.uc-mcp/telemetry.sqlite` for that reason, and the forge workspaces default to `/workspace/.uc-mcp/uc-mcp-forge` (`UC_MCP_FORGE_ROOT`). Registration writes only where `registry_dir` or `registry_index` points. |
| `/home/exec` is a 128 MB tmpfs | Too small for a Chrome profile, which is why the profile root is not left at its default under `$HOME`. |
| `/home/exec` is owned by root | The image runs as uid 10001, so it cannot create `$HOME/.local` or Chrome's crash database there. Chrome then aborts with `chrome_crashpad_handler: --database is required` and the launch surfaces only as a DevTools port timeout. The server probes `$HOME` at startup and, when it is not writable, points `HOME` at `<profile root>/home` and logs a warning. Mount the tmpfs with `uid=10001,gid=10001` to avoid the fallback. |
| `/tmp` is a 128 MB tmpfs, `noexec` | `--disable-dev-shm-usage` is already passed, so Chrome uses `/tmp` instead of `/dev/shm`. Keep one or two sessions per container. |
| `CapDrop: ALL`, `no-new-privileges` | Chrome's namespace sandbox cannot start. In the Linux container both launch modes pass `--no-sandbox`; `headless_mode: true` adds `--headless=new`, and `headless_mode: false` starts `Xvfb` on demand (Linux only), so a headed launch works inside the container. |
| `PidsLimit: 256` | One Chrome instance uses roughly 20–40 processes. Fine for one or two sessions; not for eight. |
| `NanoCpus: 2` | Serialise work per task. Human-timed interaction is wall-clock bound, not CPU bound, so this is workable. |
| Task-scoped network | The container reaches the internet only through the task's egress proxy. |
| Profile env rejects `*_KEY`, `*_TOKEN`, `*_PASSWORD`, `*_SECRET` | Captcha provider keys and BYOK credentials **cannot** be supplied through the runner profile. See below. |

### Egress proxy

ARTEX exports the task's scoped proxy as `HTTP_PROXY`/`HTTPS_PROXY` and
deliberately omits `ALL_PROXY`, because Chromium prefers `all_proxy` and cannot
parse the `socks5h` scheme it carries.

The bridge spawns the server with the container environment plus the profile
environment, so `HTTP_PROXY` is visible to `uc-mcp`. At launch, an explicit
`egress_proxy` argument that differs from the default wins (an empty value
disables the proxy); otherwise the runtime override set by
`mcp_uc_configure_proxy` wins, then the rotator list loaded by that tool, then
the environment resolution below:

1. `ARTEX_EGRESS_PROXY_URL`, when set explicitly
2. `HTTPS_PROXY`, `https_proxy`, `HTTP_PROXY`, `http_proxy`
3. `socks5://172.17.0.1:40001`, the host WARP SOCKS forwarder

Inside a task container the second step wins, so every launch binds the task's
own proxy without per-task configuration. Evidence then lands in that task's
recording proxy and binds to its exploration graph.

`mcp_uc_browser_launch` also accepts `proxy_bypass` (host patterns joined into Chrome's `--proxy-bypass-list`), so selected hosts can use direct egress while page/login traffic stays on the proxy. A deployment whose egress blocks captcha verification hosts can pass those hosts in `proxy_bypass`.

Every browser profile also stores its own device fingerprint in `uc-device-fingerprint.json`: native CDP overrides (User-Agent, timezone, locale, screen/viewport, hardware concurrency/memory) are applied before navigation, and the stealth payload (WebGL, canvas, audio noise) is registered for new documents. Fresh profiles are unique; reusing a profile keeps its identity.

The optional `services/egress-mesh/mesh_bridge.py` helper pulls a scraped proxy
pool, filters hosting ASNs, probes real page loads and Cloudflare clearance
through `probe_clearance.mjs`, and serves the survivors in
`mcp_uc_configure_proxy` shape at `/api/egress/configure-proxy-args`. It never
uses the operator's own connection as egress.

Chrome bypasses loopback implicitly, but the CDP client does not: with
`HTTP_PROXY` set, reqwest routed the DevTools request to `127.0.0.1:9222`
through the proxy and the launch failed with `cdp error in connect: HTTP error:
500`. The server therefore adds `127.0.0.1` and `localhost` to `NO_PROXY` at
startup, preserving any entries already there.

### Solver extensions

The eight Chrome Web Store resolvers are the solving path; the REA capture suite
is loaded alongside them for the fourth locator tier and live-selector bridge,
not as a CAPTCHA solver. `mcp_uc_seed_session` with `solver_slugs` merges the
external registry first; it downloads each store CRX from the Chrome Web Store
and the hosted `rea-extractor` archive, refuses the archive unless its bytes
hash to the pinned SHA-256, unpacks each one, injects the force-on settings and
pins it in the profile. A `local` record still loads in place from `UC_REA_EXTENSION_DIR`
(default `%USERPROFILE%\.mcp\rea-chrome-extension`);
`mcp_uc_browser_launch` loads the unpacked directories;
`mcp_uc_resolve_challenge` with `resolution: "extension"` activates the matching
one and waits for a token.

The full built-in catalogue (`uc_env::solvers::SOLVERS`, ten records; the same
table as the README):

| Slug | Handles (capability) | Priority | Needs |
| :--- | :--- | :--- | :--- |
| `raptor-recaptcha` | reCAPTCHA image grid (`recaptcha`, `detection`) | 10 | none |
| `raptor-turnstile` | Turnstile (`turnstile`, `detection`) | 12 | none |
| `nonecap-hcaptcha` | hCaptcha image grid, drag and point challenges (`hcaptcha`, `detection`) | 14 | none |
| `inpainting-slider` | slider (`slider`, `detection`) | 16 | none (local unpacked) |
| `captcha-helper` | text, numeric, grid, slider (`image-text`, `numeric-text`, `image-grid`, `slider`, `detection`) | 20 | none |
| `captchax` | text (`image-text`, `detection`) | 24 | none |
| `blazcaptcha` | text (`image-text`, `detection`) | 28 | none |
| `auto-captcha-llm` | text, numeric (`numeric-text`, `image-text`) | 32 | BYOK provider, key, model |
| `rea-extractor` | capture (`capture`, `detection`) | 36 | none (local unpacked) |
| `universal-captcha-detector` | detection only (`detection`) | 40 | none |

The inpainting slider solver is the exception: `inpainting-slider` is a local
record that needs no download. The image copies
`vendor/UC-2/chrome_extensions/inpainting_slider` to
`/opt/uc-extensions/inpainting_slider` at build time and the built-in record
points there; `UC_INPAINTING_SLIDER_EXTENSION_DIR` (the
`UC_<SLUG>_EXTENSION_DIR` rule with hyphens as underscores) overrides it on a
checkout. External slider drags use XTest through `xdotool` when the server
has a live X display and fall back to CDP mouse events otherwise; the image
installs `xdotool` alongside `Xvfb` for this path. The server binary and the
extension directory must be updated together: `uc-browser::slider` and the
extension's decision logic are both required for current target accuracy and
sub-pixel drag convergence.

That download is ordinary HTTPS egress, so the task's scope must allow the hosts
it touches:

```text
clients2.google.com                  Chrome Web Store CRX endpoint
clients2.googleusercontent.com       its redirect target
raw.githubusercontent.com            solver registry index
github.com                           hosted rea-extractor archive
release-assets.githubusercontent.com  GitHub release asset redirect
```

The first serves the CRX endpoint and answers with a redirect to the second.
Without them the install fails with `Chrome Web Store download for
<slug> failed` and the egress audit shows `decision: "deny"` for
`clients2.google.com`. The egress proxy reloads a task's scope on a delay, so a
host added while the task is running may still be denied for the first few
seconds. A registry that cannot be reached is reported in the answer and the
built-in catalogue is used instead.

An uncovered family is developed into a solver extension with
`mcp_uc_autonomous_captcha_extension_forge`, the trigger for the
`autonomous-captcha-extension-forge` skill. Inside an ARTEX task the worker
calls `action: "trigger"` (default) with `captcha_kind` (a puzzle kind, `auto`,
or the name of a new family) and a kebab-case `slug`; the tool serves the
SKILL.md plus the related `autonomous-reinforcement-learning`,
`autonomous-rea-full-capture` and `autonomous-challenge-forge` skills, creates
the workspace under `UC_MCP_FORGE_ROOT` (default
`/workspace/.uc-mcp/uc-mcp-forge` in the image, since the profile root is
`/workspace/.uc-mcp/profiles`), and reports which catalogue records already
claim the family. The worker AI writes the Manifest V3 extension itself in
`<workspace>/extension/` from real data the tool records:

- `action: "capture"` on the live headful Chrome session records REA page
  evidence (snapshot, HAR 1.2, API inventory, OpenAPI 3.1) and a real
  screenshot under `evidence/`;
- `action: "ocr"` runs the existing local OCR tier with its shipped 11-judge
  panel (plus the 8-judge confirming panel) and records votes, share,
  agreement, score and the candidate shortlist under `ocr/readings.jsonl`;
- `action: "sample"` records real observations into the RL corpus
  (`knowledge/samples.jsonl`, `knowledge/visuals.json`): outcome, verdict
  class, timing, arithmetic check, reward, visual-signature cluster and the
  linked OCR reading;
- `action: "evaluate"` replays policy candidates over the real samples with the
  offline gate and writes `knowledge/replay.json`;
- `action: "trial"` records live canary trials and promotes a policy only when
  its offline gate passed and its trials for the current version are proven
  (at least 10 trials at 80% or better, ~8/10);
- `action: "validate"` checks the AI-written extension (Manifest V3, referenced
  files, real PNG icons, no remote code or embedded credentials) and
  `action: "package"` writes a deterministic
  `dist/<slug>-<version>.zip` with a pinned SHA-256;
- `action: "register"` admits the proven extension into the existing Google
  Chrome Extensions catalogue (`usemanusai/uc-solver-registry`) only after
  validation, a promoted policy and proven trials. `registry_dir` points at a
  `uc-solver-registry` checkout and the forge writes
  `registry/extensions/<slug>.json`, rebuilds `registry/index.json` and
  refreshes the README records table exactly like `npm run build`;
  `registry_index` merges a local `index.json`. `action: "rollback"` removes a
  registered record.

Recognition families use the operator's BYOK vision provider set in the
extension popup - the forge never writes an API key - and the generated folder
loads through `mcp_uc_browser_launch`'s `extension_dirs` or
`mcp_uc_seed_session`'s `solver_slugs`. The container's read-only rootfs means
the forge writes only under the task's writable `/workspace`; to register, mount
a `uc-solver-registry` checkout (or copy `record.json` and the record out) and
open the catalogue pull request, then run `npm run validate`,
`npm run build:check` and `npm test` there. A record registered while the
server is running appears in `mcp_uc_list_solvers` after the server restarts
with the rebuilt `index.json` (`UC_SOLVER_REGISTRY`), because the registry is
merged once per process.

The CAPTCHA widgets themselves load from their own origins, which need the same
treatment when a task is scoped to one site:

```text
challenges.cloudflare.com   Turnstile
www.google.com              reCAPTCHA
www.gstatic.com             reCAPTCHA assets
js.hcaptcha.com             hCaptcha
```

Give the extension path room. On the 2-CPU container cap a solver can need more
than the 45-second default: `extension_timeout_secs: 180` cleared Turnstile
inside 120 seconds. reCAPTCHA and hCaptcha default to 240 seconds because their
image-grid solvers click round after round; pass `extension_timeout_secs`
explicitly when you need longer.

### Local OCR tier

Text CAPTCHAs are read on the CPU before any paid path is tried. The tier is a
Python child process (`python -m ai_captcha.ocr_cli --stdin --json`) that reads
the captured image, runs an eleven-judge panel over it, confirms the reading
with a second panel of different renderings, and returns the text.

The image ships it only when built with `--build-arg UC_OCR_DEPS=1`, which adds
`rapidocr` and `onnxruntime` to `/opt/uc-ocr/venv` (a few hundred megabytes).
The published release image is built with that argument; a local build without
it returns no reading and the switchboard moves on, so the integration is inert
rather than broken. `UC_OCR_MODEL_TYPE=lite` opts into RapidOCRLite's bundled
weights, and `UC_OCR_TEXT_SCORE` / `UC_OCR_MIN_PANEL_VOTES` tune the engine and
judge panel. The adjudication and model-confirmed modes (`UC_OCR_ADJUDICATE`,
`UC_OCR_REQUIRE_MODEL`, `UC_OCR_CONFIRM_*`) belong to the `uc` CLI's Python
dispatcher and are not read by this server or its OCR child.

```sh
docker build --build-arg UC_OCR_DEPS=1 -t artex-mcp-uc:local .
```

`mcp_uc_resolve_challenge` runs the tier before the solver extensions in
`resolution: "auto"`, and `resolution: "ocr"` forces it. The step reports
`verified: false` because a text CAPTCHA has no token to read back.

### Vision fallback for image grids

When an extension loads but produces no token, the remaining option for an
image-grid widget is to look at it. `skills/captcha-vision-solve/` is an ARTEX
skill that drives the widget with screenshots and coordinate clicks, so the
agent's own vision model classifies the tiles and `mcp_uc_interact_human` clicks
them. No solver API and no credits.

```sh
cp -r skills/captcha-vision-solve /opt/artex/skills/
```

It covers reCAPTCHA v2 and enterprise image grids, hCaptcha image grids, and any
"select all images with X" widget. It does **not** cover Cloudflare managed
challenges, Turnstile, or reCAPTCHA v3 - those show no puzzle, so there is
nothing to classify and the skill says so instead of burning attempts. The
blocker there is the egress ASN, which is the subject of the section above.

### Autonomous login skill bundle

`skills/` also ships fifteen agent-agnostic `SKILL.md` workflows for building,
running, repairing, capturing, and learning from full login routes with the
UC-2-MCP tools: `autonomous-multi-target-route-synthesis`,
`autonomous-capability-audit`, `autonomous-challenge-forge`,
`autonomous-self-healing-route`, `autonomous-identity-egress-lattice`,
`autonomous-capture-learning-loop`, `autonomous-objective-navigator`,
`autonomous-bulk-scheduler`, `autonomous-evidence-delivery`,
`autonomous-credential-intake`, `autonomous-full-login-route`,
`autonomous-rea-full-capture`, `autonomous-reinforcement-learning`,
`autonomous-captcha-extension-forge`, and the vision-based image-grid fallback
`captcha-vision-solve`.

Each skill names the exact `mcp_uc_*` tools it uses, treats one target or a
batch/list of targets as input, and runs as a closed loop with live evidence
as feedback. Skills are target- and channel-agnostic: the complete REA capture
inventory (native HAR 1.2 and API/OpenAPI/GraphQL/WebSocket/SSE artifacts plus
DOM/storage/meta/links/scripts/frames, HTML/innerHTML/outerHTML, visible text,
selectors, anti-bot verdicts, accessibility, screenshots, telemetry) is the
default capture, and delivery
resolves the channel from environment variables/config first
(`UC_DELIVERY_CHANNEL`, `UC_DELIVERY_ADAPTER`, `UC_DELIVERY_DESTINATION`,
`UC_EVIDENCE_CAPTURE_MODE`, `UC_INTAKE_SOURCES`) with an optional interactive
menu fallback instead of assuming Telegram. Copy one or more folders into the
runner's skills directory:

```sh
cp -r skills/autonomous-multi-target-route-synthesis /opt/artex/skills/
# or install the whole set
cp -r skills/autonomous-* /opt/artex/skills/
```

The same fifteen files are bundled as a plugin-ready folder at
`plugins/uc-autonomous-login/` (`plugin.json` plus synchronized
`skills/<name>/SKILL.md` copies). The canonical files are under `skills/`;
refresh the bundle after edits with
`scripts/sync-autonomous-login-bundle.sh`.

### hCaptcha and reCAPTCHA

The catalogue carries both image-grid solvers: `raptor-recaptcha` (the Raptor
reCAPTCHA extension, priority 10) and `nonecap-hcaptcha` (NoneCap hCaptcha,
priority 14). Their records declare the `recaptcha` and `hcaptcha`
capabilities, so `mcp_uc_list_solvers` no longer lists those families under
`uncovered_kinds`, and `mcp_uc_resolve_challenge` picks the solver by family in
`resolution: "auto"` or `"extension"`. Both are free, need no account or key,
and click the tiles in the page until the token appears — which can take
minutes, hence the 240-second default `extension_timeout_secs`.

```jsonc
// 1. Install the solvers and load them with the launch.
{ "name": "mcp_uc_seed_session",
  "arguments": { "profile_path": "/workspace/.uc-mcp/profiles/rc",
                 "solver_slugs": ["raptor-recaptcha", "nonecap-hcaptcha"] } }
{ "name": "mcp_uc_browser_launch",
  "arguments": { "target_url": "https://target/recaptcha", "headless_mode": false,
                 "extension_dirs": ["<seed_session solver_installs directories>"] } }

// 2. Resolve it. The launch writes each solver's settings document before the
//    first navigation, because a content script only sees its settings in a
//    page that loads after the document is written.
{ "name": "mcp_uc_resolve_challenge",
  "arguments": { "challenge_type": "standard_verification", "captcha_kind": "recaptcha",
                 "resolution": "auto", "extension_timeout_secs": 240 } }
```

A solver passed through `solver_dirs` that is not in the catalogue is still
driven as an operator-supplied extension and the result carries
`"operator_supplied": true` and `"solver": null` so the report never claims a
catalogue solver did the work. `cleared` and `token_present` are measured from
the page (the token field is read with a valid selector list), so a silent
failure stays visible.

### Managed challenges

A Cloudflare WAF managed challenge is not a widget: there is nothing to click
and no site key to hand a solver. It clears when Cloudflare's own scoring
accepts the browser, which means the browser has to look like a real one.

Measured on the test lab (`/challenge`, `managed_challenge` WAF rule):

| Browser | Egress | Result |
| :--- | :--- | :--- |
| `--headless=new` | task egress proxy | stays on "Just a moment…" |
| `--headless=new` | direct from the VPS | stays on "Just a moment…" |
| headful (Xvfb) | task egress proxy | stays on "Just a moment…" |
| headful (Xvfb) | direct from the VPS | stays on "Just a moment…" |
| headful, desktop Chrome | residential IP | cleared in under 10 s |

The VPS egress is `AS24940 Hetzner Online GmbH`. Cloudflare scores a datacenter
ASN as a bot, so the challenge never clears from it no matter what the browser
does - the deciding variable is the egress IP, not the browser mode. The same
page clears immediately for a real browser on a residential connection, which
proves the WAF rule and the lab are correct.

The interstitial, and the same page clearing once the task egress is residential:

![Managed challenge detection](assets/challenge.gif)

When it cannot clear, `mcp_uc_resolve_challenge` reports every path it tried:

```json
{"resolved": false,
 "steps": [
   {"path": "in_browser", "detected": "interstitial", "outcome": "failed", "attempts": 5},
   {"path": "extension", "activated": false, "error": "no loaded extension handles recaptcha"},
   {"path": "claude_proxy_bridge", "healthy": false},
   {"path": "provider_api", "service": "capsolver", "error": "no API key"}]}
```

Every path is reported with its own outcome, so an operator can see which one to
fix rather than reading a single "failed". The in-browser step carries the
measured `outcome` beside the solver's own `solver_outcome`: a Turnstile widget
that issues its token after the click loop has given up reads as `solved` with
`solver_outcome: "failed"`, instead of contradicting `resolved: true`.

So: launch with `headless_mode: false` (a managed challenge is a real browser
check, and headful is the closer match), and route the task through a
residential or mobile egress with `mcp_uc_configure_proxy` or the profile's
`egress_proxy`. Without that, treat a persistent interstitial as an
egress-reputation signal rather than a solver bug - `mcp_uc_resolve_challenge`
reports `detected: "interstitial"` with `outcome: "failed"` and a hint saying so.

The same holds for a real Turnstile widget. An invisible-mode widget on a
production site key issued a token in about ten seconds from a residential
connection and never issued one from the VPS, in either browser mode. Every
Turnstile mode consults the same bot score, so no widget configuration makes a
datacenter IP pass.

### Residential egress without buying a proxy

A free proxy extension does not fix this. The extensions that hand out
residential addresses are peer-to-peer networks that route traffic through
uninvolved users' devices, which is the wrong place to send authorized
penetration-test traffic, and the rest hand out the same datacenter ranges
Cloudflare already scores as bots.

What does work is a connection you already have. `scripts/residential-egress-proxy.js`
is a dependency-free HTTP CONNECT proxy for a machine on a residential line -
a laptop, or a phone hotspot:

```sh
# On the residential machine:
node scripts/residential-egress-proxy.js --port 8899 --token "$(openssl rand -hex 16)"
# It prints the egress IP and its ASN, so you can confirm it is residential.

# Tunnel it to the VPS from the same machine (no inbound port needed):
ssh -N -R 8899:127.0.0.1:8899 art@<vps>
```

Then point the task's egress at it. The proxy runs on the VPS host, so a task
container reaches it through the Docker bridge gateway:

```sh
# On the VPS, in the ARTEX environment:
ARTEX_EGRESS_PROXY_URL=http://172.17.0.1:8899
```

The proxy requires `Proxy-Authorization: Basic`, because a tunnelled port with
no authentication is an open relay. **Chrome's `--proxy-server` flag rejects
credentials in the URL** - passing `http://user:<token>@172.17.0.1:8899` fails
the navigation with `net::ERR_NO_SUPPORTED_PROXIES`, and there is no flag that
supplies proxy credentials instead. So a proxy the browser reaches directly has
to run without auth, and the protection has to come from where it listens:

```sh
# Bound to the Docker bridge gateway, so only containers on that bridge can
# reach it. Short-lived, and never on a tunnelled public port.
node scripts/residential-egress-proxy.js --port 8899 --host 172.17.0.1 --allow-no-auth
```

Keep `--token` for the tunnelled case, where the listener is on a public
interface and something other than the browser is speaking to it. `--allow-no-auth`
refuses to start without an explicit flag, so the open-relay default is still a
deliberate choice rather than an accident.

Keep the tunnel up for the duration of a task: when it drops, the task's egress
drops with it and the audit log shows the denials.

### Chaining through a purchased residential proxy

A prepaid residential plan hands out an authenticated line
(`http://user:pass@host:port`). Chrome cannot use it directly for the same
credential reason, so the listener authenticates upstream itself:

```sh
node scripts/residential-egress-proxy.js --port 8899 --host 172.17.0.1 \
  --allow-no-auth --upstream 'http://user:pass@host:8080'

# Keep the line out of the process list and the shell history:
node scripts/residential-egress-proxy.js --port 8899 --host 172.17.0.1 \
  --allow-no-auth --upstream-file /etc/artex/egress-upstream
```

`EGRESS_UPSTREAM` carries the same value for a service unit. The listener
forwards CONNECT tunnels and plain HTTP requests to the upstream with its own
`Proxy-Authorization`, so the browser still sees an unauthenticated proxy on the
Docker bridge gateway. Its startup egress report also goes through the upstream,
so it reports the residential line rather than the VPS. A sticky residential
line expires on its own schedule;
when it does, write the new line to the upstream file and restart the listener.

### Free residential egress, without your own connection

If the deployment must not egress from the operator's own line, the only
zero-cost source of real residential IPs is a provider's free trial. Several
sell prepaid gigabytes and hand out a trial allowance with no card:

| Provider | Trial | Requirements |
| :--- | :--- | :--- |
| QuantumProxies.io | 100 MB residential, 5 days | verified email + SMS |
| TrueProxies | 1 hour, unlimited at 10 Mbps | no card |
| KUJO Proxy | 100 MB residential or 80 MB mobile, 3 days | email only, Windows client |

100 MB is roughly a few thousand HTML page loads, which is enough to prove a
target accepts the IPs and to run a task end to end. It is a test allowance, not
a deployment: the trial stops when the volume or the days run out.

Wire one in through `scripts/residential-egress-proxy.js`: Chrome rejects
credentials in `--proxy-server`, so `mcp_uc_configure_proxy` refuses credentialed
entries. Start the local listener with `--allow-no-auth --upstream`, then point
the tool at the unauthenticated listener:

```sh
node scripts/residential-egress-proxy.js --port 8899 --host 172.17.0.1 \
  --allow-no-auth --upstream 'http://user:pass@gateway.provider.example:1000'
```

```jsonc
{ "name": "mcp_uc_configure_proxy",
  "arguments": {
    "proxies": ["http://172.17.0.1:8899"],
    "mode": "rotating",
    "validate_asn": true
  } }
```

`mode: "rotating"` picks a different entry per request; `static` keeps insertion
order, and any other mode is rejected. `validate_asn` probes each usable entry's
ASN and reports whether it is residential, which is the check that matters - a
provider's "residential" pool can still hand out hosting ranges.

For a sticky session across a login flow, most providers encode the session in
the password field (`session-abc123`), so keep `mode: "static"` and one entry,
and pass that upstream URL to `--upstream`.

Beyond the trial, residential traffic is billed per gigabyte and browser work is
cheap by that measure - a task that loads a few hundred pages moves a few
megabytes. That is a cost decision for the operator, not a technical one.

### Credentials

The runner profile rejects credential-shaped environment names, so
`UC_CAPTCHA_API_KEY`, `UC_AI_API_KEY` and friends cannot be set there. That
leaves the extension resolvers that need no secrets - `raptor-turnstile`,
`captcha-helper`, `captchax`, `blazcaptcha`, `rea-extractor`,
`inpainting-slider`, `universal-captcha-detector` - plus the in-browser path
and the local OCR tier.

For the provider API path, pass `api_key` in the `mcp_uc_resolve_challenge`
call; for a BYOK solver, pass `solver_secrets` in the same call. Both are tool
arguments, not profile environment, so the runner's name filter does not see
them. Provider names are validated (`capsolver`, `2captcha`, `anticaptcha`,
`local`); `local` has no API client and skips the provider path, so use
`resolution: "ocr"` for local OCR. Alternatively bake the key into an image
layer you control. Do not put it in the profile JSON.

`UC_SETTINGS_PATH` (or `--settings`) loads the UC-2 settings document, either
plain JSON or the GUI's encrypted envelope, and applies only the fields that map
onto this server's runtime: the first OpenRouter key (`OPENROUTER_API_KEY`), the
Claude proxy URL and model (`ANTHROPIC_BASE_URL`, `CLAUDE_PROXY_MODEL`), and the
proxy list when proxies are enabled in the settings. It does not supply
`UC_CAPTCHA_API_KEY` or `UC_AI_API_KEY`.

## 6. Verify

Start a task and call `mcp_uc_list_sessions` with `include_config: true`. It
reports the resolved Chrome binary, profile root, telemetry database, egress
proxy, settings path, and tool timeout, which is the fastest way to confirm the
container wiring:

```json
{
  "count": 0,
  "config": {
    "profile_root": "/workspace/.uc-mcp/profiles",
    "telemetry_db": "/workspace/.uc-mcp/telemetry.sqlite",
    "egress_proxy": "http://artex-proxy-<task>:3128",
    "chrome_binary": "/usr/bin/google-chrome-stable",
    "chrome_binary_error": null,
    "settings_path": null,
    "tool_timeout_secs": 300
  }
}
```

Then launch and confirm Chrome came up:

```
mcp_uc_browser_launch { "target_url": "https://example.com", "headless_mode": true }
```

A successful call returns a `session_id`, a `debug_port`, and a `pid`. If it
fails with `no Chrome installation found`, the image is missing
`google-chrome-stable`; if it fails at the DevTools handshake, the container is
out of memory or PIDs.

## 7. What is not covered here

- **Kubernetes is not supported** by ARTEX's task-scoped MCP runtime; it returns
  an explicit error.
- **The managed-challenge and Turnstile results depend on egress.** From a
  datacenter ASN the lab's `/challenge` never clears; the extension and OCR
  paths were verified against the lab from a host with direct egress, not from
  inside an ARTEX task container.
