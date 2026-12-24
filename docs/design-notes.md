# Notes on the design document

The specification this was built against (an internal design document not
checked into this repository) is a design target, not a description of the
current repositories. Four points needed a decision:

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
   [artex-deployment.md](artex-deployment.md).
4. **Tool names are not qualified by ARTEX as `mcp_uc_*`.** ARTEX prefixes
   `mcp__<server>__`, so the anti-polling lists must use the qualified form.

Two gaps are not in the specification at all. Branded Chrome 137+ ignores
`--load-extension`, so the extension resolvers only work through
`Extensions.loadUnpacked`. And the specification assumes a binary path, while
ARTEX runs stdio MCP servers as per-task containers with a read-only rootfs,
dropped capabilities, and a 128 MB home tmpfs — all of which a browser engine has
to be configured around. Both are handled, but a launch-flag-only design would
have shipped broken on the first.

One addition goes beyond the specification. `mcp_uc_locate_element` was specified
as three tiers (explicit selector, heuristic corpus, DOM tree search), and those
three are unchanged. A fourth tier asks the REA capture extension for its live
selector map, which is what the page contains right now rather than what a static
corpus or a post-hoc DOM snapshot can name. The map is kept warm in the
background by the extension, so the tier is a cache read, and every answer
carries the map's age and staleness instead of pretending to be current. The
extension never fills a field: UC types credentials itself through
`Input.insertText`.

The same extension answers a second question the specification does not ask:
what the page looks like *after* the session is through. `mcp_uc_capture_page_evidence`
can return the page's `innerHTML` and `outerHTML`, its visible text, every form,
its storage key names, and a post-login read, all bounded before they cross the
message channel and digested so two snapshots can be compared without shipping
the HTML twice. It is value-blind by design — cookie and storage *values* are
never read, only names and sizes — because a snapshot lands in an evidence row.
The post-login verdict is a heuristic that lists the signals it fired on, so a
caller can disagree with it instead of trusting it blindly.

The catalogue itself is no longer only what this build compiled in.
`mcp_uc_list_solvers` merges the index published by
`usemanusai/uc-solver-registry` over the built-in records, once per process. The
registry understands three source kinds and only one of them is a store: a store
ID, a hosted package with a pinned SHA-256, or a directory on this machine. That
last distinction is what lets a private capture extension ship without a store
listing, and it is why the merge is best-effort — a registry that cannot be
reached is reported in the answer and the built-in catalogue is used, because a
network failure must not turn a listing call into an error.

The tool names and input schemas from section 5 of the specification are
implemented verbatim, with `session_id` added as an optional field on every tool
that needs a browser.
