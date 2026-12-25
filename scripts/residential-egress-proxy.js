#!/usr/bin/env node
// A minimal HTTP CONNECT proxy for running ARTEX egress through a residential
// connection.
//
// Cloudflare scores a datacenter ASN as a bot, so a managed challenge or an
// invisible Turnstile widget never issues a token from a VPS. A residential IP
// clears both. This proxy turns a machine that already has one — a laptop, a
// phone hotspot, or a purchased residential proxy — into the egress ARTEX
// points at.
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
// To chain through a purchased residential proxy that needs credentials, pass
// the upstream line. Chrome's --proxy-server rejects credentials in the URL, so
// this listener stays unauthenticated on a private interface and authenticates
// to the upstream itself:
//
//   node scripts/residential-egress-proxy.js --port 8899 --host 172.17.0.1 \
//     --allow-no-auth --upstream 'http://user:pass@host:8080'
//
// No dependencies: it uses node:net and node:http only.

import http from "node:http";
import https from "node:https";
import net from "node:net";
import tls from "node:tls";
import { readFileSync } from "node:fs";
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

function parseUpstream(raw) {
  if (!raw) return null;
  const value = raw.trim();
  const withScheme = /^[a-z][a-z0-9+.-]*:\/\//i.test(value) ? value : `http://${value}`;
  let url;
  try {
    url = new URL(withScheme);
  } catch {
    console.error(`invalid --upstream value: ${value}`);
    process.exit(1);
  }
  if (!url.hostname) {
    console.error(`invalid --upstream value: ${value}`);
    process.exit(1);
  }
  const username = decodeURIComponent(url.username || "");
  const password = decodeURIComponent(url.password || "");
  const auth =
    username || password
      ? `Basic ${Buffer.from(`${username}:${password}`).toString("base64")}`
      : null;
  return {
    host: url.hostname.replace(/^\[|\]$/g, ""),
    port: Number(url.port) || 8080,
    auth,
  };
}

const upstreamFile = flag("upstream-file", "");
const rawUpstream =
  flag("upstream", "") ||
  (upstreamFile ? readFileSync(upstreamFile, "utf8") : "") ||
  process.env.EGRESS_UPSTREAM ||
  "";
const upstreamProxy = parseUpstream(rawUpstream);

function fetchThroughUpstream(url) {
  return new Promise((resolve, reject) => {
    const target = new URL(url);
    const targetPort = Number(target.port) || 443;
    const targetHost = target.hostname.replace(/^\[|\]$/g, "");
    const connect = http.request({
      host: upstreamProxy.host,
      port: upstreamProxy.port,
      method: "CONNECT",
      path: `${target.hostname}:${targetPort}`,
      headers: {
        Host: `${target.hostname}:${targetPort}`,
        ...(upstreamProxy.auth ? { "Proxy-Authorization": upstreamProxy.auth } : {}),
      },
    });
    connect.on("connect", (response, socket) => {
      if (response.statusCode !== 200) {
        socket.destroy();
        reject(new Error(`upstream CONNECT returned ${response.statusCode}`));
        return;
      }
      const tlsSocket = tls.connect(
        { socket, servername: net.isIP(targetHost) ? undefined : targetHost },
        () => {
          const request = https.request(
            {
              host: targetHost,
              port: targetPort,
              path: `${target.pathname}${target.search}`,
              method: "GET",
              headers: {
                Host: target.host,
                "User-Agent": "uc-mcp-egress-proxy",
                Accept: "application/json",
              },
              agent: false,
              createConnection: () => tlsSocket,
            },
            (response) => {
              let body = "";
              response.setEncoding("utf8");
              response.on("data", (chunk) => {
                body += chunk;
              });
              response.on("end", () => {
                try {
                  resolve(JSON.parse(body));
                } catch (error) {
                  reject(error);
                }
              });
            }
          );
          request.on("error", reject);
          request.end();
        }
      );
      tlsSocket.on("error", reject);
    });
    connect.on("error", reject);
    connect.end();
  });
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
  const headers = { ...request.headers, host: target.host };
  delete headers["proxy-authorization"];
  const options = upstreamProxy
    ? {
        host: upstreamProxy.host,
        port: upstreamProxy.port,
        method: request.method,
        path: request.url,
        headers: upstreamProxy.auth
          ? { ...headers, "proxy-authorization": upstreamProxy.auth }
          : headers,
      }
    : {
        host: target.hostname,
        port: target.port || 80,
        method: request.method,
        path: `${target.pathname}${target.search}`,
        headers,
      };
  const upstream = http.request(options, (upstreamResponse) => {
    response.writeHead(upstreamResponse.statusCode || 502, upstreamResponse.headers);
    upstreamResponse.pipe(response);
  });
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
  const targetPort = Number(rawPort) || 443;

  if (!upstreamProxy) {
    const upstream = net.connect(targetPort, hostname, () => {
      clientSocket.write("HTTP/1.1 200 Connection Established\r\n\r\n");
      if (head && head.length) upstream.write(head);
      upstream.pipe(clientSocket);
      clientSocket.pipe(upstream);
    });
    upstream.on("error", () => clientSocket.destroy());
    clientSocket.on("error", () => upstream.destroy());
    return;
  }

  const upstream = net.connect(upstreamProxy.port, upstreamProxy.host, () => {
    const lines = [
      `CONNECT ${hostname}:${targetPort} HTTP/1.1`,
      `Host: ${hostname}:${targetPort}`,
    ];
    if (upstreamProxy.auth) lines.push(`Proxy-Authorization: ${upstreamProxy.auth}`);
    upstream.write(`${lines.join("\r\n")}\r\n\r\n`);
  });

  let buffered = Buffer.alloc(0);
  let established = false;

  const onData = (chunk) => {
    if (established) return;
    buffered = Buffer.concat([buffered, chunk]);
    const end = buffered.indexOf("\r\n\r\n");
    if (end < 0) {
      if (buffered.length > 16384) upstream.destroy();
      return;
    }
    const statusLine = buffered.subarray(0, buffered.indexOf("\r\n")).toString("latin1");
    const status = Number((/^HTTP\/\d(?:\.\d)?\s+(\d{3})/.exec(statusLine) || [])[1]);
    if (status !== 200) {
      clientSocket.end(`HTTP/1.1 ${status || 502} Upstream refused\r\n\r\n`);
      upstream.destroy();
      return;
    }
    established = true;
    upstream.off("data", onData);
    clientSocket.write("HTTP/1.1 200 Connection Established\r\n\r\n");
    const rest = buffered.subarray(end + 4);
    if (rest.length) clientSocket.write(rest);
    if (head && head.length) upstream.write(head);
    upstream.pipe(clientSocket);
    clientSocket.pipe(upstream);
  };

  upstream.on("data", onData);
  upstream.on("error", () => clientSocket.destroy());
  upstream.on("close", () => {
    if (!established) clientSocket.destroy();
  });
  clientSocket.on("error", () => upstream.destroy());
});

server.listen(port, host, async () => {
  console.log(`residential egress proxy listening on ${host}:${port}`);
  if (upstreamProxy) {
    console.log(`upstream: ${upstreamProxy.host}:${upstreamProxy.port}${upstreamProxy.auth ? " (authenticated)" : ""}`);
  }
  try {
    const info = upstreamProxy
      ? await fetchThroughUpstream("https://ipinfo.io/json")
      : await (await fetch("https://ipinfo.io/json")).json();
    const label = upstreamProxy ? "upstream egress" : "this machine's egress";
    console.log(`${label}: ${info.ip} (${info.org || "unknown ASN"})`);
    if (/hetzner|amazon|google|azure|digitalocean|ovh|linode|vultr/i.test(info.org || "")) {
      console.log("warning: that looks like a datacenter ASN, which Cloudflare scores as a bot");
    }
  } catch {
    console.log("could not read the public IP; the proxy still works");
  }
});
