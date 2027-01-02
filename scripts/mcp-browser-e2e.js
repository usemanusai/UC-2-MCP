#!/usr/bin/env node
// End-to-end browser verification for the uc-mcp server.
//
// Serves a local login page, then drives a real headless Chrome through the MCP
// tools: launch, stealth, all three locator tiers, human interaction, the
// accessibility tree, a screenshot, and teardown. Exits non-zero on the first
// failure.
//
// Usage: node scripts/mcp-browser-e2e.js <path-to-uc-mcp>

const { spawn } = require("node:child_process");
const http = require("node:http");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const binary = process.argv[2];
if (!binary) {
  console.error("usage: node scripts/mcp-browser-e2e.js <path-to-uc-mcp>");
  process.exit(2);
}

const PAGE = `<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>UC-2 MCP harness</title></head>
<body>
  <h1>Sign in</h1>
  <form id="login" onsubmit="event.preventDefault(); document.getElementById('result').textContent = 'submitted:' + document.getElementById('email').value;">
    <label for="email">Email</label>
    <input id="email" name="email" type="email" placeholder="you@example.com" autocomplete="username">
    <label for="password">Password</label>
    <input id="password" name="password" type="password" autocomplete="current-password">
    <button id="submit" type="submit">Continue</button>
  </form>
  <p id="result"></p>
  <a id="help" href="/help">Need help?</a>
  <iframe id="frame" src="/frame" style="width: 420px; height: 220px"></iframe>
  <div style="height: 2400px">tall page for full-page capture</div>
</body>
</html>`;

const FRAME_PAGE = `<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>UC-2 MCP frame</title></head>
<body>
  <form id="frame-form" onsubmit="event.preventDefault(); document.getElementById('frame-result').textContent = 'frame:' + document.getElementById('frame-email').value;">
    <label for="frame-email">Frame email</label>
    <input id="frame-email" name="frame-email" type="email">
    <button id="frame-submit" type="submit">Frame submit</button>
  </form>
  <p id="frame-result"></p>
</body>
</html>`;

const BLOCKED_PAGE = `<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Access Denied</title></head>
<body><h1>Access Denied</h1><p>This request was blocked.</p></body>
</html>`;

const server = http.createServer((request, response) => {
  response.writeHead(200, { "content-type": "text/html; charset=utf-8" });
  response.end(
    request.url === "/frame" ? FRAME_PAGE : request.url === "/blocked" ? BLOCKED_PAGE : PAGE
  );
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
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject });
    setTimeout(() => {
      if (pending.has(id)) {
        pending.delete(id);
        reject(new Error(`timed out waiting for ${method}`));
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
  if (response.error) {
    fail(`${tool} returned a protocol error: ${JSON.stringify(response.error)}`);
  }
  if (response.result.isError) {
    fail(`${tool} returned a tool error: ${textOf(response.result)}`);
  }
  return JSON.parse(textOf(response.result));
}

(async () => {
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const port = server.address().port;
  const targetUrl = `http://127.0.0.1:${port}/`;
  console.log(`harness page: ${targetUrl}`);

  await send("initialize", {
    protocolVersion: "2025-11-25",
    capabilities: {},
    clientInfo: { name: "uc-mcp-e2e", version: "1.0.0" },
  });
  notify("notifications/initialized", {});

  const profileRoot = fs.mkdtempSync(path.join(os.tmpdir(), "uc-mcp-e2e-"));

  const launch = await call("mcp_uc_browser_launch", {
    target_url: targetUrl,
    headless_mode: true,
    // An empty egress proxy disables the ARTEX binding for this local run.
    egress_proxy: "",
    profile_path: path.join(profileRoot, "profile"),
    persona_seed: 424242,
    timeout_secs: 90,
  });
  const sessionId = launch.session_id;
  check("launch returns a session id", typeof sessionId === "string" && sessionId.length > 0);
  check("launch reports a debugging port", launch.debug_port > 0, String(launch.debug_port));
  check("launch reports a Chrome pid", launch.pid > 0, String(launch.pid));
  // Persona serialises its temperament under the `type` key.
  check("launch reports a persona", typeof launch.persona.type === "string", JSON.stringify(launch.persona && launch.persona.type));
  check(
    "launch reports the Chrome major version",
    typeof launch.chrome_major_version === "string",
    String(launch.chrome_major_version)
  );

  const stealth = await call("mcp_uc_browser_stealth", { session_id: sessionId });
  check("stealth applied to the current document", stealth.applied_to_current_document === true);
  check("stealth registered for new documents", stealth.registered_for_new_documents === true);
  check("stealth probe reports navigator.webdriver false", stealth.probe && stealth.probe.webdriver === false, JSON.stringify(stealth.probe));
  check(
    "stealth probe reports the spoofed vendor",
    stealth.probe && stealth.probe.vendor === "Google Inc.",
    JSON.stringify(stealth.probe)
  );

  const tier1 = await call("mcp_uc_locate_element", {
    session_id: sessionId,
    element_type: "input_field",
    explicit_selector: "#email",
  });
  check("tier 1 resolves the explicit selector", tier1.resolved === true && tier1.tier === 1);
  check("tier 1 reports the matched selector", tier1.detail.selector === "#email");
  check("tier 1 reports the element tag", tier1.detail.element.tag === "INPUT");
  check("tier 1 render verdict passes", tier1.detail.render_verdict.valid === true);

  const strictFallback = await call("mcp_uc_locate_element", {
    session_id: sessionId,
    element_type: "input_field",
    explicit_selector: "#missing-email",
    field: "password",
  });
  check(
    "strict explicit mode rejects a topological or lower-tier fallback",
    strictFallback.resolved === false && strictFallback.fallback === true,
    JSON.stringify(strictFallback)
  );
  check(
    "strict explicit rejection reports requested and fallback selectors",
    strictFallback.requested_selector === "#missing-email" &&
      typeof strictFallback.fallback_selector === "string" &&
      strictFallback.fallback_selector.length > 0 &&
      strictFallback.fallback_selector !== "#missing-email",
    JSON.stringify(strictFallback)
  );
  const permissiveFallback = await call("mcp_uc_locate_element", {
    session_id: sessionId,
    element_type: "input_field",
    explicit_selector: "#missing-email",
    field: "password",
    strict_explicit: false,
  });
  check(
    "permissive explicit mode keeps the fallback resolved with metadata",
    permissiveFallback.resolved === true &&
      permissiveFallback.fallback === true &&
      permissiveFallback.requested_selector === "#missing-email" &&
      permissiveFallback.fallback_selector === strictFallback.fallback_selector,
    JSON.stringify(permissiveFallback)
  );

  const frameLocated = await call("mcp_uc_locate_element", {
    session_id: sessionId,
    element_type: "input_field",
    explicit_selector: "#frame-email",
    frame_path: [0],
  });
  check("tier 1 resolves a selector inside the requested frame", frameLocated.resolved === true && frameLocated.tier === 1);
  check(
    "tier 1 reports the frame path",
    frameLocated.detail.frame && frameLocated.detail.frame.indexes[0] === 0,
    JSON.stringify(frameLocated.detail.frame)
  );
  check(
    "tier 1 describes the element inside the frame",
    frameLocated.detail.element && frameLocated.detail.element.tag === "INPUT",
    JSON.stringify(frameLocated.detail.element)
  );

  const frameTyped = await call("mcp_uc_interact_human", {
    session_id: sessionId,
    action: "type",
    selector: "#frame-email",
    text_content: "frame@example.com",
  });
  check("typing works inside a same-origin frame", frameTyped.characters === 17, String(frameTyped.characters));

  const frameClicked = await call("mcp_uc_interact_human", {
    session_id: sessionId,
    action: "click",
    selector: "#frame-submit",
  });
  check("clicking works inside a same-origin frame", frameClicked.selector === "#frame-submit");

  const frameResult = await call("mcp_uc_locate_element", {
    session_id: sessionId,
    element_type: "custom_element",
    explicit_selector: "#frame-result",
    frame_path: [0],
  });
  check(
    "the frame form submitted the typed value",
    frameResult.detail.element && frameResult.detail.element.text === "frame:frame@example.com",
    JSON.stringify(frameResult.detail.element)
  );

  const tier2 = await call("mcp_uc_locate_element", {
    session_id: sessionId,
    element_type: "input_field",
    field: "password",
  });
  check("tier 2 resolves through the heuristic corpus", tier2.resolved === true && tier2.tier === 2);
  check("tier 2 reports the corpus size", tier2.corpus.field_selectors > 400, JSON.stringify(tier2.corpus));
  check(
    "tier 2 matched a password input",
    tier2.detail.element.type === "password",
    JSON.stringify(tier2.detail.element)
  );

  const tier3 = await call("mcp_uc_locate_element", {
    session_id: sessionId,
    element_type: "custom_element",
  });
  check("tier 3 resolves through the DOM tree search", tier3.resolved === true && tier3.tier === 3);
  check("tier 3 examined the DOM", tier3.dom_elements_examined > 0, String(tier3.dom_elements_examined));

  const typed = await call("mcp_uc_interact_human", {
    session_id: sessionId,
    action: "type",
    selector: "#email",
    text_content: "worker@example.com",
  });
  check("typing reports the character count", typed.characters === 18, String(typed.characters));
  check("typing reports a plausible WPM", typed.wpm >= 15 && typed.wpm <= 150, String(typed.wpm));

  const clicked = await call("mcp_uc_interact_human", {
    session_id: sessionId,
    action: "click",
    selector: "#submit",
  });
  check("click reports a cursor path", clicked.path_points > 0, String(clicked.path_points));
  check("click reports the target", clicked.cursor.target.x > 0);

  const scrolled = await call("mcp_uc_interact_human", {
    session_id: sessionId,
    action: "scroll",
  });
  check("scroll reports a non-zero distance", scrolled.amount_px !== 0, String(scrolled.amount_px));

  const tree = await call("mcp_uc_extract_accessibility_tree", {
    session_id: sessionId,
    max_depth: 20,
  });
  check("accessibility tree returns nodes", tree.returned_nodes > 0, String(tree.returned_nodes));
  check(
    "accessibility tree contains a textbox role",
    tree.nodes.some((node) => node.role === "textbox"),
    JSON.stringify(tree.nodes.slice(0, 5))
  );
  const shallowTree = await call("mcp_uc_extract_accessibility_tree", {
    session_id: sessionId,
    max_depth: 1,
  });
  check(
    "accessibility max_depth limits the returned nodes",
    shallowTree.returned_nodes < tree.returned_nodes,
    `${shallowTree.returned_nodes} vs ${tree.returned_nodes}`
  );

  const screenshotPath = path.join(profileRoot, "shot.png");
  const shot = await call("mcp_uc_screenshot", {
    session_id: sessionId,
    output_path: screenshotPath,
  });
  check("screenshot wrote a PNG", shot.bytes > 1000, String(shot.bytes));
  check("screenshot file exists", fs.existsSync(screenshotPath));
  check(
    "screenshot starts with the PNG magic bytes",
    fs.readFileSync(screenshotPath).subarray(0, 4).toString("hex") === "89504e47"
  );

  const inline = await call("mcp_uc_screenshot", { session_id: sessionId });
  check(
    "screenshot returns inline base64 when no output_path is given",
    typeof inline.image_base64 === "string" && inline.image_base64.startsWith("iVBOR"),
    String(inline.image_base64 && inline.image_base64.slice(0, 8))
  );

  const fullPath = path.join(profileRoot, "full.png");
  const full = await call("mcp_uc_screenshot", {
    session_id: sessionId,
    output_path: fullPath,
    full_page: true,
  });
  check("full-page screenshot reports full_page", full.full_page === true);
  check(
    "full-page screenshot is larger than the viewport",
    full.bytes > shot.bytes,
    `${full.bytes} vs ${shot.bytes}`
  );

  const navigated = await call("mcp_uc_navigate", {
    session_id: sessionId,
    url: `${targetUrl}help`,
  });
  check("navigate reports the requested URL", navigated.requested_url === `${targetUrl}help`);
  check("navigate reaches readyState complete", navigated.ready_state_complete === true);
  check("navigate reports the current URL", navigated.url === `${targetUrl}help`, navigated.url);

  const clearEvidence = await call("mcp_uc_capture_page_evidence", {
    session_id: sessionId,
    include_live_map: false,
    timeout_ms: 500,
    attempts: 1,
  });
  check(
    "evidence classifies a clear page challenge stage",
    clearEvidence.challenge_stage && clearEvidence.challenge_stage.stage === "clear",
    JSON.stringify(clearEvidence.challenge_stage)
  );
  check(
    "evidence reports no block-page signals on a normal page",
    clearEvidence.blocked_page && clearEvidence.blocked_page.suspected === false,
    JSON.stringify(clearEvidence.blocked_page)
  );

  const blockedNav = await call("mcp_uc_navigate", {
    session_id: sessionId,
    url: `${targetUrl}blocked`,
  });
  check("navigate reaches the blocked page", blockedNav.url === `${targetUrl}blocked`, blockedNav.url);
  const blockedEvidence = await call("mcp_uc_capture_page_evidence", {
    session_id: sessionId,
    include_live_map: false,
    timeout_ms: 500,
    attempts: 1,
  });
  check(
    "evidence classifies a block page as suspected",
    blockedEvidence.blocked_page && blockedEvidence.blocked_page.suspected === true,
    JSON.stringify(blockedEvidence.blocked_page)
  );
  check(
    "evidence reports the matched block-page signal",
    blockedEvidence.blocked_page &&
      Array.isArray(blockedEvidence.blocked_page.signals) &&
      blockedEvidence.blocked_page.signals.includes("access denied"),
    JSON.stringify(blockedEvidence.blocked_page)
  );

  const sessions = await call("mcp_uc_list_sessions", {});
  check("one session is live", sessions.count === 1, String(sessions.count));
  check("the live session served calls", sessions.sessions[0].calls > 0, String(sessions.sessions[0].calls));

  const closed = await call("mcp_uc_browser_close", { session_id: sessionId });
  check("close reports the session", closed.closed.includes(sessionId));
  check("close leaves no sessions", closed.remaining_sessions === 0);

  const after = await call("mcp_uc_list_sessions", {});
  check("the registry is empty after close", after.count === 0);

  console.log(`\n${checks} checks passed`);
  child.kill();
  server.close();
  process.exit(0);
})().catch((error) => fail(error.message));
