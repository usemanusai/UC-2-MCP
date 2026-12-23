# Notes on the design document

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

The tool names and input schemas from section 5 of the specification are
implemented verbatim, with `session_id` added as an optional field on every tool
that needs a browser.
