# Egress mesh bridge

Turns a scraped proxy pool into egress `uc-mcp` can use, and answers the only
question that matters for a Cloudflare-gated target: *does this egress clear the
challenge?*

This is an adaptation of the mesh engine already running on the Hetzner box
(`/opt/android-proxy-mesh/mesh_engine.py`). It keeps the scrape → test →
classify → serve shape and drops the Android fleet multiplexer, which leases
from the same pool rather than from real devices. Two defects in the original
made its numbers unusable here, and both are fixed.

## What was wrong

**Liveness is not usability.** The mesh reports 75 of 125,492 proxies "working"
on a single small HTTP request. Measured against the live pool, every candidate
it called working failed a real page load:

| Candidate | Mesh verdict | Real page load |
| :--- | :--- | :--- |
| `socks5://148.230.249.245:1080` | working, residential, MX | `ERR_CONNECTION_RESET` |
| `socks5://121.169.46.116:1090` | working, residential, KR | `ERR_PROXY_CONNECTION_FAILED` |
| `socks5://223.25.110.121:1080` | working, residential, ID | timed out after 30 s |
| `socks5://95.215.234.228:1080` | working, residential, PL | timed out after 30 s |
| `socks5://176.32.1.8:1080` | working, residential, UA | `readyState` never reached `complete` |
| `http://185.195.254.72:5432` | working, 539 successes | `ERR_TUNNEL_CONNECTION_FAILED` |

**The residential classifier is a keyword blocklist.** It misses hosting
providers whose ASN name carries none of its keywords. `Aeza Group LLC`,
`Servers Tech Fzco`, `Datacamp Limited` and `Itglobal.com` all came back
`is_residential: true`, and the fleet channels built from them behave exactly
like the VPS itself: the page loads, the widget renders, and no token is ever
issued.

## What it does

1. Pulls the mesh's verified pool (`/api/pool/top`).
2. Drops hosting ASNs against a broader list than the mesh's.
3. Drops proxies whose own success ratio is too low to be worth a browser.
4. Requires a real page load through the proxy, not a HEAD.
5. Probes Cloudflare clearance with a browser through the uc-mcp container.
6. Serves the survivors in the shape `mcp_uc_configure_proxy` accepts.

## Running it

```sh
python3 services/egress-mesh/mesh_bridge.py --mesh-url http://127.0.0.1:8880
```

Stdlib only, so there is no install step. It sweeps on start and every
`--sweep-interval` seconds (default 1800; `0` disables).

| Endpoint | Returns |
| :--- | :--- |
| `GET /health` | candidate and cleared counts, last sweep note |
| `GET /api/egress/cleared` | egresses that clear Cloudflare, best first |
| `GET /api/egress/configure-proxy-args` | ready to pass to `mcp_uc_configure_proxy` |
| `GET /api/egress/all` | every candidate with its verdict and last error |
| `POST /api/egress/sweep` | start a sweep now |

```sh
curl -s http://127.0.0.1:8891/api/egress/configure-proxy-args
```

```json
{ "proxies": [], "mode": "rotating", "validate_asn": true, "note": "..." }
```

## The expected result

An empty `proxies` list. Scraped free proxies do not clear Cloudflare, and the
service says so rather than pretending otherwise — that is the point of the
browser probe. The pipeline exists so that when a source that *does* work is
added (a residential line, a phone hotspot, a paid trial), it is picked up
without changing anything.

For a working egress today, see `docs/artex-deployment.md`, "Residential egress
without buying a proxy": `scripts/residential-egress-proxy.js` on a machine with
a residential connection, tunnelled to the VPS.

## Probing one egress by hand

```sh
CANDIDATES='["socks5://1.2.3.4:1080"]' node services/egress-mesh/probe_clearance.mjs
```

It needs the `artex-mcp-uc:local` image and a task workspace the container can
write to (`PROBE_WORKSPACE`, default `/opt/artex/data/tasks/3`). The probe runs
headful by default because Cloudflare's managed challenge clears for a headful
browser; set `PROBE_HEADLESS=1` to force headless for a quick diagnostic.
