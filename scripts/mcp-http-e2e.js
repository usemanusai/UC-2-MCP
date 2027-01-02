#!/usr/bin/env node
// End-to-end check for the Streamable HTTP transport and the CLI flags.
//
// Usage: node scripts/mcp-http-e2e.js <path-to-uc-mcp>

const { spawn, spawnSync } = require("node:child_process");
const fs = require("node:fs");
const net = require("node:net");
const os = require("node:os");
const path = require("node:path");

const binary = process.argv[2];
if (!binary) {
  console.error("usage: node scripts/mcp-http-e2e.js <path-to-uc-mcp>");
  process.exit(2);
}

let checks = 0;
function check(name, condition, detail) {
  if (condition) {
    checks += 1;
    console.log(`ok  ${name}`);
  } else {
    console.error(`FAIL ${name}${detail ? ` — ${detail}` : ""}`);
    process.exit(1);
  }
}

function freePort() {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const port = server.address().port;
      server.close(() => resolve(port));
    });
  });
}

function parseSse(text) {
  for (const line of text.split(/\r?\n/)) {
    if (!line.startsWith("data: ")) continue;
    const payload = line.slice(6).trim();
    if (!payload) continue;
    try {
      const message = JSON.parse(payload);
      if (message && message.jsonrpc === "2.0") return message;
    } catch {
      // ignore non-JSON keepalives
    }
  }
  return null;
}

async function waitForPort(port, timeoutMs = 15000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      await fetch(`http://127.0.0.1:${port}/mcp`, { method: "GET" });
      return true;
    } catch {
      await new Promise((resolve) => setTimeout(resolve, 150));
    }
  }
  return false;
}

(async () => {
  const listTools = spawnSync(binary, ["--list-tools"], { encoding: "utf8" });
  const names = listTools.stdout.trim().split(/\r?\n/).filter(Boolean);
  check("--list-tools exits cleanly", listTools.status === 0, listTools.stderr);
  check("--list-tools prints seventeen tools", names.length === 17, String(names.length));
  check("--list-tools includes browser_launch", names.includes("mcp_uc_browser_launch"));
  check("--list-tools includes capture_network", names.includes("mcp_uc_capture_network"));
  check(
    "--list-tools includes the extension forge",
    names.includes("mcp_uc_autonomous_captcha_extension_forge")
  );

  const version = spawnSync(binary, ["--version"], { encoding: "utf8" });
  check("--version exits cleanly", version.status === 0, version.stderr);
  check("--version prints a version", /\d+\.\d+\.\d+/.test(version.stdout), version.stdout);

  const settingsDir = fs.mkdtempSync(path.join(os.tmpdir(), "uc-mcp-http-"));
  const settingsPath = path.join(settingsDir, "settings.json");
  fs.writeFileSync(settingsPath, JSON.stringify({ openrouter_keys: "" }));

  const port = await freePort();
  const child = spawn(
    binary,
    [
      "--transport",
      "http",
      "--bind",
      "127.0.0.1",
      "--port",
      String(port),
      "--settings",
      settingsPath,
    ],
    { stdio: ["ignore", "pipe", "pipe"], env: { ...process.env, RUST_LOG: "warn" } }
  );
  let stderr = "";
  child.stderr.on("data", (chunk) => {
    stderr += chunk.toString();
  });

  try {
    check("the HTTP server starts", await waitForPort(port), stderr);
    const url = `http://127.0.0.1:${port}/mcp`;
    const headers = {
      "content-type": "application/json",
      accept: "application/json, text/event-stream",
    };

    const initResponse = await fetch(url, {
      method: "POST",
      headers,
      body: JSON.stringify({
        jsonrpc: "2.0",
        id: 1,
        method: "initialize",
        params: {
          protocolVersion: "2025-11-25",
          capabilities: {},
          clientInfo: { name: "uc-mcp-http-e2e", version: "1.0.0" },
        },
      }),
    });
    const sessionId = initResponse.headers.get("mcp-session-id");
    const init = parseSse(await initResponse.text());
    check("initialize returns a result", init && init.result, JSON.stringify(init));
    check(
      "initialize identifies the server",
      init.result.serverInfo.name === "uc-mcp-server" &&
        /\d+\.\d+\.\d+/.test(init.result.serverInfo.version),
      JSON.stringify(init.result.serverInfo)
    );
    check("initialize returns a session id", Boolean(sessionId), String(sessionId));

    const sessionHeaders = { ...headers, "mcp-session-id": sessionId };
    await fetch(url, {
      method: "POST",
      headers: sessionHeaders,
      body: JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }),
    });

    const listResponse = await fetch(url, {
      method: "POST",
      headers: sessionHeaders,
      body: JSON.stringify({ jsonrpc: "2.0", id: 2, method: "tools/list" }),
    });
    const listed = parseSse(await listResponse.text());
    check(
      "tools/list returns seventeen tools over HTTP",
      listed && listed.result && listed.result.tools.length === 17,
      JSON.stringify(listed && listed.result && listed.result.tools && listed.result.tools.length)
    );

    const callResponse = await fetch(url, {
      method: "POST",
      headers: sessionHeaders,
      body: JSON.stringify({
        jsonrpc: "2.0",
        id: 3,
        method: "tools/call",
        params: { name: "mcp_uc_list_sessions", arguments: { include_config: true } },
      }),
    });
    const called = parseSse(await callResponse.text());
    check(
      "tools/call works over HTTP",
      called && called.result && called.result.isError !== true,
      JSON.stringify(called)
    );
    const listedSessions = JSON.parse(called.result.content[0].text);
    check(
      "--settings reaches the server configuration",
      listedSessions.config && listedSessions.config.settings_path === settingsPath,
      JSON.stringify(listedSessions.config)
    );
  } finally {
    if (child.exitCode === null) {
      child.kill();
      await new Promise((resolve) => child.once("exit", resolve));
    }
    fs.rmSync(settingsDir, { recursive: true, force: true });
  }

  console.log(`\n${checks} checks passed`);
})().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
