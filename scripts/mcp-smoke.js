#!/usr/bin/env node
// End-to-end MCP conformance check for the uc-mcp server.
//
// Speaks the same wire protocol ARTEX uses: newline-delimited JSON-RPC over
// STDIO, `initialize` then `notifications/initialized`, then `tools/list` and
// `tools/call`. Exits non-zero on the first protocol violation.

const { spawn } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");

const cargoToml = fs.readFileSync(path.join(__dirname, "..", "Cargo.toml"), "utf8");
const versionMatch = cargoToml.match(/^version\s*=\s*"([^"]+)"/m);
const expectedVersion = versionMatch ? versionMatch[1] : null;

const binary = process.argv[2];
if (!binary) {
  console.error("usage: node scripts/mcp-smoke.js <path-to-uc-mcp>");
  process.exit(2);
}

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
    } catch (error) {
      fail(`server wrote a non-JSON line: ${line.slice(0, 200)}`);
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
  child.kill();
  process.exit(1);
}

function send(method, params) {
  const id = nextId++;
  const payload = { jsonrpc: "2.0", id, method, params };
  child.stdin.write(`${JSON.stringify(payload)}\n`);
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject });
    setTimeout(() => {
      if (pending.has(id)) {
        pending.delete(id);
        reject(new Error(`timed out waiting for ${method}`));
      }
    }, 60000);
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

const checks = [];
function check(name, condition, detail) {
  checks.push({ name, ok: Boolean(condition), detail });
  if (!condition) fail(`${name}${detail ? ` (${detail})` : ""}`);
  console.log(`ok  ${name}`);
}

(async () => {
  const init = await send("initialize", {
    protocolVersion: "2025-11-25",
    capabilities: {},
    clientInfo: { name: "uc-mcp-smoke", version: "1.0.0" },
  });
  check("initialize returns a result", init.result, JSON.stringify(init.error));
  check(
    `server identifies itself as uc-mcp-server ${expectedVersion}`,
    init.result.serverInfo.name === "uc-mcp-server" &&
      init.result.serverInfo.version === expectedVersion,
    JSON.stringify(init.result.serverInfo)
  );
  check(
    "server advertises the tools capability",
    init.result.capabilities.tools !== undefined
  );
  check("server sends instructions", typeof init.result.instructions === "string");

  notify("notifications/initialized", {});

  const list = await send("tools/list", {});
  const tools = list.result.tools;
  check("tools/list returns tools", Array.isArray(tools) && tools.length > 0);
  check("seventeen tools are registered", tools.length === 17, `got ${tools.length}`);

  const expected = [
    "mcp_uc_browser_launch",
    "mcp_uc_browser_stealth",
    "mcp_uc_locate_element",
    "mcp_uc_extract_accessibility_tree",
    "mcp_uc_interact_human",
    "mcp_uc_resolve_challenge",
    "mcp_uc_configure_proxy",
    "mcp_uc_seed_session",
    "mcp_uc_list_solvers",
    "mcp_uc_capture_page_evidence",
    "mcp_uc_capture_network",
    "mcp_uc_export_telemetry",
    "mcp_uc_navigate",
    "mcp_uc_screenshot",
    "mcp_uc_browser_close",
    "mcp_uc_list_sessions",
    "mcp_uc_autonomous_captcha_extension_forge",
  ];
  const names = tools.map((tool) => tool.name);
  for (const name of expected) {
    check(`tool ${name} is registered`, names.includes(name));
  }
  for (const tool of tools) {
    check(
      `tool ${tool.name} has an object input schema`,
      tool.inputSchema && tool.inputSchema.type === "object",
      JSON.stringify(tool.inputSchema)
    );
    check(`tool ${tool.name} has a description`, Boolean(tool.description));
  }

  const launchSchema = tools.find((tool) => tool.name === "mcp_uc_browser_launch").inputSchema;
  check(
    "launch schema requires target_url",
    Array.isArray(launchSchema.required) && launchSchema.required.includes("target_url"),
    JSON.stringify(launchSchema.required)
  );  check(
    "launch schema defaults debug_port to 9222",
    launchSchema.properties.debug_port &&
      launchSchema.properties.debug_port.default === 9222,
    JSON.stringify(launchSchema.properties.debug_port)
  );
  check(
    "launch schema defaults egress_proxy to the WARP forwarder",
    launchSchema.properties.egress_proxy &&
      launchSchema.properties.egress_proxy.default === "socks5://172.17.0.1:40001",
    JSON.stringify(launchSchema.properties.egress_proxy)
  );
  check(
    "launch schema defaults headless_mode to true",
    launchSchema.properties.headless_mode &&
      launchSchema.properties.headless_mode.default === true,
    JSON.stringify(launchSchema.properties.headless_mode)
  );

  const locateSchema = tools.find((tool) => tool.name === "mcp_uc_locate_element").inputSchema;
  check(
    "locate schema enumerates the four element types",
    JSON.stringify(locateSchema.properties.element_type.enum) ===
      JSON.stringify(["input_field", "action_button", "navigation_link", "custom_element"]),
    JSON.stringify(locateSchema.properties.element_type.enum)
  );
  check(
    "locate schema rejects explicit-selector fallbacks by default",
    locateSchema.properties.strict_explicit &&
      locateSchema.properties.strict_explicit.default === true,
    JSON.stringify(locateSchema.properties.strict_explicit)
  );

  const interactSchema = tools.find((tool) => tool.name === "mcp_uc_interact_human").inputSchema;
  check(
    "interact schema enumerates click, type, scroll",
    JSON.stringify(interactSchema.properties.action.enum) ===
      JSON.stringify(["click", "type", "scroll"]),
    JSON.stringify(interactSchema.properties.action.enum)
  );

  const forgeSchema = tools.find(
    (tool) => tool.name === "mcp_uc_autonomous_captcha_extension_forge"
  ).inputSchema;
  const forgeActionDefinition =
    (forgeSchema.$defs && forgeSchema.$defs.ForgeAction) || forgeSchema.properties.action;
  const forgeActionValues = (forgeActionDefinition.oneOf || forgeActionDefinition.enum || []).map(
    (variant) => variant.const || variant
  );
  check(
    "forge schema exposes every lifecycle action",
    [
      "trigger",
      "status",
      "capture",
      "ocr",
      "sample",
      "evaluate",
      "trial",
      "validate",
      "package",
      "register",
      "rollback",
    ].every((name) => forgeActionValues.includes(name)),
    JSON.stringify(forgeActionValues)
  );
  check(
    "forge schema is trigger-driven with no required fields",
    (!Array.isArray(forgeSchema.required) || forgeSchema.required.length === 0) &&
      Boolean(forgeSchema.properties.action) &&
      forgeSchema.properties.capture_on_trigger &&
      forgeSchema.properties.capture_on_trigger.default === true,
    JSON.stringify([forgeSchema.required, forgeSchema.properties.capture_on_trigger])
  );
  check(
    "forge schema accepts capture, OCR, RL, trial and registry inputs",
    [
      "slug",
      "captcha_kind",
      "session_id",
      "target_url",
      "images",
      "previous_answers",
      "sample",
      "policy",
      "trial",
      "registry_dir",
      "registry_index",
      "artifact_url",
    ].every((name) => Boolean(forgeSchema.properties[name])),
    Object.keys(forgeSchema.properties).join(",")
  );

  const evidenceSchema = tools.find(
    (tool) => tool.name === "mcp_uc_capture_page_evidence"
  ).inputSchema;
  check(
    "evidence schema offers the page snapshot",
    Boolean(evidenceSchema.properties.include_snapshot) &&
      evidenceSchema.properties.include_snapshot.default === false,
    JSON.stringify(evidenceSchema.properties.include_snapshot)
  );
  check(
    "evidence schema bounds the returned HTML",
    evidenceSchema.properties.max_html_bytes &&
      evidenceSchema.properties.max_html_bytes.default === 512000,
    JSON.stringify(evidenceSchema.properties.max_html_bytes)
  );
  check(
    "evidence schema keeps the HTML and text on by default",
    evidenceSchema.properties.include_html.default === true &&
      evidenceSchema.properties.include_text.default === true,
    JSON.stringify([
      evidenceSchema.properties.include_html.default,
      evidenceSchema.properties.include_text.default
    ])
  );
  check(
    "evidence schema exposes the network artifacts off by default",
    evidenceSchema.properties.include_har.default === false &&
      evidenceSchema.properties.include_api.default === false &&
      evidenceSchema.properties.include_openapi.default === false,
    JSON.stringify([
      evidenceSchema.properties.include_har.default,
      evidenceSchema.properties.include_api.default,
      evidenceSchema.properties.include_openapi.default
    ])
  );

  const networkSchema = tools.find(
    (tool) => tool.name === "mcp_uc_capture_network"
  ).inputSchema;
  check(
    "network schema returns HAR, API, and OpenAPI by default",
    networkSchema.properties.include_har.default === true &&
      networkSchema.properties.include_api.default === true &&
      networkSchema.properties.include_openapi.default === true,
    JSON.stringify([
      networkSchema.properties.include_har.default,
      networkSchema.properties.include_api.default,
      networkSchema.properties.include_openapi.default
    ])
  );
  check(
    "network schema caps bodies at 2 MB by default",
    networkSchema.properties.max_body_bytes.default === 2000000,
    JSON.stringify(networkSchema.properties.max_body_bytes)
  );

  const challengeSchema = tools.find(
    (tool) => tool.name === "mcp_uc_resolve_challenge"
  ).inputSchema;
  check(
    "challenge schema enumerates the three challenge types",
    JSON.stringify(challengeSchema.properties.challenge_type.enum) ===
      JSON.stringify([
        "standard_verification",
        "interactive_challenge",
        "custom_image",
      ]),
    JSON.stringify(challengeSchema.properties.challenge_type.enum)
  );

  const solvers = await send("tools/call", {
    name: "mcp_uc_list_solvers",
    arguments: {},
  });
  check("list_solvers succeeds", solvers.result && !solvers.result.isError);
  const solverPayload = JSON.parse(textOf(solvers.result));
  check(
    "the solver catalogue has ten entries",
    solverPayload.catalogue_size === 10,
    String(solverPayload.catalogue_size)
  );
  check(
    "list_solvers reports the registry state",
    solverPayload.registry && typeof solverPayload.registry.installed === "boolean",
    JSON.stringify(solverPayload.registry)
  );
  check(
    "a registry failure is reported rather than raised",
    solverPayload.registry &&
      (solverPayload.registry.error === null ||
        typeof solverPayload.registry.error === "string"),
    JSON.stringify(solverPayload.registry)
  );
  const slugs = solverPayload.solvers.map((solver) => solver.slug);
  for (const slug of [
    "raptor-recaptcha",
    "raptor-turnstile",
    "nonecap-hcaptcha",
    "inpainting-slider",
    "captcha-helper",
    "captchax",
    "blazcaptcha",
    "auto-captcha-llm",
    "rea-extractor",
    "universal-captcha-detector",
  ]) {
    check(`solver ${slug} is in the catalogue`, slugs.includes(slug));
  }
  check(
    "the catalogue reports eight CAPTCHA families",
    Object.keys(solverPayload.captcha_kinds).length === 8,
    JSON.stringify(Object.keys(solverPayload.captcha_kinds))
  );
  check(
    "hCaptcha routes to the NoneCap hCaptcha extension",
    solverPayload.captcha_kinds.hcaptcha.includes("nonecap-hcaptcha") &&
      !solverPayload.uncovered_kinds.includes("hcaptcha"),
    JSON.stringify(solverPayload.captcha_kinds.hcaptcha)
  );
  check(
    "reCAPTCHA routes to the Raptor reCAPTCHA extension",
    solverPayload.captcha_kinds.recaptcha.includes("raptor-recaptcha") &&
      !solverPayload.uncovered_kinds.includes("recaptcha"),
    JSON.stringify(solverPayload.captcha_kinds.recaptcha)
  );
  check(
    "the REA extractor is local and unscoped",
    solverPayload.solvers.find((solver) => solver.slug === "rea-extractor").host_patterns
      .length === 0
  );
  check(
    "the inpainting slider solver is local and unscoped",
    solverPayload.solvers.find((solver) => solver.slug === "inpainting-slider").host_patterns
      .length === 0
  );
  check(
    "site login is reported as uncovered by extensions",
    solverPayload.uncovered_kinds.includes("site_login"),
    JSON.stringify(solverPayload.uncovered_kinds)
  );

  // A read-only call that needs no browser.
  const sessions = await send("tools/call", {
    name: "mcp_uc_list_sessions",
    arguments: { include_config: true },
  });
  check("list_sessions succeeds", sessions.result && !sessions.result.isError);
  const sessionPayload = JSON.parse(textOf(sessions.result));
  check("list_sessions reports zero sessions", sessionPayload.count === 0);
  check(
    "list_sessions reports the telemetry database",
    typeof sessionPayload.config.telemetry_db === "string"
  );
  check(
    "list_sessions reports the Chrome binary field",
    Object.prototype.hasOwnProperty.call(sessionPayload.config, "chrome_binary")
  );

  const proxyRejected = await send("tools/call", {
    name: "mcp_uc_configure_proxy",
    arguments: { proxies: ["http://user:pass@proxy.example:8080"] },
  });
  check("configure_proxy succeeds", proxyRejected.result && !proxyRejected.result.isError);
  const proxyRejectedPayload = JSON.parse(textOf(proxyRejected.result));
  check(
    "configure_proxy rejects credentialed proxies",
    proxyRejectedPayload.rejected.length === 1 && proxyRejectedPayload.accepted === 0,
    JSON.stringify(proxyRejectedPayload)
  );
  check(
    "configure_proxy redacts credentials",
    !textOf(proxyRejected.result).includes("user:pass"),
    textOf(proxyRejected.result)
  );

  const proxyAccepted = await send("tools/call", {
    name: "mcp_uc_configure_proxy",
    arguments: {
      proxies: ["http://127.0.0.1:8888"],
      mode: "static",
      egress_proxy: "http://127.0.0.1:8899",
    },
  });
  const proxyAcceptedPayload = JSON.parse(textOf(proxyAccepted.result));
  check(
    "configure_proxy accepts an unauthenticated proxy",
    proxyAcceptedPayload.accepted === 1 &&
      proxyAcceptedPayload.proxies.includes("http://127.0.0.1:8888"),
    JSON.stringify(proxyAcceptedPayload)
  );
  check(
    "configure_proxy reports the egress override",
    proxyAcceptedPayload.egress_proxy === "http://127.0.0.1:8899",
    String(proxyAcceptedPayload.egress_proxy)
  );
  check(
    "configure_proxy renders the documented mode name",
    proxyAcceptedPayload.mode === "static",
    String(proxyAcceptedPayload.mode)
  );
  const proxyBadMode = await send("tools/call", {
    name: "mcp_uc_configure_proxy",
    arguments: { mode: "bogus" },
  });
  check(
    "configure_proxy rejects an unknown mode",
    proxyBadMode.error && proxyBadMode.error.code === -32602,
    JSON.stringify(proxyBadMode.error)
  );
  const proxyBadSession = await send("tools/call", {
    name: "mcp_uc_configure_proxy",
    arguments: { session_id: `missing-${Date.now()}` },
  });
  check(
    "configure_proxy rejects an unknown session",
    proxyBadSession.error && proxyBadSession.error.code === -32602,
    JSON.stringify(proxyBadSession.error)
  );
  const sessionsAfterProxy = await send("tools/call", {
    name: "mcp_uc_list_sessions",
    arguments: { include_config: true },
  });
  const afterProxyPayload = JSON.parse(textOf(sessionsAfterProxy.result));
  check(
    "list_sessions reports the configured egress",
    afterProxyPayload.config.egress_proxy === "http://127.0.0.1:8899",
    String(afterProxyPayload.config.egress_proxy)
  );
  await send("tools/call", {
    name: "mcp_uc_configure_proxy",
    arguments: { egress_proxy: "" },
  });

  // A real filesystem mutation through a real UC-2 crate.
  const profileDir = path.join(process.env.TEMP || "/tmp", `uc-mcp-smoke-${Date.now()}`);
  const seeded = await send("tools/call", {
    name: "mcp_uc_seed_session",
    arguments: { profile_path: profileDir, profile_directory: "Default" },
  });
  check("seed_session succeeds", seeded.result && !seeded.result.isError);
  const seedPayload = JSON.parse(textOf(seeded.result));
  check("seed_session wrote Preferences", seedPayload.prefs_written === true);
  check(
    "seed_session reports the preferences path",
    seedPayload.prefs_path.endsWith("Preferences"),
    seedPayload.prefs_path
  );
  const seedBadDirectory = await send("tools/call", {
    name: "mcp_uc_seed_session",
    arguments: { profile_path: profileDir, profile_directory: "." },
  });
  check(
    "seed_session rejects a dot profile directory",
    seedBadDirectory.error && seedBadDirectory.error.code === -32602,
    JSON.stringify(seedBadDirectory.error)
  );

  // Telemetry must have recorded both calls.
  const exportPath = path.join(profileDir, "telemetry.json");
  const exported = await send("tools/call", {
    name: "mcp_uc_export_telemetry",
    arguments: { output_path: exportPath, format: "json", include_captcha_stats: true },
  });
  check("export_telemetry succeeds", exported.result && !exported.result.isError);
  const exportPayload = JSON.parse(textOf(exported.result));
  check("export_telemetry wrote rows", exportPayload.rows >= 2, `rows=${exportPayload.rows}`);
  check(
    "export_telemetry includes the CAPTCHA summary",
    typeof exportPayload.captcha_summary === "string"
  );
  const csvPath = path.join(profileDir, "telemetry.csv");
  const csvExport = await send("tools/call", {
    name: "mcp_uc_export_telemetry",
    arguments: {
      output_path: csvPath,
      format: "csv",
      session_id: `missing-${Date.now()}`,
      include_captcha_stats: false,
    },
  });
  const csvPayload = JSON.parse(textOf(csvExport.result));
  check(
    "export_telemetry writes a header-only CSV for an empty session filter",
    csvPayload.rows === 0 &&
      fs.readFileSync(csvPath, "utf8").startsWith("id,session_id,tool,ok,duration_ms,detail,recorded_at"),
    JSON.stringify(csvPayload)
  );

  // Caller mistakes must surface as JSON-RPC invalid_params, not silence.
  const badSession = await send("tools/call", {
    name: "mcp_uc_navigate",
    arguments: { session_id: "does-not-exist", url: "https://example.com" },
  });
  check(
    "an unknown session is an invalid_params error",
    badSession.error && badSession.error.code === -32602,
    JSON.stringify(badSession.error)
  );

  const badAction = await send("tools/call", {
    name: "mcp_uc_interact_human",
    arguments: { action: "hover" },
  });
  check(
    "an unknown action is an invalid_params error",
    badAction.error && badAction.error.code === -32602,
    JSON.stringify(badAction.error)
  );

  const missingArg = await send("tools/call", {
    name: "mcp_uc_browser_launch",
    arguments: {},
  });
  // rmcp reports schema violations as a tool-level error result, which is what
  // ARTEX renders; either shape is a rejection.
  const missingText = missingArg.error
    ? missingArg.error.message
    : textOf(missingArg.result || {});
  check(
    "a missing required argument is rejected",
    Boolean(missingArg.error) || missingArg.result.isError === true,
    JSON.stringify(missingArg)
  );
  check(
    "the rejection names the missing field",
    missingText.includes("target_url"),
    missingText
  );

  console.log(`\n${checks.length} checks passed`);
  child.kill();
  process.exit(0);
})().catch((error) => fail(error.message));
