#!/usr/bin/env node
// Solver-extension verification for the uc-mcp server.
//
// Downloads a real solver package from the Chrome Web Store, seeds a profile
// with it, launches Chrome, loads the package over the `Extensions` CDP domain,
// and drives `mcp_uc_resolve_challenge` down the extension path.
//
// Needs network access to chromewebstore.google.com and a Chrome installation.
// Usage: node scripts/mcp-solver-e2e.js <path-to-uc-mcp>

const { spawn } = require("node:child_process");
const http = require("node:http");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const binary = process.argv[2];
if (!binary) {
  console.error("usage: node scripts/mcp-solver-e2e.js <path-to-uc-mcp>");
  process.exit(2);
}

const server = http.createServer((request, response) => {
  response.writeHead(200, { "content-type": "text/html; charset=utf-8" });
  response.end("<!doctype html><title>no challenge</title><h1>plain page</h1>");
});

const child = spawn(binary, ["--transport", "stdio"], {
  stdio: ["pipe", "pipe", "pipe"],
  env: { ...process.env, RUST_LOG: "warn" },
});

let buffer = "";
const pending = new Map();
let nextId = 1;
let stderr = "";

child.stderr.on("data", (chunk) => {
  stderr += chunk.toString();
});

child.stdout.on("data", (chunk) => {
  buffer += chunk.toString();
  let index;
  while ((index = buffer.indexOf("\n")) >= 0) {
    const line = buffer.slice(0, index).trim();
    buffer = buffer.slice(index + 1);
    if (!line) continue;
    let message;
    try {
      message = JSON.parse(line);
    } catch {
      continue;
    }
    if (message.id !== undefined && pending.has(message.id)) {
      const { resolve } = pending.get(message.id);
      pending.delete(message.id);
      resolve(message);
    }
  }
});

function fail(message) {
  console.error(`FAIL: ${message}`);
  if (stderr.trim()) console.error(`--- server stderr ---\n${stderr}`);
  try {
    child.kill();
  } catch {}
  server.close();
  process.exit(1);
}

function send(method, params, timeoutMs = 180000) {
  const id = nextId++;
  child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id, method, params })}\n`);
  return new Promise((resolve) => {
    pending.set(id, { resolve });
    setTimeout(() => {
      if (pending.has(id)) {
        pending.delete(id);
        fail(`timed out waiting for ${method}`);
      }
    }, timeoutMs);
  });
}

function notify(method, params) {
  child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", method, params })}\n`);
}

function textOf(result) {
  return (result.content || [])
    .filter((block) => block.type === "text")
    .map((block) => block.text)
    .join("");
}

let checks = 0;
function check(name, condition, detail) {
  checks += 1;
  if (!condition) fail(`${name}${detail ? ` (${detail})` : ""}`);
  console.log(`ok  ${name}`);
}

async function call(tool, args) {
  const response = await send("tools/call", { name: tool, arguments: args });
  if (response.error) fail(`${tool} protocol error: ${JSON.stringify(response.error)}`);
  if (response.result.isError) fail(`${tool} tool error: ${textOf(response.result)}`);
  return JSON.parse(textOf(response.result));
}

(async () => {
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const port = server.address().port;

  await send("initialize", {
    protocolVersion: "2025-11-25",
    capabilities: {},
    clientInfo: { name: "uc-mcp-solver-e2e", version: "1.0.0" },
  });
  notify("notifications/initialized", {});

  const root = fs.mkdtempSync(path.join(os.tmpdir(), "uc-mcp-solver-"));
  const profile = path.join(root, "profile");

  const seeded = await call("mcp_uc_seed_session", {
    profile_path: profile,
    solver_slugs: ["raptor-turnstile"],
    download_timeout_secs: 120,
  });
  check("seed_session reports one install", seeded.solver_installs.length === 1);
  const install = seeded.solver_installs[0];
  check("the solver downloaded", install.installed === true, JSON.stringify(install));
  check("the CRX landed on disk", fs.existsSync(install.crx_path), install.crx_path);
  check("the package unpacked", fs.existsSync(install.directory), install.directory);
  check(
    "the unpacked package has a manifest",
    fs.existsSync(path.join(install.directory, "manifest.json"))
  );
  check("the force-on patch was injected", install.force_on === "injected", install.force_on);
  check("the profile was seeded with the extension", seeded.pinned >= 1, String(seeded.pinned));

  const launched = await call("mcp_uc_browser_launch", {
    target_url: `http://127.0.0.1:${port}/`,
    headless_mode: true,
    egress_proxy: "",
    profile_path: profile,
    extension_dirs: [install.directory],
    persona_seed: 99,
    timeout_secs: 90,
  });
  check("launch reports the extension", launched.extensions.length === 1);
  check(
    "Chrome loaded the extension over CDP",
    launched.extensions[0].loaded === true,
    JSON.stringify(launched.extensions[0])
  );
  check(
    "the extension got an id",
    typeof launched.extensions[0].id === "string" && launched.extensions[0].id.length > 0
  );

  const resolved = await call("mcp_uc_resolve_challenge", {
    session_id: launched.session_id,
    challenge_type: "interactive_challenge",
    resolution: "extension",
    extension_timeout_secs: 8,
  });
  check("the extension path ran", resolved.steps[0].path === "extension");
  check("a solver was activated", resolved.steps[0].activated === true, JSON.stringify(resolved.steps[0]));
  check(
    "the activated solver is the Raptor Turnstile extension",
    resolved.steps[0].solver.slug === "raptor-turnstile",
    JSON.stringify(resolved.steps[0].solver)
  );
  check(
    "the solver's autonomous-mode storage was written",
    resolved.steps[0].storage_documents_written >= 1,
    String(resolved.steps[0].storage_documents_written)
  );
  check("the challenge cleared", resolved.resolved === true && resolved.resolved_by === "extension");

  const pinned = await call("mcp_uc_resolve_challenge", {
    session_id: launched.session_id,
    challenge_type: "interactive_challenge",
    resolution: "extension",
    solver_slug: "raptor-recaptcha",
    extension_timeout_secs: 2,
  });
  check(
    "a pinned solver that cannot handle the family is refused",
    pinned.steps[0].activated === false,
    JSON.stringify(pinned.steps[0])
  );

  await call("mcp_uc_browser_close", {});
  console.log(`\n${checks} checks passed`);
  child.kill();
  server.close();
  process.exit(0);
})().catch((error) => fail(error.message));
