# uc-2-mcp

[![CI](https://github.com/usemanusai/UC-2-MCP/actions/workflows/ci.yml/badge.svg)](https://github.com/usemanusai/UC-2-MCP/actions/workflows/ci.yml)

**A stealth browser for AI agents, over the Model Context Protocol.**

Most browser-automation MCP servers drive a headless Chromium that a
fingerprinting script spots in one line. This one wraps the
[UC-2](https://github.com/usemanusai/UC-2) engine: real Chrome, human-shaped
input, patched fingerprints, and a challenge resolver that reports what it
actually did instead of claiming a solve.

Built for [ARTEX-RAVERSE](https://github.com/usemanusai/ARTEX-RAVERSE) worker
agents. Works from any MCP client.

## Quickstart

```bash
git clone --recurse-submodules https://github.com/usemanusai/uc-2-mcp.git
cd uc-2-mcp
cargo build --release -p uc-mcp
./target/release/uc-mcp --transport stdio
```

Point your MCP client at that command. Then:

```jsonc
// 1. Start a browser. Returns a session_id every other tool accepts.
{"name": "mcp_uc_browser_launch", "arguments": {"target_url": "https://example.com"}}

// 2. Patch the fingerprint before the page can read it.
{"name": "mcp_uc_browser_stealth", "arguments": {"install_mode": "both", "probe": true}}

// 3. Drive it like a person.
{"name": "mcp_uc_interact_human", "arguments": {"action": "type", "selector": "#email", "text_content": "a@b.c"}}
```

`--list-tools` prints the registered names and exits.

## Demo

A real capture from the container image driving the
[test lab](https://uc-test.zero-api.dev) — a Cloudflare-hosted set of target
pages built for this server. Not a mockup.

`mcp_uc_interact_human` types with Gaussian inter-key timing and submits; the lab
sets a session cookie and redirects to the protected page.

![Human-like login against the test lab](docs/assets/login.gif)

The lab, with the target pages these clips run against:

![The UC-2 test lab index](docs/assets/lab-index.png)

## What it does

| Capability | How |
| :--- | :--- |
| **Real Chrome, not a headless shell** | Launches branded Chrome with stealth flags and an isolated profile, headless or headful under `Xvfb`. |
| **Fingerprint patches** | Rewrites `navigator`, WebGL, canvas and audio surfaces before the page's own scripts run. |
| **Human-shaped input** | Bézier cursor paths, Langevin micro-tremor, Gaussian WPM keystrokes, fBm scrolling. |
| **Element resolution that survives redesigns** | Explicit selector, then a 510-selector heuristic corpus, then DOM tree search. |
| **Challenge handling with a paper trail** | In-browser solving, then eight Chrome Web Store resolvers, then a Claude OCR bridge, then provider APIs — each path reports its own outcome. |
| **Egress control** | Proxy rotation, residential ASN validation, and a per-task recording proxy. |
| **Evidence** | PNG screenshots and a SQLite tool-call ledger, exportable as JSON or CSV. |

## Tools

| Tool | What it does |
| :--- | :--- |
| `mcp_uc_browser_launch` | Starts Chrome with stealth flags, an isolated profile, and the egress proxy; attaches a CDP page session. |
| `mcp_uc_browser_stealth` | Applies the navigator/WebGL/canvas/audio patches to the current document and every later one. |
| `mcp_uc_locate_element` | Three-tier resolution: explicit selector, 510-selector corpus, DOM tree search. |
| `mcp_uc_extract_accessibility_tree` | Returns the page's accessibility node graph. |
| `mcp_uc_interact_human` | Bézier cursor paths, Langevin micro-tremor, Gaussian WPM keystrokes, fBm scrolling. |
| `mcp_uc_resolve_challenge` | In-browser solving, the Claude OCR proxy bridge, then provider APIs. |
| `mcp_uc_configure_proxy` | Loads and rotates proxies, validates residential ASN quality, reports the egress binding. |
| `mcp_uc_seed_session` | Writes Chrome `Preferences`, downloads and installs solver packages, prepares an isolated profile. |
| `mcp_uc_list_solvers` | Lists the eight solver extensions with their capabilities, host scopes, and required credentials. |
| `mcp_uc_export_telemetry` | Exports tool-call records and solver statistics as JSON or CSV. |
| `mcp_uc_navigate` | Navigates and waits for `readyState === "complete"`. |
| `mcp_uc_screenshot` | Captures a PNG inline or to disk for evidence binding. |
| `mcp_uc_browser_close` | Terminates one session or all of them. |
| `mcp_uc_list_sessions` | Lists live sessions, ports, profiles, and call counts. |

Every tool delegates to an existing UC-2 crate and adds only the MCP surface:
typed JSON schemas, session lifetime, and telemetry. No browser logic, selector
corpus, or interaction model is reimplemented here.

## Solver extensions

UC-2 ships a curated catalogue of eight Chrome Web Store resolvers
(`uc_env::solvers::SOLVERS`). `mcp_uc_list_solvers` exposes it,
`mcp_uc_seed_session` downloads and installs packages, and
`mcp_uc_resolve_challenge` activates one through the `Extensions` CDP domain.

| Slug | Handles | Priority | Needs |
| :--- | :--- | :--- | :--- |
| `raptor-recaptcha` | reCAPTCHA | 10 | — |
| `raptor-turnstile` | Turnstile | 12 | — |
| `captcha-helper` | text, numeric, grid, slider | 20 | — |
| `captchax` | text | 24 | — |
| `blazcaptcha` | text | 28 | — |
| `auto-captcha-llm` | text, numeric | 32 | BYOK provider, key, model |
| `autofill-aims` | AIMS site login | 36 | AIMS roll number, password |
| `universal-captcha-detector` | detection only | 40 | — |

hCaptcha has **no** extension in the catalogue; `mcp_uc_list_solvers` reports it
under `uncovered_kinds`. That is a catalogue gap, not a server limit: pass any
unpacked hCaptcha extension in `solver_dirs` and `mcp_uc_resolve_challenge`
drives it, reporting `"operator_supplied": true` with `"solver": null` so the
result never claims a catalogue solver did the work.

Credentials come from the environment (`UC_AI_PROVIDER`, `UC_AI_API_KEY`,
`UC_AIMS_USERNAME`, ...) or from the `solver_secrets` argument, which overrides
the environment per call.

**Loading extensions on modern Chrome.** Branded Chrome 137 and later ignore
`--load-extension`, and the `--disable-features=DisableLoadExtensionCommandLineSwitch`
workaround stopped working in Chrome 139. The supported path is
`Extensions.loadUnpacked` over the browser-level CDP connection, which needs
`--enable-unsafe-extension-debugging`. `mcp_uc_browser_launch` passes both flags
and loads every `extension_dirs` entry after Chrome is up, reporting the
resulting IDs under `extensions`.

## Session model

MCP calls are independent messages, so a launched browser has to outlive the
`tools/call` that started it. `mcp_uc_browser_launch` returns a `session_id`;
every other tool accepts it and falls back to the most recently launched session
when it is omitted. Single-browser workers stay free of bookkeeping, and
concurrent sessions still work.

```mermaid
flowchart LR
  classDef agent fill:#1e1b4b,stroke:#6366f1,color:#e0e7ff,stroke-width:2px;
  classDef server fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef engine fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef proxy fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  subgraph ARTEX["ARTEX-RAVERSE"]
  W["Worker goroutine<br/>claims a navigation intent"];
  end
  subgraph MCP["uc-mcp server"]
  T["Tool registry<br/>14 typed tools"];
  R["Session registry<br/>browser plus CDP page"];
  D["Telemetry<br/>SQLite tool-call ledger"];
  end
  subgraph UC2["UC-2 crates"]
  B["uc-browser<br/>Chrome kernel and CDP"];
  K["uc-kernel<br/>510-selector corpus"];
  M["uc-math and uc-personas<br/>interaction models"];
  C["uc-captcha<br/>solver switchboard"];
  E["uc-env<br/>profile seeding"];
  P["uc-reporting<br/>stats and CSV"];
  end
  X["ARTEX recording proxy<br/>port 8788"];
  W -->|"JSON-RPC over STDIO or HTTP"| T;
  T --> R;
  T --> D;
  R --> B;
  T --> K;
  T --> M;
  T --> C;
  T --> E;
  T --> P;
  B -->|"proxied HTTPS"| X;
  class W agent;
  class T,R,D server;
  class B,K,M,C,E,P engine;
  class X proxy;
```

## Configuration

Every knob is an environment variable, because ARTEX passes configuration through
the `env` block of its `mcp_servers` row.

| Variable | Default | Purpose |
| :--- | :--- | :--- |
| `UC_SETTINGS_PATH` | unset | UC-2 settings document. |
| `ARTEX_EGRESS_PROXY_URL` | `http://artex-egress-proxy:8788` | Recording proxy every launch egresses through. |
| `UC_MCP_TELEMETRY_DB` | `<data dir>/uc-mcp-telemetry.sqlite` | Tool-call ledger. |
| `UC_MCP_PROFILE_ROOT` | `<data dir>/uc-mcp-profiles` | Isolated Chrome profiles. |
| `UC_MCP_CHROME_BINARY` | discovered | Chrome executable. |
| `UC_MCP_MAX_SESSIONS` | `8` | Concurrent browser ceiling. |
| `UC_MCP_TOOL_TIMEOUT_SECS` | `300` | Per-call deadline. |
| `UC_CAPTCHA_SERVICE` | `capsolver` | Default challenge provider. |
| `UC_CAPTCHA_API_KEY` | unset | Provider API key. |
| `RUST_LOG` | `info` | Log filter; logs go to stderr so STDIO stays clean. |

## Limitations

Stated plainly, because a browser-automation stack that hides these wastes your
time later.

**A Cloudflare managed challenge or Turnstile widget needs residential egress.**
The decision is made from IP reputation, TLS and browser fingerprint, and a
proof-of-work token — there is no puzzle to solve. From a datacenter ASN the
interstitial never clears, in headless or headful mode. `mcp_uc_resolve_challenge`
walks every path and reports what each did rather than claiming a solve:

![Managed challenge detection](docs/assets/challenge.gif)

```json
{"resolved": false,
 "steps": [
   {"path": "in_browser", "detected": "interstitial", "outcome": "failed", "attempts": 5},
   {"path": "extension", "activated": false, "error": "no loaded extension handles recaptcha"},
   {"path": "claude_proxy_bridge", "healthy": false},
   {"path": "provider_api", "service": "capsolver", "error": "no API key"}]}
```

Point the task at a residential or mobile egress and the same challenge clears.
[docs/artex-deployment.md](docs/artex-deployment.md) covers the options, including
running the bundled CONNECT proxy on a line you already have.

**Image-grid CAPTCHAs are covered by extensions, not by the server.** When an
extension loads but produces no token, `skills/captcha-vision-solve/` is an ARTEX
skill that drives the widget with screenshots and coordinate clicks so the
agent's own vision model can classify the tiles.

**Provider solving needs a key.** The `provider` path is inert without
`UC_CAPTCHA_API_KEY`, and ARTEX's runner profile rejects credential-shaped
environment names, so keys have to come through `solver_secrets` per call.

## Deploying into ARTEX

ARTEX runs stdio MCP servers as **per-task containers**, not as child processes
of the worker. The container entrypoint is `artex-mcp-bridge`, which spawns this
server and re-exposes its tools over a task-private socket. The deployment unit
is a container image, not a binary path.

**[docs/artex-deployment.md](docs/artex-deployment.md)** covers it end to end.
The short version:

```sh
# base image, from the ARTEX-RAVERSE checkout
docker build -f Dockerfile.mcp-rea --target runtime -t artex-mcp-runtime:local .

# this repository, with the UC-2 submodule populated
docker build -t artex-mcp-uc:local .
```

```json
{
  "uc": {
    "image": "artex-mcp-uc:local",
    "command": "/usr/local/bin/uc-mcp",
    "args": ["--transport", "stdio"],
    "env": { "RUST_LOG": "info", "UC_MCP_MAX_SESSIONS": "2" },
    "memory_mib": 4096
  }
}
```

Under the name `uc`, the tools reach the agent as `mcp__uc__mcp_uc_browser_launch`
and so on.

Three constraints shape the deployment:

- **The rootfs is read-only.** Profiles and telemetry go to `/workspace`, which
  the image sets through `UC_MCP_PROFILE_ROOT` and `UC_MCP_TELEMETRY_DB`.
- **Capabilities are dropped**, so Chrome's namespace sandbox cannot start.
  Both launch modes pass `--no-sandbox`; `headless_mode: true` also adds
  `--headless=new`, and `headless_mode: false` starts an `Xvfb` display on
  demand (`crates/uc-mcp/src/display.rs`) and reports it as `display`.
- **The runner profile rejects credential-shaped env names** (`*_KEY`,
  `*_TOKEN`, `*_PASSWORD`, `*_SECRET`), so captcha provider keys and BYOK
  credentials cannot be supplied there. The secret-free extension resolvers and
  the in-browser path still work.

### Egress proxy

ARTEX exports the task's scoped proxy as `HTTP_PROXY`/`HTTPS_PROXY` and omits
`ALL_PROXY`, because Chromium prefers `all_proxy` and cannot parse the `socks5h`
scheme it carries. The bridge passes the container environment through, so the
server resolves its egress proxy in this order:

1. `ARTEX_EGRESS_PROXY_URL`, when set explicitly
2. `HTTPS_PROXY`, `https_proxy`, `HTTP_PROXY`, `http_proxy`
3. `http://artex-egress-proxy:8788`, the compose service name

Inside a task container the second step wins, so every launch binds that task's
own proxy and its evidence lands in the right recording proxy.

### Anti-polling configuration

ARTEX classifies `mcp__*` tools automatically, so the overrides below are
optional. They matter when a tool's name alone would mislead the classifier —
`mcp_uc_resolve_challenge` blocks for tens of seconds and must not count as a
polling streak.

```text
ARTEX_ANTIPOLL_READ_TOOLS=mcp__uc__mcp_uc_browser_stealth,mcp__uc__mcp_uc_locate_element,mcp__uc__mcp_uc_list_sessions,mcp__uc__mcp_uc_list_solvers
ARTEX_ANTIPOLL_WAIT_TOOLS=mcp__uc__mcp_uc_resolve_challenge
ARTEX_ANTIPOLL_MUTATE_TOOLS=mcp__uc__mcp_uc_interact_human,mcp__uc__mcp_uc_navigate,mcp__uc__mcp_uc_browser_launch
```

The values must be the **qualified** names. ARTEX matches these lists with
`strings.EqualFold` against the full `mcp__server__tool` string, so the bare
`mcp_uc_resolve_challenge` from the design document never matches.

## Development

```bash
cargo test -p uc-mcp                                 # 46 unit tests
node scripts/mcp-smoke.js target/debug/uc-mcp        # 81 MCP conformance checks
node scripts/mcp-browser-e2e.js target/debug/uc-mcp  # 33 real-browser checks
node scripts/mcp-solver-e2e.js target/debug/uc-mcp   # 16 solver-extension checks
```

`scripts/mcp-smoke.js` spawns the binary, performs the `initialize` handshake,
asserts the `tools/list` schemas against the documented contract, executes real
tools, and checks that caller mistakes surface as `-32602 invalid_params`.

`scripts/mcp-browser-e2e.js` serves a local login page and drives a real headless
Chrome through the tools: launch, stealth (asserting `navigator.webdriver` is
`false`), all three locator tiers, typing with human WPM timing, a Bézier click,
a scroll, the accessibility tree, a PNG screenshot, and teardown. It needs a
Chrome installation and takes about thirty seconds.

`scripts/mcp-solver-e2e.js` downloads the Raptor Turnstile package from the
Chrome Web Store, seeds a profile with it, launches Chrome, asserts the package
loaded over CDP, and drives `mcp_uc_resolve_challenge` down the extension path.
It needs network access to the Chrome Web Store.

### Layout

```
crates/uc-mcp/src/
├── main.rs        CLI, logging, transport selection
├── lib.rs         public surface and the tool-name registry
├── config.rs      environment configuration
├── error.rs       error taxonomy and JSON-RPC mapping
├── session.rs     browser session registry
├── state.rs       shared server state
├── telemetry.rs   SQLite tool-call ledger and export
├── transport.rs   STDIO and Streamable HTTP
├── server.rs      tool registry and handshake metadata
└── tools/         one module per UC-2 subsystem, plus solvers.rs
```

### Notes on the design document

The specification in `uc2-mcp-server-dev-instructions.md` is a design target, not
a description of the current repositories. Four points needed a decision:

1. **`uc-solver` does not exist.** Challenge solving lives in `uc-captcha`
   (provider clients, dispatcher, Claude proxy bridge) and
   `uc-browser::cloudflare` (in-browser solving). Both are wrapped.
2. **`chromiumoxide` and `z3` are not dependencies of UC-2.** The engine drives
   Chrome through raw CDP over `tokio-tungstenite` and verifies interaction
   geometry numerically in `uc-math`. Adding either crate would have created a
   second browser stack, so the existing one is used.
3. **`ARTEX_MCP_SERVERS_JSON` does not exist.** ARTEX stores MCP servers in its
   Postgres `mcp_servers` table, and with the sandbox enabled the runner's
   `mcp-profiles.json` is authoritative for execution — the database row only
   names the server and binds it to an agent. Both are covered in
   [docs/artex-deployment.md](docs/artex-deployment.md).
4. **Tool names are not qualified by ARTEX as `mcp_uc_*`.** ARTEX prefixes
   `mcp__<server>__`, so the anti-polling lists must use the qualified form.

Two gaps are not in the specification at all. Branded Chrome 137+ ignores
`--load-extension`, so the extension resolvers only work through
`Extensions.loadUnpacked`. And the specification assumes a binary path, while
ARTEX runs stdio MCP servers as per-task containers with a read-only rootfs,
dropped capabilities, and a 128 MB home tmpfs — all of which a browser engine has
to be configured around. Both are handled, but a launch-flag-only design would
have shipped broken on the first.

The tool names and input schemas from section 5 of the specification are
implemented verbatim, with `session_id` added as an optional field on every tool
that needs a browser.

## Licence

MIT, matching UC-2.
