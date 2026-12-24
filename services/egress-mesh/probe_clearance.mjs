#!/usr/bin/env node
// Answer one question per candidate egress: does Cloudflare issue a Turnstile
// token through it?
//
// No HTTP-level check can answer this. Cloudflare's decision is a browser
// fingerprint plus an IP score, so the probe drives a real browser through the
// uc-mcp container and reads the widget state off the page.
//
//   CANDIDATES='["socks5://1.2.3.4:1080","http://5.6.7.8:3128"]' \
//     node services/egress-mesh/probe_clearance.mjs
//
// Prints one CLEARS/BLOCKED line per candidate and a final CLEARED=[...] line,
// which is what mesh_bridge.py parses.

import { spawn } from "node:child_process";

const IMAGE = process.env.PROBE_IMAGE || "artex-mcp-uc:local";
const WORKSPACE = process.env.PROBE_WORKSPACE || "/opt/artex/data/tasks/3";
const TARGET = process.env.PROBE_TARGET || "https://uc-test.zero-api.dev/turnstile-invisible";
const OUTDIR = process.env.PROBE_OUTDIR || "/workspace/.uc-mcp-probe";
const CANDIDATES = JSON.parse(process.env.CANDIDATES || "[]");
const HEADLESS = process.env.PROBE_HEADLESS === "1";

if (CANDIDATES.length === 0) {
  console.error("CANDIDATES is empty; nothing to probe");
  process.exit(2);
}

function runOne(candidate) {
  return new Promise((resolve) => {
    const name = `uc-mcp-probe-${Date.now()}-${Math.floor(Math.random() * 1000)}`;
    const child = spawn(
      "docker",
      [
        "run", "--rm", "-i", "--name", name,
        "--read-only", "--cap-drop", "ALL", "--security-opt", "no-new-privileges",
        "--pids-limit", "256", "--memory", "3g", "--cpus", "2",
        "--tmpfs", "/tmp:rw,nosuid,size=128m",
        "--tmpfs", "/home/exec:rw,noexec,nosuid,size=128m",
        "-e", `HOME=${OUTDIR}/home`,
        "-e", "NO_PROXY=localhost,127.0.0.1",
        "-e", `UC_MCP_PROFILE_ROOT=${OUTDIR}/profiles`,
        "-e", `UC_MCP_TELEMETRY_DB=${OUTDIR}/telemetry.sqlite`,
        "-e", "RUST_LOG=error",
        "-v", `${WORKSPACE}:/workspace:rw`,
        IMAGE,
      ],
      { stdio: ["pipe", "pipe", "pipe"] }
    );

    let buffer = "";
    const pending = new Map();
    let nextId = 1;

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
          const settle = pending.get(message.id);
          pending.delete(message.id);
          settle(message);
        }
      }
    });
    child.stderr.on("data", () => {});

    function request(method, params, timeoutMs) {
      const id = nextId++;
      return new Promise((res, rej) => {
        const timer = setTimeout(() => {
          pending.delete(id);
          rej(new Error(`timeout ${method}`));
        }, timeoutMs || 120000);
        pending.set(id, (message) => {
          clearTimeout(timer);
          res(message);
        });
        child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id, method, params })}\n`);
      });
    }

    function payload(response) {
      if (!response) return { __error: "no response" };
      if (response.error) return { __error: response.error };
      if (response.result && response.result.isError === true) {
        const text = response.result.content?.[0]?.text;
        return { __error: text || "tool error" };
      }
      const structured = response.result?.structuredContent;
      if (structured) return structured;
      const text = response.result?.content?.[0]?.text;
      if (!text) return response.result || null;
      try {
        return JSON.parse(text);
      } catch {
        return { text };
      }
    }

    const call = async (tool, args, timeoutMs) =>
      payload(await request("tools/call", { name: tool, arguments: args }, timeoutMs));
    const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

    (async () => {
      const result = { candidate, token: false, error: null };
      try {
        await request(
          "initialize",
          { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "probe", version: "1" } },
          60000
        );
        child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized", params: {} })}\n`);

        const launch = await call(
          "mcp_uc_browser_launch",
          { target_url: TARGET, headless_mode: HEADLESS, timeout_secs: 60, max_attempts: 1, egress_proxy: candidate },
          180000
        );
        if (!launch.session_id) {
          result.error = JSON.stringify(launch).slice(0, 200);
        } else {
          await sleep(14000);
          const resolved = await call(
            "mcp_uc_resolve_challenge",
            {
              session_id: launch.session_id,
              challenge_type: "standard_verification",
              page_url: TARGET,
              captcha_kind: "turnstile",
              resolution: "in_browser",
              max_attempts: 2,
              settle_delay_secs: 4,
            },
            180000
          );
          const step = (resolved.steps || []).find((entry) => entry.path === "in_browser") || {};
          result.token = step.token_present === true;
          result.widget = step.widget_present === true;
          result.resolved = resolved.resolved === true;
          await call("mcp_uc_browser_close", { session_id: launch.session_id }, 60000);
        }
      } catch (error) {
        result.error = String(error?.message || error).slice(0, 200);
      }
      try {
        child.stdin.end();
      } catch {}
      if (child.exitCode === null && child.signalCode === null) {
        try {
          child.kill("SIGKILL");
        } catch {}
        await new Promise((done) => {
          const timer = setTimeout(done, 5000);
          child.once("exit", () => {
            clearTimeout(timer);
            done();
          });
        });
      }
      resolve(result);
    })();
  });
}

const results = [];
for (const candidate of CANDIDATES) {
  const result = await runOne(candidate);
  results.push(result);
  const verdict = result.token ? "CLEARS " : "BLOCKED ";
  console.log(
    `${verdict}${candidate} :: ${JSON.stringify({
      token: result.token,
      widget: result.widget,
      resolved: result.resolved,
      error: result.error,
    })}`
  );
}

const cleared = results.filter((entry) => entry.token).map((entry) => entry.candidate);
console.log(`\n=== ${cleared.length}/${results.length} candidates clear Cloudflare ===`);
console.log(`CLEARED=${JSON.stringify(cleared)}`);
process.exit(0);
