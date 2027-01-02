#!/usr/bin/env node
// Solver-extension verification for the uc-mcp server.
//
// Downloads real solver packages from the Chrome Web Store, seeds a profile
// with them, launches Chrome, loads the packages over the `Extensions` CDP
// domain, configures each one in its own popup context, and drives
// `mcp_uc_resolve_challenge` down the extension path for the families the
// catalogue covers.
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
    solver_slugs: ["raptor-recaptcha", "nonecap-hcaptcha", "raptor-turnstile", "captcha-helper"],
    download_timeout_secs: 180,
  });
  check("seed_session reports four installs", seeded.solver_installs.length === 4);
  // Solvers whose record carries a storage document get the force-on block;
  // one that keeps no settings (NoneCap hCaptcha) is skipped on purpose.
  const forced = new Set(["raptor-recaptcha", "raptor-turnstile", "captcha-helper"]);
  for (const install of seeded.solver_installs) {
    check(`the ${install.slug} solver downloaded`, install.installed === true, JSON.stringify(install));
    check(`the ${install.slug} CRX landed on disk`, fs.existsSync(install.crx_path), install.crx_path);
    check(`the ${install.slug} package unpacked`, fs.existsSync(install.directory), install.directory);
    check(
      `the ${install.slug} package has a manifest`,
      fs.existsSync(path.join(install.directory, "manifest.json"))
    );
    const expectedForce = forced.has(install.slug) ? "injected" : "skipped";
    check(
      `the ${install.slug} force-on patch is ${expectedForce}`,
      install.force_on === expectedForce,
      install.force_on
    );
  }
  check("the profile was seeded with all four extensions", seeded.pinned >= 4, String(seeded.pinned));

  const directories = seeded.solver_installs.map((install) => install.directory);
  const launched = await call("mcp_uc_browser_launch", {
    target_url: `http://127.0.0.1:${port}/`,
    headless_mode: true,
    egress_proxy: "",
    profile_path: profile,
    extension_dirs: directories,
    persona_seed: 99,
    timeout_secs: 90,
  });
  check("launch reports all four extensions", launched.extensions.length === 4);
  check(
    "Chrome loaded every extension over CDP",
    launched.extensions.every((extension) => extension.loaded === true),
    JSON.stringify(launched.extensions)
  );
  check(
    "every extension got an id",
    launched.extensions.every(
      (extension) => typeof extension.id === "string" && extension.id.length > 0
    )
  );

  // Chrome only wakes a solver's service worker once its popup has run, and the
  // packages read their settings from that context, so the launch configures
  // each one in its own page before the first navigation.
  const config = launched.extension_config;
  check(
    "launch reports the post-launch configuration pass",
    config !== null && typeof config === "object",
    JSON.stringify(config)
  );
  check("the configurator reached Chrome's DevTools endpoint", config.error === null, String(config.error));
  check(
    "the configurator wrote storage into every extension that keeps a document",
    config.configured.length >= 3,
    JSON.stringify(config)
  );
  check("the configurator counts the pass as a success", config.success === true, JSON.stringify(config));

  // The Turnstile family routes to the Raptor Turnstile extension.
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
  // The local page holds no Turnstile widget, so there is nothing the page
  // can prove was cleared: a solver must not report a clear it never measured.
  check(
    "a page with no challenge widget is not reported as cleared",
    resolved.steps[0].cleared === false && resolved.resolved === false,
    JSON.stringify(resolved.steps[0])
  );

  // The image family routes to the Captcha Helper extension. It has no widget
  // or token to read back, so the extension path must never claim it cleared
  // the page.
  const image = await call("mcp_uc_resolve_challenge", {
    session_id: launched.session_id,
    challenge_type: "custom_image",
    captcha_kind: "image_text",
    resolution: "extension",
    extension_timeout_secs: 2,
  });
  check(
    "the image family activates the Captcha Helper extension",
    image.steps[0].solver.slug === "captcha-helper",
    JSON.stringify(image.steps[0].solver)
  );
  check("an image family never claims a clear", image.steps[0].cleared === false, JSON.stringify(image.steps[0]));
  check(
    "an image family carries the unverifiable note",
    typeof image.steps[0].note === "string" && image.steps[0].note.length > 0,
    JSON.stringify(image.steps[0])
  );
  check("an unverified image family is not reported as resolved", image.resolved === false, JSON.stringify(image));

  // reCAPTCHA and hCaptcha route to their image-grid solvers by family. The
  // seeded page holds no real widget, so the solve itself cannot complete
  // here; the slug the switchboard picks is the contract under test.
  const recaptchaRoute = await call("mcp_uc_resolve_challenge", {
    session_id: launched.session_id,
    challenge_type: "standard_verification",
    captcha_kind: "recaptcha",
    resolution: "extension",
    extension_timeout_secs: 2,
  });
  check(
    "the reCAPTCHA family activates the Raptor reCAPTCHA extension",
    recaptchaRoute.steps[0].activated === true && recaptchaRoute.steps[0].solver.slug === "raptor-recaptcha",
    JSON.stringify(recaptchaRoute.steps[0])
  );
  check(
    "the reCAPTCHA solver's settings document was written",
    recaptchaRoute.steps[0].storage_documents_written >= 1,
    JSON.stringify(recaptchaRoute.steps[0])
  );
  const hcaptchaRoute = await call("mcp_uc_resolve_challenge", {
    session_id: launched.session_id,
    challenge_type: "standard_verification",
    captcha_kind: "hcaptcha",
    resolution: "extension",
    extension_timeout_secs: 2,
  });
  check(
    "the hCaptcha family activates the NoneCap hCaptcha extension",
    hcaptchaRoute.steps[0].activated === true && hcaptchaRoute.steps[0].solver.slug === "nonecap-hcaptcha",
    JSON.stringify(hcaptchaRoute.steps[0])
  );
  check(
    "the hCaptcha solve is not reported as cleared on a page with no widget",
    hcaptchaRoute.steps[0].cleared === false,
    JSON.stringify(hcaptchaRoute.steps[0])
  );

  // A pinned solver that cannot handle the family is refused.
  const pinned = await call("mcp_uc_resolve_challenge", {
    session_id: launched.session_id,
    challenge_type: "interactive_challenge",
    resolution: "extension",
    solver_slug: "captcha-helper",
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
