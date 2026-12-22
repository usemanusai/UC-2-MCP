# uc-2-mcp

[![CI](https://github.com/usemanusai/UC-2-MCP/actions/workflows/ci.yml/badge.svg)](https://github.com/usemanusai/UC-2-MCP/actions/workflows/ci.yml)

A Model Context Protocol server that exposes the [UC-2](https://github.com/usemanusai/UC-2)
stealth browser engine to [ARTEX-RAVERSE](https://github.com/usemanusai/ARTEX-RAVERSE)
worker agents.

The server is a façade. Every tool delegates to an existing UC-2 crate and adds
only the MCP surface: typed JSON schemas, browser session lifetime, and SQLite
telemetry. No browser logic, selector corpus, or interaction model is
reimplemented here.

## What it exposes

| Tool | UC-2 subsystem | What it does |
| :--- | :--- | :--- |
| `mcp_uc_browser_launch` | `uc-browser` | Starts Chrome with stealth flags, an isolated profile, and the ARTEX egress proxy; attaches a CDP page session. |
| `mcp_uc_browser_stealth` | `uc-browser` | Applies the navigator/WebGL/canvas/audio fingerprint patches to the current document and every later one. |
| `mcp_uc_locate_element` | `uc-kernel`, `uc-browser` | Three-tier resolution: explicit selector, 510-selector heuristic corpus, then DOM tree search. |
| `mcp_uc_extract_accessibility_tree` | `uc-browser` (CDP) | Returns the page's accessibility node graph. |
| `mcp_uc_interact_human` | `uc-browser`, `uc-personas` | Bézier cursor paths, Langevin micro-tremor, Gaussian WPM keystrokes, fBm scrolling. |
| `mcp_uc_resolve_challenge` | `uc-browser`, `uc-captcha` | In-browser solving, the Claude OCR proxy bridge, then provider APIs. |
| `mcp_uc_configure_proxy` | `uc-core`, `uc-browser` | Loads and rotates proxies, validates residential ASN quality, reports the egress binding. |
| `mcp_uc_seed_session` | `uc-env` | Writes Chrome `Preferences`, downloads and installs solver packages, prepares an isolated profile. |
| `mcp_uc_list_solvers` | `uc-env` | Lists the eight solver extensions with their CAPTCHA capabilities, host scopes, and required credentials. |
| `mcp_uc_export_telemetry` | `uc-reporting` | Exports tool-call records and CAPTCHA solver statistics as JSON or CSV. |
| `mcp_uc_navigate` | `uc-browser` | Navigates and waits for `readyState === "complete"`. |
| `mcp_uc_screenshot` | `uc-browser` | Captures a PNG inline or to disk for evidence binding. |
| `mcp_uc_browser_close` | `uc-browser` | Terminates one session or all of them. |
| `mcp_uc_list_sessions` | — | Lists live sessions, ports, profiles, and call counts. |

## The eight solver resolvers

UC-2 ships a curated catalogue of eight Chrome Web Store solver extensions
(`uc_env::solvers::SOLVERS`). `mcp_uc_list_solvers` exposes it, `mcp_uc_seed_session`
downloads and installs packages, and `mcp_uc_resolve_challenge` activates one
through the `Extensions` CDP domain.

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
under `uncovered_kinds`, and the provider API path covers it.

Credentials come from the environment (`UC_AI_PROVIDER`, `UC_AI_API_KEY`,
`UC_AIMS_USERNAME`, ...) or from the `solver_secrets` argument, which overrides
the environment per call.

### Loading extensions on modern Chrome

Branded Chrome 137 and later **ignore `--load-extension`**; the
`--disable-features=DisableLoadExtensionCommandLineSwitch` workaround stopped
working in Chrome 139. The supported path is `Extensions.loadUnpacked` over the
browser-level CDP connection, which needs `--enable-unsafe-extension-debugging`.

`mcp_uc_browser_launch` therefore passes both flags and loads every
`extension_dirs` entry through `Extensions.loadUnpacked` after Chrome is up,
reporting the resulting IDs under `extensions`. `mcp_uc_resolve_challenge` can
also load packages into a running browser through its `solver_dirs` argument.

## Session model

MCP calls are independent messages, so a launched browser has to outlive the
`tools/call` that started it. `mcp_uc_browser_launch` returns a `session_id`;
every other tool accepts it and falls back to the most recently launched session
when it is omitted. That keeps single-browser workers free of bookkeeping while
still supporting concurrent sessions.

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
  T["Tool registry<br/>13 typed tools"];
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

## Build

The UC-2 engine is vendored as a git submodule so the crate graph is
reproducible:

```bash
git clone --recurse-submodules https://github.com/usemanusai/uc-2-mcp.git
cd uc-2-mcp
cargo build --release -p uc-mcp
```

If you cloned without `--recurse-submodules`:

```bash
git submodule update --init --recursive
```

The binary lands at `target/release/uc-mcp`.

## Run

```bash
# STDIO, the way ARTEX launches child-process servers
./target/release/uc-mcp --transport stdio

# Streamable HTTP, for a containerised server
./target/release/uc-mcp --transport http --bind 0.0.0.0 --port 8790
```

`--list-tools` prints the registered tool names and exits, which is handy for
generating ARTEX's anti-polling configuration.

### Configuration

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

## ARTEX integration

ARTEX stores MCP servers in its `mcp_servers` table and qualifies every tool as
`mcp__<server>__<tool>`. Register the server with the name `uc-stealth-engine`:

```sql
INSERT INTO mcp_servers (name, transport, command, args, env, enabled)
VALUES (
  'uc-stealth-engine',
  'stdio',
  '/workspace/UC-2/rust/target/release/uc-mcp',
  '["--transport","stdio"]',
  '{"RUST_LOG":"info","UC_SETTINGS_PATH":"/workspace/UC-2/engine/registry/settings.json"}',
  true
);
```

Under that name the tools appear to the agent as
`mcp__uc-stealth-engine__mcp_uc_browser_launch` and so on.

### Anti-polling configuration

ARTEX classifies `mcp__*` tools automatically, so the overrides below are
optional. They matter when a tool's name alone would mislead the classifier —
`mcp_uc_resolve_challenge` blocks for tens of seconds and must not count as a
polling streak.

```text
ARTEX_ANTIPOLL_READ_TOOLS=mcp__uc-stealth-engine__mcp_uc_browser_stealth,mcp__uc-stealth-engine__mcp_uc_locate_element,mcp__uc-stealth-engine__mcp_uc_list_sessions
ARTEX_ANTIPOLL_WAIT_TOOLS=mcp__uc-stealth-engine__mcp_uc_resolve_challenge
ARTEX_ANTIPOLL_MUTATE_TOOLS=mcp__uc-stealth-engine__mcp_uc_interact_human,mcp__uc-stealth-engine__mcp_uc_navigate,mcp__uc-stealth-engine__mcp_uc_browser_launch
```

The values must be the **qualified** names. ARTEX matches these lists with
`strings.EqualFold` against the full `mcp__server__tool` string, so the bare
`mcp_uc_resolve_challenge` from the design document never matches.

## Verification

```bash
cargo test -p uc-mcp                                 # 42 unit tests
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

## Where this differs from the design document

The specification in `uc2-mcp-server-dev-instructions.md` is a design target, not
a description of the current repositories. Four points needed a decision:

1. **`uc-solver` does not exist.** Challenge solving lives in `uc-captcha`
   (provider clients, dispatcher, Claude proxy bridge) and
   `uc-browser::cloudflare` (in-browser solving). Both are wrapped.
2. **`chromiumoxide` and `z3` are not dependencies of UC-2.** The engine drives
   Chrome through raw CDP over `tokio-tungstenite` and verifies interaction
   geometry numerically in `uc-math`. Adding either crate would have created a
   second browser stack, so the existing one is used.
3. **`ARTEX_MCP_SERVERS_JSON` does not exist.** ARTEX reads MCP servers from its
   Postgres `mcp_servers` table. The SQL above is the real registration path.
4. **Tool names are not qualified by ARTEX as `mcp_uc_*`.** ARTEX prefixes
   `mcp__<server>__`, so the anti-polling lists must use the qualified form.

A fifth gap is not in the specification at all: branded Chrome 137+ ignores
`--load-extension`, so the extension resolvers only work through
`Extensions.loadUnpacked`. That is wired in, but it is the kind of thing a
launch-flag-only design would have shipped broken.

The tool names and input schemas from section 5 of the specification are
implemented verbatim, with `session_id` added as an optional field on every tool
that needs a browser.

## Layout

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

## Licence

MIT, matching UC-2.
