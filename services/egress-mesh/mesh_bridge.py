#!/usr/bin/env python3
"""Turn a scraped proxy pool into egress uc-mcp can actually use.

The mesh engine on the Hetzner box (`/opt/android-proxy-mesh/mesh_engine.py`)
scrapes ~125k free proxies and reports 75 "working". Two defects make that
number useless for this project:

1. **Liveness is not usability.** A proxy that answers one small HTTP request in
   2.5 s cannot carry a browser session. Measured against the live pool, every
   candidate that the mesh called working failed a real page load with
   `ERR_CONNECTION_RESET`, `ERR_PROXY_CONNECTION_FAILED`, `ERR_TUNNEL_CONNECTION_FAILED`
   or a 30 s timeout.
2. **The residential classifier is a keyword blocklist.** It misses hosting
   providers whose ASN name carries none of its keywords — `Aeza Group LLC`,
   `Servers Tech Fzco`, `Datacamp Limited`, `Itglobal.com` all came back
   `is_residential: true`.

This service fixes both and answers the only question that matters for a
Cloudflare-gated target: *does this egress clear the challenge?* It probes with
a real browser through the uc-mcp container, because no HTTP-level check can
answer it — Cloudflare's decision is a browser fingerprint plus an IP score.

    python3 services/egress-mesh/mesh_bridge.py --mesh-url http://127.0.0.1:8880

Then feed the survivors to the server:

    curl -s http://127.0.0.1:8891/api/egress/configure-proxy-args

Stdlib only, so it runs on the host with no install step.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import socket
import subprocess
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any
from urllib.parse import urlparse
from urllib.request import ProxyHandler, Request, build_opener, urlopen

# Hosting and cloud ASN names. Broader than the mesh's list: every entry here
# was observed misclassified as residential in the live pool.
HOSTING_KEYWORDS = (
    "hetzner", "ovh", "amazon", "aws", "digitalocean", "cloudflare", "google",
    "microsoft", "azure", "linode", "vultr", "choopa", "oracle", "alibaba",
    "tencent", "leaseweb", "contabo", "fastly", "akamai", "cogent", "selectel",
    "scaleway", "m247", "datacenter", "data center", "hosting", "dedicated server",
    "cloud service", "vps", "server farm", "performive", "hostpapa", "yottasrc",
    "colocation", "aeza", "servers tech", "datacamp", "itglobal", "vdsina",
    "serverius", "gcore", "psychz", "quadranet", "hivelocity", "cogentco",
    "tzulo", "zenlayer", "hostwinds", "kamatera", "ionos", "netcup", "serverhunter",
    "franTech", "buyvm", "frantech", "hostinger", "godaddy", "namecheap",
)

# A proxy has to survive this many real page loads before it is worth a browser.
MIN_PAGE_LOADS = 1

# Consecutive failures after which a proxy is dropped from the cleared set.
MAX_FAILURES = 3


@dataclass
class Candidate:
    """One proxy under consideration."""

    addr: str
    proto: str
    country: str = "??"
    asn_org: str = ""
    mesh_success: int = 0
    mesh_fail: int = 0
    hosting: bool = False
    page_loads: int = 0
    clears_cloudflare: bool = False
    last_error: str = ""
    failures: int = 0
    checked_at: float = 0.0

    @property
    def url(self) -> str:
        return f"{self.proto}://{self.addr}"

    def to_dict(self) -> dict[str, Any]:
        return {
            "url": self.url,
            "addr": self.addr,
            "proto": self.proto,
            "country": self.country,
            "asn_org": self.asn_org,
            "hosting": self.hosting,
            "page_loads": self.page_loads,
            "clears_cloudflare": self.clears_cloudflare,
            "failures": self.failures,
            "last_error": self.last_error,
            "checked_at": self.checked_at,
        }


@dataclass
class State:
    """Everything the HTTP surface reports."""

    candidates: dict[str, Candidate] = field(default_factory=dict)
    last_sweep: float = 0.0
    last_sweep_note: str = "never run"
    lock: threading.Lock = field(default_factory=threading.Lock)


def is_hosting(asn_org: str) -> bool:
    """True when the ASN name names a hosting or cloud provider."""
    lowered = asn_org.lower()
    return any(keyword in lowered for keyword in HOSTING_KEYWORDS)


def is_unknown_asn(asn_org: str) -> bool:
    """True when the ASN lookup returned nothing.

    An empty org means the GeoLite database has no record, which in practice is
    a freshly allocated range — often a hosting reseller. The keyword filter
    cannot judge it, so the browser probe has to.
    """
    return not asn_org.strip()


def fetch_json(url: str, timeout: float = 20.0) -> Any:
    """GET a JSON document."""
    request = Request(url, headers={"user-agent": "uc-mcp-egress-mesh/1.0"})
    with urlopen(request, timeout=timeout) as response:
        return json.loads(response.read().decode("utf-8"))


def pull_from_mesh(mesh_url: str, limit: int) -> list[Candidate]:
    """Read the mesh's verified pool and re-classify it."""
    payload = fetch_json(f"{mesh_url.rstrip('/')}/api/pool/top?limit={limit}")
    candidates: list[Candidate] = []
    for entry in payload if isinstance(payload, list) else []:
        addr = f"{entry.get('ip')}:{entry.get('port')}"
        proto = str(entry.get("proto") or "http").lower()
        if proto not in ("http", "https", "socks5", "socks4"):
            continue
        asn_org = str(entry.get("asn_org") or "")
        candidates.append(
            Candidate(
                addr=addr,
                proto=proto,
                country=str(entry.get("country") or "??"),
                asn_org=asn_org,
                mesh_success=int(entry.get("success_count") or 0),
                mesh_fail=int(entry.get("fail_count") or 0),
                hosting=is_hosting(asn_org),
            )
        )
    return candidates


def probe_page_load(candidate: Candidate, target: str, timeout: float) -> bool:
    """Fetch `target` through the proxy and require a complete HTML body.

    This is the check the mesh is missing: a proxy has to carry a real document,
    not just answer a HEAD. SOCKS proxies get a handshake plus a CONNECT to the
    target's TLS port, because urllib has no SOCKS support and this service
    deliberately has no dependencies.
    """
    if candidate.proto.startswith("socks"):
        return probe_socks_reach(candidate, target, timeout)
    try:
        proxy_handler = ProxyHandler({"http": candidate.url, "https": candidate.url})
        opener = build_opener(proxy_handler)
        request = Request(target, headers={"user-agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64)"})
        with opener.open(request, timeout=timeout) as response:
            body = response.read(4096)
        if len(body) < 200:
            candidate.last_error = f"short body ({len(body)} bytes)"
            return False
        candidate.page_loads += 1
        candidate.last_error = ""
        return True
    except Exception as error:  # noqa: BLE001 - any failure means "not usable"
        candidate.last_error = f"{type(error).__name__}: {error}"[:200]
        return False


def probe_socks_reach(candidate: Candidate, target: str, timeout: float) -> bool:
    """Complete a SOCKS5 handshake and CONNECT to the target's TLS port.

    A proxy that cannot carry a CONNECT to the target's own host cannot carry a
    browser session against it, which is the only thing this pool is for.
    """
    parsed = urlparse(target)
    host = parsed.hostname or ""
    port = parsed.port or (443 if parsed.scheme == "https" else 80)
    proxy_host, _, proxy_port = candidate.addr.partition(":")
    try:
        with socket.create_connection((proxy_host, int(proxy_port)), timeout=timeout) as connection:
            connection.settimeout(timeout)
            connection.sendall(b"\x05\x01\x00")
            greeting = connection.recv(2)
            if len(greeting) < 2 or greeting[0] != 5 or greeting[1] != 0:
                candidate.last_error = "socks5: no acceptable auth method"
                return False
            encoded = host.encode("idna")
            request = b"\x05\x01\x00\x03" + bytes([len(encoded)]) + encoded + port.to_bytes(2, "big")
            connection.sendall(request)
            reply = connection.recv(10)
            if len(reply) < 2 or reply[1] != 0:
                candidate.last_error = f"socks5: CONNECT refused (code {reply[1] if len(reply) > 1 else '?'})"
                return False
            candidate.page_loads += 1
            candidate.last_error = ""
            return True
    except Exception as error:  # noqa: BLE001 - any failure means "not usable"
        candidate.last_error = f"{type(error).__name__}: {error}"[:200]
        return False


def probe_cloudflare(candidate: Candidate, probe_script: str, target: str) -> bool:
    """Ask the browser probe whether this egress clears Cloudflare."""
    candidate.clears_cloudflare = False
    if not probe_script or not os.path.isfile(probe_script):
        candidate.last_error = "probe script is missing"
        return False
    try:
        completed = subprocess.run(
            ["node", probe_script],
            env={**os.environ, "CANDIDATES": json.dumps([candidate.url]), "PROBE_TARGET": target},
            capture_output=True,
            text=True,
            timeout=420,
        )
    except Exception as error:  # noqa: BLE001
        candidate.last_error = f"probe failed: {error}"[:200]
        return False
    match = re.search(r"^CLEARED=(\[.*\])$", completed.stdout, re.MULTILINE)
    if not match:
        candidate.last_error = "probe produced no verdict"
        return False
    try:
        cleared = json.loads(match.group(1))
    except json.JSONDecodeError:
        candidate.last_error = "probe verdict was not valid JSON"
        return False
    candidate.clears_cloudflare = candidate.url in cleared
    candidate.last_error = "" if candidate.clears_cloudflare else "Cloudflare did not clear"
    return candidate.clears_cloudflare


def sweep(state: State, args: argparse.Namespace) -> None:
    """Refresh the pool: pull, filter, probe, record."""
    note = []
    try:
        candidates = pull_from_mesh(args.mesh_url, args.limit)
    except Exception as error:  # noqa: BLE001
        with state.lock:
            state.last_sweep = time.time()
            state.last_sweep_note = f"mesh unreachable: {error}"[:200]
        return

    note.append(f"pulled {len(candidates)}")
    kept = [c for c in candidates if not c.hosting]
    note.append(f"dropped {len(candidates) - len(kept)} hosting ASNs")
    unknown = sum(1 for c in kept if is_unknown_asn(c.asn_org))
    if unknown:
        note.append(f"{unknown} with no ASN record left to the browser probe")

    # A proxy the mesh itself could barely use is not worth a browser launch.
    usable = [
        c
        for c in kept
        if c.mesh_fail == 0 or c.mesh_success / max(1, c.mesh_success + c.mesh_fail) >= args.min_success_ratio
    ]
    note.append(f"dropped {len(kept) - len(usable)} below the success ratio")

    with ThreadPoolExecutor(max_workers=args.workers) as pool:
        list(pool.map(lambda c: probe_page_load(c, args.page_target, args.timeout), usable))

    loaded = [c for c in usable if c.page_loads >= MIN_PAGE_LOADS]
    note.append(f"{len(loaded)} carry a page load")

    # The browser probe is the expensive step (a container launch per candidate),
    # so it runs in parallel and only on the survivors.
    if loaded:
        with ThreadPoolExecutor(max_workers=args.probe_workers) as pool:
            list(
                pool.map(
                    lambda c: probe_cloudflare(c, args.probe_script, args.challenge_target),
                    loaded,
                )
            )
        for candidate in loaded:
            candidate.checked_at = time.time()
    cleared = [c for c in loaded if c.clears_cloudflare]
    note.append(f"{len(cleared)} clear Cloudflare")

    with state.lock:
        for candidate in usable:
            state.candidates[candidate.addr] = candidate
        state.last_sweep = time.time()
        state.last_sweep_note = "; ".join(note)


def cleared_candidates(state: State) -> list[Candidate]:
    """Candidates that clear Cloudflare, best first."""
    with state.lock:
        pool = [c for c in state.candidates.values() if c.clears_cloudflare and c.failures < MAX_FAILURES]
    return sorted(pool, key=lambda c: (c.failures, -c.page_loads))


class Handler(BaseHTTPRequestHandler):
    """The HTTP surface uc-mcp and an operator read."""

    state: State
    args: argparse.Namespace

    def log_message(self, *_: Any) -> None:  # noqa: D401 - silence access logs
        return

    def _send(self, status: int, payload: Any) -> None:
        body = json.dumps(payload, indent=2).encode("utf-8")
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self) -> None:  # noqa: N802 - BaseHTTPRequestHandler contract
        path = urlparse(self.path).path
        if path == "/health":
            self._send(200, {
                "status": "healthy",
                "service": "uc-mcp-egress-mesh",
                "candidates": len(self.state.candidates),
                "cleared": len(cleared_candidates(self.state)),
                "last_sweep": self.state.last_sweep,
                "last_sweep_note": self.state.last_sweep_note,
            })
            return
        if path == "/api/egress/cleared":
            self._send(200, [c.to_dict() for c in cleared_candidates(self.state)])
            return
        if path == "/api/egress/configure-proxy-args":
            cleared = cleared_candidates(self.state)
            self._send(200, {
                "proxies": [c.url for c in cleared],
                "mode": "rotating",
                "validate_asn": True,
                "note": (
                    "pass this to mcp_uc_configure_proxy; an empty list means no egress in the "
                    "pool clears Cloudflare, which is the expected result for scraped free proxies"
                ),
            })
            return
        if path == "/api/egress/all":
            with self.state.lock:
                pool = [c.to_dict() for c in self.state.candidates.values()]
            self._send(200, pool)
            return
        self._send(404, {"error": "not found"})

    def do_POST(self) -> None:  # noqa: N802 - BaseHTTPRequestHandler contract
        if urlparse(self.path).path == "/api/egress/sweep":
            threading.Thread(target=sweep, args=(self.state, self.args), daemon=True).start()
            self._send(202, {"status": "sweeping"})
            return
        self._send(404, {"error": "not found"})


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mesh-url", default="http://127.0.0.1:8880")
    parser.add_argument("--port", type=int, default=8891)
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--limit", type=int, default=60, help="pool entries to pull per sweep")
    parser.add_argument("--workers", type=int, default=8)
    parser.add_argument("--probe-workers", type=int, default=3, help="parallel browser probes")
    parser.add_argument("--timeout", type=float, default=20.0)
    parser.add_argument("--min-success-ratio", type=float, default=0.5)
    parser.add_argument("--page-target", default="https://uc-test.zero-api.dev/static")
    parser.add_argument("--challenge-target", default="https://uc-test.zero-api.dev/turnstile-invisible")
    parser.add_argument(
        "--probe-script",
        default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "probe_clearance.mjs"),
        help="browser probe that answers whether an egress clears Cloudflare",
    )
    parser.add_argument("--sweep-interval", type=int, default=1800, help="seconds between sweeps; 0 disables")
    args = parser.parse_args()

    state = State()
    Handler.state = state
    Handler.args = args

    if args.sweep_interval > 0:
        def loop() -> None:
            while True:
                sweep(state, args)
                time.sleep(args.sweep_interval)

        threading.Thread(target=loop, daemon=True).start()

    server = ThreadingHTTPServer((args.host, args.port), Handler)
    print(f"uc-mcp egress mesh bridge on http://{args.host}:{args.port}", flush=True)
    print(f"  mesh: {args.mesh_url}", flush=True)
    print(f"  probe: {args.probe_script}", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        return 0
    return 0


if __name__ == "__main__":
    sys.exit(main())
