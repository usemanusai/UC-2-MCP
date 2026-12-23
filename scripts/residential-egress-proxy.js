#!/usr/bin/env node
// A minimal HTTP CONNECT proxy for running ARTEX egress through a residential
// connection.
//
// Cloudflare scores a datacenter ASN as a bot, so a managed challenge or an
// invisible Turnstile widget never issues a token from a VPS. A residential IP
// clears both. This proxy turns a machine that already has one — a laptop, a
// phone hotspot — into the egress ARTEX points at, without buying a proxy.
//
//   node scripts/residential-egress-proxy.js --port 8899 --token <secret>
//
// Then tunnel it to the VPS from the same machine:
//
//   ssh -N -R 8899:127.0.0.1:8899 art@<vps>
//
// and set the ARTEX egress proxy to http://127.0.0.1:8899 on the VPS (see
// docs/artex-deployment.md, "Residential egress").
//
// No dependencies: it uses node:net and node:http only.

import http from "node:http";
import net from "node:net";
import { timingSafeEqual } from "node:crypto";

const args = process.argv.slice(2);
function flag(name, fallback) {
  const index = args.indexOf(`--${name}`);
  return index >= 0 && args[index + 1] ? args[index + 1] : fallback;
}

const port = Number(flag("port", "8899"));
const host = flag("host", "127.0.0.1");
const token = flag("token", "");

if (!token && !args.includes("--allow-no-auth")) {
  console.error(
    "refusing to start without --token: an unauthenticated proxy on a tunnelled port is an open relay.\n" +
      "Pass --allow-no-auth only when the listener is bound to a private interface (the Docker\n" +
      "bridge gateway, for example) and the proxy is short-lived. Chrome's --proxy-server flag\n" +
      "rejects credentials in the URL, so a proxy bound to a bridge gateway has to run without\n" +
      "them; see docs/artex-deployment.md."
  );
  process.exit(1);
}

const expected = token ? Buffer.from(token) : null;

function authorised(header) {
  if (!expected) return true;
  if (!header) return false;
  const match = /^Basic\s+(.+)$/i.exec(header.trim());
  if (!match) return false;
  const decoded = Buffer.from(match[1], "base64").toString("utf8");
  const supplied = Buffer.from(decoded.slice(decoded.indexOf(":") + 1));
  return supplied.length === expected.length && timingSafeEqual(supplied, expected);
}

const server = http.createServer((request, response) => {
  if (!authorised(request.headers["proxy-authorization"])) {
    response.writeHead(407, { "proxy-authenticate": 'Basic realm="artex-egress"' });
    response.end();
    return;
  }
  let target;
  try {
    target = new URL(request.url);
  } catch {
    response.writeHead(400);
    response.end("absolute URL required");
    return;
  }
  const upstream = http.request(
    {
      host: target.hostname,
      port: target.port || 80,
      method: request.method,
      path: `${target.pathname}${target.search}`,
      headers: { ...request.headers, host: target.host },
    },
    (upstreamResponse) => {
      response.writeHead(upstreamResponse.statusCode || 502, upstreamResponse.headers);
      upstreamResponse.pipe(response);
    }
  );
  upstream.on("error", () => {
    if (!response.headersSent) response.writeHead(502);
    response.end();
  });
  request.pipe(upstream);
});

server.on("connect", (request, clientSocket, head) => {
  if (!authorised(request.headers["proxy-authorization"])) {
    clientSocket.end('HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm="artex-egress"\r\n\r\n');
    return;
  }
  const [hostname, rawPort] = (request.url || "").split(":");
  const upstream = net.connect(Number(rawPort) || 443, hostname, () => {
    clientSocket.write("HTTP/1.1 200 Connection Established\r\n\r\n");
    if (head && head.length) upstream.write(head);
    upstream.pipe(clientSocket);
    clientSocket.pipe(upstream);
  });
  upstream.on("error", () => clientSocket.destroy());
  clientSocket.on("error", () => upstream.destroy());
});

server.listen(port, host, async () => {
  console.log(`residential egress proxy listening on ${host}:${port}`);
  try {
    const response = await fetch("https://ipinfo.io/json");
    const info = await response.json();
    console.log(`this machine's egress: ${info.ip} (${info.org || "unknown ASN"})`);
    if (/hetzner|amazon|google|azure|digitalocean|ovh|linode|vultr/i.test(info.org || "")) {
      console.log("warning: that looks like a datacenter ASN, which Cloudflare scores as a bot");
    }
  } catch {
    console.log("could not read the public IP; the proxy still works");
  }
});
