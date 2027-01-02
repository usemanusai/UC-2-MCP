//! Source templates for the Chrome extension a forge produces.
//!
//! Every file is complete, production code: the solver engine covers the
//! token, image-grid, text, slider, point, rotate and audio strategies and
//! dispatches on the forged family; the background service worker holds the
//! settings, the vision/transcription bridge and the solve statistics; the
//! popup edits the provider and triggers a solve. The generator only fills in
//! the family-specific selectors and defaults.

/// Shared solver engine loaded as the first content script in every frame.
pub const SOLVER_JS: &str = r##"(() => {
  "use strict";
  if (globalThis.__ucForge) return;

  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const jitter = (min, max) => min + Math.random() * (max - min);

  function visible(el) {
    if (!el || !el.getBoundingClientRect) return false;
    const rect = el.getBoundingClientRect();
    if (rect.width < 2 || rect.height < 2) return false;
    const style = getComputedStyle(el);
    return style.visibility !== "hidden" && style.display !== "none" && style.opacity !== "0";
  }

  function describeElement(el) {
    if (!el) return null;
    const tag = el.tagName ? el.tagName.toLowerCase() : "node";
    const id = el.id ? "#" + el.id : "";
    const name = el.getAttribute && el.getAttribute("name") ? "[name=\"" + el.getAttribute("name") + "\"]" : "";
    return tag + id + name;
  }

  function firstMatch(selectors, root) {
    const scope = root || document;
    for (const selector of selectors || []) {
      let nodes;
      try { nodes = scope.querySelectorAll(selector); } catch (error) { continue; }
      for (const node of nodes) if (visible(node)) return node;
    }
    return null;
  }

  function allMatches(selectors, root) {
    const scope = root || document;
    const seen = new Set();
    const out = [];
    for (const selector of selectors || []) {
      let nodes;
      try { nodes = scope.querySelectorAll(selector); } catch (error) { continue; }
      for (const node of nodes) {
        if (!seen.has(node) && visible(node)) { seen.add(node); out.push(node); }
      }
    }
    return out;
  }

  function centerOf(el) {
    const rect = el.getBoundingClientRect();
    return { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 };
  }

  function pointerBase(x, y, buttons) {
    return {
      bubbles: true, cancelable: true, composed: true, view: window,
      clientX: x, clientY: y, button: 0, buttons, pointerId: 1, pointerType: "mouse", isPrimary: true
    };
  }

  async function pointerClick(el) {
    if (!el) return false;
    try { el.scrollIntoView({ block: "center", inline: "center", behavior: "instant" }); } catch (error) {}
    await sleep(jitter(50, 160));
    const { x, y } = centerOf(el);
    el.dispatchEvent(new PointerEvent("pointerover", pointerBase(x, y, 0)));
    el.dispatchEvent(new MouseEvent("mouseover", pointerBase(x, y, 0)));
    await sleep(jitter(15, 60));
    el.dispatchEvent(new PointerEvent("pointerdown", pointerBase(x, y, 1)));
    el.dispatchEvent(new MouseEvent("mousedown", pointerBase(x, y, 1)));
    await sleep(jitter(35, 95));
    el.dispatchEvent(new PointerEvent("pointerup", pointerBase(x, y, 0)));
    el.dispatchEvent(new MouseEvent("mouseup", pointerBase(x, y, 0)));
    await sleep(jitter(10, 40));
    try { el.click(); } catch (error) {}
    await sleep(jitter(90, 210));
    return true;
  }

  async function clickAt(x, y) {
    const target = document.elementFromPoint(x, y) || document.body;
    if (!target) return false;
    target.dispatchEvent(new PointerEvent("pointerover", pointerBase(x, y, 0)));
    target.dispatchEvent(new MouseEvent("mouseover", pointerBase(x, y, 0)));
    await sleep(jitter(15, 50));
    target.dispatchEvent(new PointerEvent("pointerdown", pointerBase(x, y, 1)));
    target.dispatchEvent(new MouseEvent("mousedown", pointerBase(x, y, 1)));
    await sleep(jitter(35, 90));
    target.dispatchEvent(new PointerEvent("pointerup", pointerBase(x, y, 0)));
    target.dispatchEvent(new MouseEvent("mouseup", pointerBase(x, y, 0)));
    await sleep(jitter(10, 40));
    target.dispatchEvent(new MouseEvent("click", pointerBase(x, y, 0)));
    await sleep(jitter(120, 260));
    return true;
  }

  async function pointerDrag(handle, dx) {
    if (!handle) return false;
    try { handle.scrollIntoView({ block: "center", inline: "center", behavior: "instant" }); } catch (error) {}
    await sleep(jitter(60, 150));
    const rect = handle.getBoundingClientRect();
    const startX = rect.left + rect.width / 2;
    const startY = rect.top + rect.height / 2;
    const fire = (target, type, x, y, buttons) => {
      target.dispatchEvent(new PointerEvent(type, pointerBase(x, y, buttons)));
      const mouseType = { pointerdown: "mousedown", pointermove: "mousemove", pointerup: "mouseup" }[type];
      if (mouseType) target.dispatchEvent(new MouseEvent(mouseType, pointerBase(x, y, buttons)));
    };
    fire(handle, "pointerdown", startX, startY, 1);
    await sleep(jitter(40, 90));
    const steps = Math.max(10, Math.round(Math.abs(dx) / 5));
    for (let step = 1; step <= steps; step++) {
      const t = step / steps;
      const eased = t < 0.5 ? 2 * t * t : 1 - Math.pow(-2 * t + 2, 2) / 2;
      const x = startX + dx * eased + jitter(-0.5, 0.5);
      const y = startY + jitter(-0.7, 0.7);
      fire(document, "pointermove", x, y, 1);
      await sleep(jitter(10, 28));
    }
    await sleep(jitter(60, 140));
    fire(document, "pointerup", startX + dx, startY, 0);
    await sleep(jitter(180, 360));
    return true;
  }

  function readToken(selectors) {
    const field = firstMatch(selectors);
    if (!field) return { present: false, field: null, length: 0 };
    const value = typeof field.value === "string" ? field.value : (field.textContent || "");
    const trimmed = String(value || "").trim();
    return { present: trimmed.length > 0, field: describeElement(field), length: trimmed.length };
  }

  function setInputValue(input, value) {
    const proto = input.tagName === "TEXTAREA" ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    const descriptor = Object.getOwnPropertyDescriptor(proto, "value");
    if (descriptor && descriptor.set) descriptor.set.call(input, value);
    else input.value = value;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    input.dispatchEvent(new Event("change", { bubbles: true }));
    input.dispatchEvent(new KeyboardEvent("keyup", { bubbles: true, key: "Unidentified" }));
  }

  function sendMessage(message) {
    return new Promise((resolve) => {
      try {
        chrome.runtime.sendMessage(message, (reply) => {
          if (chrome.runtime.lastError) { resolve({ ok: false, error: chrome.runtime.lastError.message }); return; }
          resolve(reply || { ok: false, error: "no reply from the background service worker" });
        });
      } catch (error) { resolve({ ok: false, error: String(error) }); }
    });
  }

  function report(message) {
    try { chrome.runtime.sendMessage(message, () => void chrome.runtime.lastError); } catch (error) {}
  }

  async function fetchAsDataUrl(url) {
    if (!url) return null;
    if (url.startsWith("data:")) return url;
    const reply = await sendMessage({ type: "forge:fetch-image", url });
    return reply && reply.ok ? reply.dataUrl : null;
  }

  function backgroundUrl(el) {
    const style = getComputedStyle(el);
    const raw = (style && style.backgroundImage) || el.style.backgroundImage || "";
    const match = /url\(["']?([^"')]+)["']?\)/.exec(raw);
    return match ? match[1] : null;
  }

  async function elementImageUrl(el) {
    if (!el) return null;
    const tag = el.tagName ? el.tagName.toLowerCase() : "";
    if (tag === "img") return fetchAsDataUrl(el.currentSrc || el.src);
    const fromBackground = backgroundUrl(el);
    if (fromBackground) return fetchAsDataUrl(fromBackground);
    const nested = el.querySelector ? el.querySelector("img") : null;
    if (nested) return fetchAsDataUrl(nested.currentSrc || nested.src);
    return null;
  }

  function parseJsonObject(text) {
    const raw = String(text || "");
    for (let start = raw.indexOf("{"); start !== -1; start = raw.indexOf("{", start + 1)) {
      let depth = 0;
      for (let index = start; index < raw.length; index++) {
        const ch = raw[index];
        if (ch === "{") depth++;
        else if (ch === "}") {
          depth--;
          if (depth === 0) {
            try { return JSON.parse(raw.slice(start, index + 1)); } catch (error) { break; }
          }
        }
      }
    }
    return null;
  }

  function parseIndices(text, total) {
    const raw = String(text || "");
    const object = parseJsonObject(raw);
    let list = null;
    if (object && Array.isArray(object.indices)) list = object.indices;
    if (!list) {
      const array = /\[([0-9,\s]+)\]/.exec(raw);
      if (array) list = array[1].split(",").map((part) => Number(part.trim()));
    }
    if (!list) list = (raw.match(/-?[0-9]+/g) || []).map(Number);
    const seen = new Set();
    const out = [];
    for (const value of list) {
      const index = Number(value);
      if (Number.isInteger(index) && index >= 0 && index < total && !seen.has(index)) { seen.add(index); out.push(index); }
    }
    return out.sort((a, b) => a - b);
  }

  function parseFraction(text) {
    const raw = String(text || "");
    const object = parseJsonObject(raw);
    let value = object && typeof object.fraction === "number" ? object.fraction : NaN;
    if (!Number.isFinite(value)) {
      const match = /"fraction"\s*:\s*(-?[0-9.]+)|(-?[0-9.]+)\s*%/.exec(raw);
      if (match) value = match[1] !== undefined ? Number(match[1]) : Number(match[2]) / 100;
    }
    if (!Number.isFinite(value)) {
      const numbers = raw.match(/-?[0-9.]+/g) || [];
      value = numbers.length ? Number(numbers[0]) : NaN;
    }
    if (!Number.isFinite(value)) return null;
    if (value > 1 && value <= 100) value = value / 100;
    return Math.max(0, Math.min(1, value));
  }

  function parsePoints(text, limit) {
    const raw = String(text || "");
    const object = parseJsonObject(raw);
    let list = object && Array.isArray(object.points) ? object.points : null;
    if (!list) {
      const match = /\[\s*\[\s*-?[0-9.]+\s*,\s*-?[0-9.]+\s*\][^\]]*\]/.exec(raw);
      if (match) { try { list = JSON.parse(match[0]); } catch (error) { list = null; } }
    }
    if (!list) return [];
    const points = [];
    for (const entry of list) {
      if (!Array.isArray(entry) || entry.length < 2) continue;
      const x = Number(entry[0]);
      const y = Number(entry[1]);
      if (!Number.isFinite(x) || !Number.isFinite(y)) continue;
      points.push([x, y]);
      if (limit && points.length >= limit) break;
    }
    return points;
  }

  function parseAngle(text) {
    const raw = String(text || "");
    const object = parseJsonObject(raw);
    let value = object && typeof object.angle === "number" ? object.angle : NaN;
    if (!Number.isFinite(value)) {
      const match = /"angle"\s*:\s*(-?[0-9.]+)/.exec(raw);
      if (match) value = Number(match[1]);
    }
    if (!Number.isFinite(value)) {
      const numbers = raw.match(/-?[0-9.]+/g) || [];
      value = numbers.length ? Number(numbers[0]) : NaN;
    }
    return Number.isFinite(value) ? value : null;
  }

  function parseAnswer(text) {
    const raw = String(text || "").trim();
    if (!raw) return "";
    const object = parseJsonObject(raw);
    if (object && typeof object.answer === "string") return object.answer.trim();
    return raw.split(/\s+/)[0].replace(/^["'`]+|["'`]+$/g, "").trim();
  }

  function tileSelectorsFor(cfg) {
    return (cfg.selectors && cfg.selectors.tile) || [];
  }

  function detectLocal(cfg) {
    const selectors = cfg.selectors || {};
    const token = readToken(selectors.token_field);
    const tiles = allMatches(selectors.tile);
    const handle = firstMatch(selectors.slider_handle);
    const rotateHandle = firstMatch(selectors.rotate_handle);
    const audio = firstMatch(selectors.audio);
    const input = firstMatch(selectors.input);
    const image = firstMatch(selectors.image);
    const checkbox = firstMatch(selectors.checkbox);
    const family = cfg.family || "auto";
    let kind = "none";
    if (tiles.length) kind = "image_grid";
    else if (handle) kind = "slider";
    else if (rotateHandle) kind = "rotate";
    else if (audio) kind = "audio";
    else if (image && input) kind = "text";
    else if (checkbox) kind = "checkbox";
    else if (token.present) kind = "token";
    else if (image && (family === "image_point" || family === "click_order")) kind = "points";
    return {
      family,
      kind,
      tiles: tiles.length,
      token,
      checkbox: Boolean(checkbox),
      handle: Boolean(handle),
      input: Boolean(input),
      image: Boolean(image)
    };
  }

  async function askVision(prompt, images) {
    return sendMessage({ type: "forge:vision", prompt, images });
  }

  async function solveGrid(cfg) {
    const selectors = cfg.selectors || {};
    const maxRounds = Number(cfg.maxRounds) > 0 ? Number(cfg.maxRounds) : 10;
    for (let round = 1; round <= maxRounds; round++) {
      const tiles = allMatches(selectors.tile);
      if (!tiles.length) { await sleep(500); continue; }
      const promptEl = firstMatch(selectors.prompt);
      const prompt = promptEl ? (promptEl.innerText || promptEl.textContent || "").trim() : "";
      const images = [];
      for (const tile of tiles) {
        const url = await elementImageUrl(tile);
        if (url) images.push(url);
      }
      if (images.length !== tiles.length) {
        return { solved: false, error: "only " + images.length + " of " + tiles.length + " tile images could be read" };
      }
      const ask = "Solve this image-grid CAPTCHA. " + (prompt ? "Instruction: " + prompt + ". " : "") +
        "There are " + tiles.length + " tiles, numbered 0.." + (tiles.length - 1) + " in row-major order (left to right, top to bottom). " +
        "Reply with only a JSON object {\"indices\": [..]} listing every tile that matches the instruction. Reply with {\"indices\": []} when none match.";
      const reply = await askVision(ask, images);
      if (!reply || !reply.ok) return { solved: false, error: (reply && reply.error) || "vision request failed" };
      const indices = parseIndices(reply.text, tiles.length);
      if (!indices.length) return { solved: false, error: "vision reply named no tile: " + String(reply.text || "").slice(0, 160) };
      for (const index of indices) {
        await pointerClick(tiles[index]);
        await sleep(jitter(180, 420));
      }
      const verify = firstMatch(selectors.verify);
      if (verify) await pointerClick(verify);
      await sleep(jitter(900, 1600));
      if (!allMatches(selectors.tile).length) return { solved: true, rounds: round, clicked: indices };
      if (readToken(selectors.token_field).present) return { solved: true, rounds: round, clicked: indices };
    }
    return { solved: false, error: "no solve after " + maxRounds + " grid rounds" };
  }

  async function solveText(cfg) {
    const selectors = cfg.selectors || {};
    const image = firstMatch(selectors.image);
    if (!image) return { solved: false, error: "no challenge image found" };
    const url = await elementImageUrl(image);
    if (!url) return { solved: false, error: "could not read the challenge image" };
    const family = cfg.family || "image_text";
    const prompt = family === "numeric"
      ? "Read the digits in this CAPTCHA image. Reply with only the digits."
      : family === "math"
        ? "Solve the arithmetic expression shown in this CAPTCHA image. Reply with only the numeric result."
        : "Read the characters in this CAPTCHA image. Reply with only the characters, no quotes or explanation.";
    const reply = await askVision(prompt, [url]);
    if (!reply || !reply.ok) return { solved: false, error: (reply && reply.error) || "vision request failed" };
    const answer = parseAnswer(reply.text);
    if (!answer) return { solved: false, error: "vision reply was empty" };
    const input = firstMatch(selectors.input);
    if (!input) return { solved: false, error: "no answer input found" };
    setInputValue(input, answer);
    await sleep(jitter(120, 300));
    const submit = firstMatch(selectors.submit);
    if (submit) await pointerClick(submit);
    return { solved: true, answer };
  }

  async function solveSlider(cfg) {
    const selectors = cfg.selectors || {};
    const handle = firstMatch(selectors.slider_handle);
    const track = firstMatch(selectors.slider_track) || (handle && handle.parentElement);
    if (!handle || !track) return { solved: false, error: "no slider handle or track found" };
    const url = await elementImageUrl(track);
    if (!url) return { solved: false, error: "could not read the slider image" };
    const prompt = "This is a slide-to-fit CAPTCHA puzzle. The background has a gap and a puzzle piece sits on the slider. " +
      "Estimate where the puzzle piece's left edge must land, as a fraction of the image width from the left (0 = left edge, 1 = right edge). " +
      "Reply with only a JSON object {\"fraction\": 0.42}.";
    const reply = await askVision(prompt, [url]);
    if (!reply || !reply.ok) return { solved: false, error: (reply && reply.error) || "vision request failed" };
    const fraction = parseFraction(reply.text);
    if (fraction === null) return { solved: false, error: "vision reply had no fraction: " + String(reply.text || "").slice(0, 160) };
    const trackRect = track.getBoundingClientRect();
    const handleRect = handle.getBoundingClientRect();
    const travel = Math.max(0, trackRect.width - handleRect.width);
    const dx = Math.max(0, Math.min(travel, fraction * trackRect.width - handleRect.width / 2));
    await pointerDrag(handle, dx);
    await sleep(jitter(700, 1200));
    const verify = firstMatch(selectors.verify);
    if (verify) await pointerClick(verify);
    return { solved: true, fraction, dx: Math.round(dx) };
  }

  async function solvePoints(cfg) {
    const selectors = cfg.selectors || {};
    const image = firstMatch(selectors.image) || firstMatch(selectors.widget);
    if (!image) return { solved: false, error: "no point-selection image found" };
    const url = await elementImageUrl(image);
    if (!url) return { solved: false, error: "could not read the image" };
    const promptEl = firstMatch(selectors.prompt);
    const instruction = promptEl ? (promptEl.innerText || promptEl.textContent || "").trim() : "";
    const ordered = (cfg.family || "") === "click_order";
    const ask = "Solve this image CAPTCHA. " + (instruction ? "Instruction: " + instruction + ". " : "") +
      "Report every target point in the order the instruction asks for (row-major when it does not say), as coordinates on a 0-1000 normalized grid (x right, y down). " +
      "Reply with only a JSON object {\"points\": [[x, y], ...]}.";
    const reply = await askVision(ask, [url]);
    if (!reply || !reply.ok) return { solved: false, error: (reply && reply.error) || "vision request failed" };
    const points = parsePoints(reply.text, 12);
    if (!points.length) return { solved: false, error: "vision reply had no points: " + String(reply.text || "").slice(0, 160) };
    const rect = image.getBoundingClientRect();
    for (const [nx, ny] of points) {
      const x = rect.left + (nx / 1000) * rect.width;
      const y = rect.top + (ny / 1000) * rect.height;
      await clickAt(x, y);
      await sleep(jitter(220, 480));
    }
    const verify = firstMatch(selectors.verify);
    if (verify) await pointerClick(verify);
    return { solved: true, points: points.length, ordered };
  }

  async function solveRotate(cfg) {
    const selectors = cfg.selectors || {};
    const handle = firstMatch(selectors.rotate_handle);
    const image = firstMatch(selectors.image) || firstMatch(selectors.widget);
    if (!handle || !image) return { solved: false, error: "no rotate handle or image found" };
    const url = await elementImageUrl(image);
    if (!url) return { solved: false, error: "could not read the rotate image" };
    const prompt = "This CAPTCHA image must be rotated so the inner picture is upright. Estimate the clockwise rotation needed in degrees (-180..180). " +
      "Reply with only a JSON object {\"angle\": 45}.";
    const reply = await askVision(prompt, [url]);
    if (!reply || !reply.ok) return { solved: false, error: (reply && reply.error) || "vision request failed" };
    const angle = parseAngle(reply.text);
    if (angle === null) return { solved: false, error: "vision reply had no angle: " + String(reply.text || "").slice(0, 160) };
    const rect = handle.getBoundingClientRect();
    const radius = Math.max(rect.width, rect.height) / 2 + Math.max(40, rect.width);
    const arc = (angle / 360) * 2 * Math.PI * radius;
    await pointerDrag(handle, Math.max(-600, Math.min(600, arc)));
    await sleep(jitter(700, 1200));
    const verify = firstMatch(selectors.verify);
    if (verify) await pointerClick(verify);
    return { solved: true, angle };
  }

  async function solveAudio(cfg) {
    const selectors = cfg.selectors || {};
    const audio = firstMatch(selectors.audio);
    const input = firstMatch(selectors.input);
    if (!audio || !input) return { solved: false, error: "no audio element or answer input found" };
    const source = audio.currentSrc || audio.src || (audio.querySelector && (audio.querySelector("source") || {}).src);
    if (!source) return { solved: false, error: "audio element has no source" };
    const fetched = await sendMessage({ type: "forge:fetch-audio", url: source });
    if (!fetched || !fetched.ok) return { solved: false, error: (fetched && fetched.error) || "could not download the audio" };
    const reply = await sendMessage({ type: "forge:transcribe", audio: fetched.dataUrl });
    if (!reply || !reply.ok) return { solved: false, error: (reply && reply.error) || "transcription failed" };
    const answer = parseAnswer(reply.text);
    if (!answer) return { solved: false, error: "transcription was empty" };
    setInputValue(input, answer);
    await sleep(jitter(120, 300));
    const submit = firstMatch(selectors.submit);
    if (submit) await pointerClick(submit);
    return { solved: true, answer };
  }

  function familyAllows(cfg, kind) {
    const family = cfg.family || "auto";
    if (family === "auto") return true;
    const token = ["recaptcha_v2", "recaptcha_v3", "hcaptcha", "turnstile", "geetest", "funcaptcha"];
    if (token.includes(family)) return kind === "image_grid" || kind === "checkbox" || kind === "token" || kind === "points";
    if (family === "image_grid") return kind === "image_grid" || kind === "checkbox" || kind === "token";
    if (family === "image_text" || family === "numeric" || family === "math") return kind === "text" || kind === "token";
    if (family === "slider") return kind === "slider" || kind === "token";
    if (family === "rotate") return kind === "rotate" || kind === "token";
    if (family === "image_point" || family === "click_order") return kind === "points" || kind === "token";
    if (family === "audio") return kind === "audio" || kind === "token";
    return true;
  }

  async function solveLocal(cfg) {
    const selectors = cfg.selectors || {};
    const before = readToken(selectors.token_field);
    if (before.present) return { solved: true, already: true, kind: "token" };
    const view = detectLocal(cfg);
    if (!familyAllows(cfg, view.kind)) {
      return { solved: false, kind: view.kind, skipped: "kind " + view.kind + " is not handled by the " + cfg.family + " family" };
    }
    if (view.kind === "image_grid") return { ...(await solveGrid(cfg)), kind: "image_grid" };
    if (view.kind === "checkbox") {
      const checkbox = firstMatch(selectors.checkbox);
      await pointerClick(checkbox);
      return { solved: false, kind: "checkbox", clicked: describeElement(checkbox) };
    }
    if (view.kind === "slider") return { ...(await solveSlider(cfg)), kind: "slider" };
    if (view.kind === "rotate") return { ...(await solveRotate(cfg)), kind: "rotate" };
    if (view.kind === "audio") return { ...(await solveAudio(cfg)), kind: "audio" };
    if (view.kind === "text") return { ...(await solveText(cfg)), kind: "text" };
    if (view.kind === "points") return { ...(await solvePoints(cfg)), kind: "points" };
    return { solved: false, kind: "none" };
  }

  globalThis.__ucForge = { sleep, jitter, visible, firstMatch, allMatches, pointerClick, clickAt, pointerDrag, readToken, setInputValue, sendMessage, report, detectLocal, solveLocal, familyAllows, parseIndices, parseFraction, parsePoints, parseAngle, parseAnswer, tileSelectorsFor };
})();
"##;

/// Content script: runs in every frame, detects the challenge in its own
/// document and drives the solver engine, with a message API for the popup.
pub const CONTENT_JS: &str = r##"(() => {
  "use strict";
  const FORGE = globalThis.__ucForge;
  if (!FORGE) return;

  let settings = null;
  let busy = false;
  let lastSignature = "";

  function loadSettings(force) {
    if (settings && !force) return Promise.resolve(settings);
    return FORGE.sendMessage({ type: "forge:get-settings" }).then((reply) => {
      if (reply && reply.ok && reply.settings) settings = reply.settings;
      return settings;
    });
  }

  function signatureOf(view) {
    return [view.kind, view.tiles || 0, view.token && view.token.present ? 1 : 0, view.checkbox ? 1 : 0].join(":");
  }

  async function attempt(reason) {
    if (busy) return null;
    const cfg = await loadSettings(true);
    if (!cfg || !cfg.enabled) return null;
    if (reason === "auto" && !cfg.autoSolve) return null;
    busy = true;
    try {
      const view = FORGE.detectLocal(cfg);
      if (view.kind === "none" && !view.token.present) return null;
      if (reason === "auto" && view.kind === "none") return null;
      const signature = signatureOf(view);
      if (reason === "auto" && signature === lastSignature && !view.token.present) return null;
      lastSignature = signature;
      FORGE.report({ type: "forge:status", stage: "start", view, reason });
      const result = await FORGE.solveLocal(cfg);
      FORGE.report({ type: "forge:status", stage: "result", view, result, reason });
      return result;
    } catch (error) {
      FORGE.report({ type: "forge:status", stage: "error", view: null, error: String(error && error.stack ? error.stack : error), reason });
      return { solved: false, error: String(error) };
    } finally {
      busy = false;
    }
  }

  chrome.runtime.onMessage.addListener((message, sender, sendResponse) => {
    if (!message || typeof message !== "object") return undefined;
    if (message.type === "forge:detect") {
      loadSettings(true).then((cfg) => {
        sendResponse(cfg ? { ok: true, view: FORGE.detectLocal(cfg) } : { ok: false, error: "settings unavailable" });
      });
      return true;
    }
    if (message.type === "forge:solve") {
      attempt("manual").then((result) => sendResponse({ ok: true, result: result || { solved: false, kind: "none", skipped: "nothing to solve in this frame" } }));
      return true;
    }
    if (message.type === "forge:settings-changed") {
      loadSettings(true).then(() => sendResponse({ ok: true }));
      return true;
    }
    return undefined;
  });

  async function boot() {
    const cfg = await loadSettings();
    if (!cfg || !cfg.enabled || !cfg.autoSolve) return;
    await attempt("auto");
    let scheduled = false;
    const observer = new MutationObserver(() => {
      if (scheduled || busy) return;
      scheduled = true;
      setTimeout(() => { scheduled = false; attempt("auto"); }, 450);
    });
    try {
      observer.observe(document.documentElement || document, { childList: true, subtree: true, attributes: true, attributeFilter: ["style", "class", "src", "hidden"] });
    } catch (error) {}
    setInterval(() => { attempt("auto"); }, 4000);
  }

  boot();
})();
"##;

/// Background service worker template. `{{DEFAULTS}}` is replaced with the
/// JSON settings document the forge baked in.
pub const BACKGROUND_JS: &str = r##"(() => {
  "use strict";
  const FORGE_DEFAULTS = {{DEFAULTS}};

  const PROVIDERS = {
    openai: { baseUrl: "https://api.openai.com/v1", protocol: "openai" },
    openrouter: { baseUrl: "https://openrouter.ai/api/v1", protocol: "openai" },
    groq: { baseUrl: "https://api.groq.com/openai/v1", protocol: "openai" },
    together: { baseUrl: "https://api.together.xyz/v1", protocol: "openai" },
    deepseek: { baseUrl: "https://api.deepseek.com/v1", protocol: "openai" },
    xai: { baseUrl: "https://api.x.ai/v1", protocol: "openai" },
    mistral: { baseUrl: "https://api.mistral.ai/v1", protocol: "openai" },
    anthropic: { baseUrl: "https://api.anthropic.com/v1", protocol: "anthropic" },
    gemini: { baseUrl: "https://generativelanguage.googleapis.com/v1beta", protocol: "gemini" }
  };

  async function getSettings() {
    const stored = await chrome.storage.local.get(["forgeSettings"]);
    const saved = stored.forgeSettings || {};
    const selectors = { ...(FORGE_DEFAULTS.selectors || {}), ...(saved.selectors || {}) };
    return { ...FORGE_DEFAULTS, ...saved, selectors };
  }

  async function saveSettings(patch) {
    const current = await getSettings();
    const next = { ...current, ...(patch || {}) };
    if (patch && patch.selectors) next.selectors = { ...(current.selectors || {}), ...patch.selectors };
    await chrome.storage.local.set({ forgeSettings: next });
    return next;
  }

  async function getStats() {
    const stored = await chrome.storage.local.get(["forgeStats"]);
    return stored.forgeStats || { attempts: 0, solved: 0, failed: 0, lastStage: null, lastResult: null, lastView: null, updatedAt: null };
  }

  async function updateStats(message) {
    const stats = await getStats();
    if (message.stage === "start") {
      stats.attempts += 1;
      stats.lastView = message.view || null;
    } else if (message.stage === "result") {
      const result = message.result || {};
      if (result.solved) stats.solved += 1;
      else if (result.error) stats.failed += 1;
      stats.lastResult = result;
      stats.lastView = message.view || stats.lastView;
    } else if (message.stage === "error") {
      stats.failed += 1;
      stats.lastResult = { solved: false, error: message.error || "unknown error" };
    }
    stats.lastStage = message.stage;
    stats.updatedAt = new Date().toISOString();
    await chrome.storage.local.set({ forgeStats: stats });
    return stats;
  }

  function parseDataUrl(dataUrl) {
    const match = /^data:([^;,]+)?(?:;base64)?,(.*)$/s.exec(String(dataUrl || ""));
    if (!match) return null;
    return { mediaType: match[1] || "image/png", data: match[2] };
  }

  async function blobToDataUrl(blob) {
    const buffer = new Uint8Array(await blob.arrayBuffer());
    let binary = "";
    const chunk = 0x8000;
    for (let offset = 0; offset < buffer.length; offset += chunk) {
      binary += String.fromCharCode.apply(null, buffer.subarray(offset, offset + chunk));
    }
    return "data:" + (blob.type || "application/octet-stream") + ";base64," + btoa(binary);
  }

  function providerFor(settings) {
    const key = String(settings.provider || "openai").toLowerCase();
    const preset = PROVIDERS[key] || { baseUrl: "", protocol: "openai" };
    return {
      key,
      protocol: preset.protocol,
      baseUrl: String(settings.baseUrl || preset.baseUrl || "").replace(/\/+$/, ""),
      model: String(settings.model || "").trim(),
      apiKey: String(settings.apiKey || "").trim()
    };
  }

  async function callVision(settings, prompt, images) {
    const provider = providerFor(settings);
    if (!provider.baseUrl) return { ok: false, error: "no provider endpoint configured; set the base URL in the popup" };
    if (!provider.model) return { ok: false, error: "no model configured; set the vision model in the popup" };
    if (!provider.apiKey) return { ok: false, error: "no API key configured; set it in the popup" };
    const list = Array.isArray(images) ? images : [];
    try {
      if (provider.protocol === "anthropic") {
        const content = [];
        for (const image of list) {
          const parsed = parseDataUrl(image);
          if (parsed) content.push({ type: "image", source: { type: "base64", media_type: parsed.mediaType, data: parsed.data } });
        }
        content.push({ type: "text", text: prompt });
        const response = await fetch(provider.baseUrl + "/messages", {
          method: "POST",
          headers: { "content-type": "application/json", "x-api-key": provider.apiKey, "anthropic-version": "2023-06-01" },
          body: JSON.stringify({ model: provider.model, max_tokens: 512, temperature: 0, messages: [{ role: "user", content }] })
        });
        const body = await response.json();
        if (!response.ok) return { ok: false, error: "provider HTTP " + response.status + ": " + JSON.stringify(body).slice(0, 240) };
        const text = (body.content || []).filter((part) => part.type === "text").map((part) => part.text).join("\n");
        return { ok: true, text };
      }
      if (provider.protocol === "gemini") {
        const parts = [{ text: prompt }];
        for (const image of list) {
          const parsed = parseDataUrl(image);
          if (parsed) parts.push({ inline_data: { mime_type: parsed.mediaType, data: parsed.data } });
        }
        const url = provider.baseUrl + "/models/" + encodeURIComponent(provider.model) + ":generateContent?key=" + encodeURIComponent(provider.apiKey);
        const response = await fetch(url, {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ contents: [{ parts }], generationConfig: { temperature: 0 } })
        });
        const body = await response.json();
        if (!response.ok) return { ok: false, error: "provider HTTP " + response.status + ": " + JSON.stringify(body).slice(0, 240) };
        const candidate = (body.candidates || [])[0] || {};
        const text = (((candidate.content || {}).parts) || []).map((part) => part.text || "").join("\n");
        return { ok: true, text };
      }
      const content = [{ type: "text", text: prompt }];
      for (const image of list) content.push({ type: "image_url", image_url: { url: image } });
      const response = await fetch(provider.baseUrl + "/chat/completions", {
        method: "POST",
        headers: { "content-type": "application/json", authorization: "Bearer " + provider.apiKey },
        body: JSON.stringify({ model: provider.model, temperature: 0, messages: [{ role: "user", content }] })
      });
      const body = await response.json();
      if (!response.ok) return { ok: false, error: "provider HTTP " + response.status + ": " + JSON.stringify(body).slice(0, 240) };
      const message = (((body.choices || [])[0] || {}).message) || {};
      const text = typeof message.content === "string"
        ? message.content
        : Array.isArray(message.content)
          ? message.content.map((part) => part.text || "").join("\n")
          : "";
      return { ok: true, text };
    } catch (error) {
      return { ok: false, error: "vision request failed: " + String(error) };
    }
  }

  async function callTranscribe(settings, audioDataUrl) {
    const provider = providerFor(settings);
    if (provider.protocol !== "openai") return { ok: false, error: "audio transcription needs an OpenAI-compatible provider (openai, groq, together, ...)" };
    if (!provider.baseUrl) return { ok: false, error: "no provider endpoint configured" };
    if (!settings.audioModel) return { ok: false, error: "no audio model configured; set the transcription model in the popup" };
    if (!provider.apiKey) return { ok: false, error: "no API key configured" };
    try {
      const parsed = parseDataUrl(audioDataUrl);
      if (!parsed) return { ok: false, error: "audio data URL is malformed" };
      const binary = atob(parsed.data);
      const bytes = new Uint8Array(binary.length);
      for (let index = 0; index < binary.length; index++) bytes[index] = binary.charCodeAt(index);
      const form = new FormData();
      form.append("model", settings.audioModel);
      form.append("file", new Blob([bytes], { type: parsed.mediaType }), "captcha" + (parsed.mediaType.includes("wav") ? ".wav" : ".mp3"));
      const response = await fetch(provider.baseUrl + "/audio/transcriptions", {
        method: "POST",
        headers: { authorization: "Bearer " + provider.apiKey },
        body: form
      });
      const body = await response.json();
      if (!response.ok) return { ok: false, error: "provider HTTP " + response.status + ": " + JSON.stringify(body).slice(0, 240) };
      return { ok: true, text: String(body.text || "") };
    } catch (error) {
      return { ok: false, error: "transcription failed: " + String(error) };
    }
  }

  const imageCache = new Map();

  async function fetchImage(url) {
    if (imageCache.has(url)) return imageCache.get(url);
    try {
      const response = await fetch(url, { credentials: "omit" });
      if (!response.ok) return { ok: false, error: "image HTTP " + response.status };
      const dataUrl = await blobToDataUrl(await response.blob());
      if (imageCache.size > 64) imageCache.clear();
      imageCache.set(url, { ok: true, dataUrl });
      return { ok: true, dataUrl };
    } catch (error) {
      return { ok: false, error: "image fetch failed: " + String(error) };
    }
  }

  chrome.runtime.onInstalled.addListener(async () => {
    const current = await getSettings();
    await chrome.storage.local.set({ forgeSettings: current });
    const stats = await getStats();
    if (!stats.updatedAt) await chrome.storage.local.set({ forgeStats: stats });
  });

  chrome.runtime.onMessage.addListener((message, sender, sendResponse) => {
    if (!message || typeof message !== "object") return undefined;
    if (message.type === "forge:get-settings") {
      getSettings().then((settings) => sendResponse({ ok: true, settings }));
      return true;
    }
    if (message.type === "forge:save-settings") {
      saveSettings(message.settings).then((settings) => sendResponse({ ok: true, settings }));
      return true;
    }
    if (message.type === "forge:stats") {
      getStats().then((stats) => sendResponse({ ok: true, stats }));
      return true;
    }
    if (message.type === "forge:status") {
      updateStats(message).then((stats) => sendResponse({ ok: true, stats }));
      return true;
    }
    if (message.type === "forge:fetch-image") {
      fetchImage(message.url).then(sendResponse);
      return true;
    }
    if (message.type === "forge:fetch-audio") {
      fetchImage(message.url).then((reply) => {
        if (!reply.ok) { sendResponse(reply); return; }
        sendResponse({ ok: true, dataUrl: reply.dataUrl });
      });
      return true;
    }
    if (message.type === "forge:vision") {
      getSettings().then((settings) => callVision(settings, message.prompt, message.images)).then(sendResponse);
      return true;
    }
    if (message.type === "forge:transcribe") {
      getSettings().then((settings) => callTranscribe(settings, message.audio)).then(sendResponse);
      return true;
    }
    return undefined;
  });
})();
"##;

pub const POPUP_CSS: &str = r##":root { color-scheme: dark; }
* { box-sizing: border-box; }
body { margin: 0; width: 340px; font: 13px/1.45 system-ui, -apple-system, "Segoe UI", sans-serif; background: #0f172a; color: #e2e8f0; }
header { padding: 14px 16px 10px; border-bottom: 1px solid #1e293b; }
header h1 { margin: 0; font-size: 15px; font-weight: 650; color: #f8fafc; }
header p { margin: 2px 0 0; font-size: 11px; color: #94a3b8; }
main { padding: 12px 16px 16px; display: grid; gap: 10px; }
label { display: grid; gap: 4px; font-size: 12px; color: #cbd5e1; }
label.inline { display: flex; align-items: center; gap: 8px; }
input[type="text"], input[type="password"], input[type="number"], select { width: 100%; padding: 7px 9px; border-radius: 7px; border: 1px solid #334155; background: #1e293b; color: #f1f5f9; font: inherit; }
input:focus, select:focus { outline: 2px solid #10b981; outline-offset: 1px; }
.row { display: grid; grid-template-columns: 1fr 1fr; gap: 8px; }
.actions { display: flex; gap: 8px; }
button { flex: 1; padding: 8px 10px; border-radius: 7px; border: 1px solid #10b981; background: #065f46; color: #ecfdf5; font: inherit; font-weight: 600; cursor: pointer; }
button.secondary { border-color: #334155; background: #1e293b; color: #cbd5e1; }
button:hover { filter: brightness(1.12); }
.status { padding: 8px 10px; border-radius: 7px; background: #1e293b; border: 1px solid #334155; font-size: 11px; color: #cbd5e1; white-space: pre-wrap; word-break: break-word; max-height: 130px; overflow: auto; }
.hint { font-size: 10px; color: #64748b; }
"##;

/// Popup markup template. `{{TITLE}}`, `{{SUBTITLE}}` and `{{FAMILY}}` are
/// replaced with the forged extension's values.
pub const POPUP_HTML: &str = r##"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>{{TITLE}}</title>
  <link rel="stylesheet" href="popup.css" />
</head>
<body>
  <header>
    <h1>{{TITLE}}</h1>
    <p>{{SUBTITLE}} · family <code>{{FAMILY}}</code> · v{{VERSION}}</p>
  </header>
  <main>
    <label class="inline"><input id="enabled" type="checkbox" /> Enabled</label>
    <label class="inline"><input id="autoSolve" type="checkbox" /> Solve automatically when a challenge appears</label>
    <div class="row">
      <label>Provider
        <select id="provider">
          <option value="openai">openai</option>
          <option value="openrouter">openrouter</option>
          <option value="groq">groq</option>
          <option value="together">together</option>
          <option value="deepseek">deepseek</option>
          <option value="xai">xai</option>
          <option value="mistral">mistral</option>
          <option value="anthropic">anthropic</option>
          <option value="gemini">gemini</option>
        </select>
      </label>
      <label>Max rounds
        <input id="maxRounds" type="number" min="1" max="50" step="1" />
      </label>
    </div>
    <label>Base URL <span class="hint">(blank = provider default)</span>
      <input id="baseUrl" type="text" placeholder="https://api.openai.com/v1" spellcheck="false" />
    </label>
    <label>Vision model
      <input id="model" type="text" placeholder="the model id your provider serves today" spellcheck="false" />
    </label>
    <label>API key
      <input id="apiKey" type="password" placeholder="stored in chrome.storage.local only" spellcheck="false" autocomplete="off" />
    </label>
    <label>Transcription model <span class="hint">(audio CAPTCHAs, OpenAI-compatible providers)</span>
      <input id="audioModel" type="text" placeholder="the speech-to-text model your provider serves" spellcheck="false" />
    </label>
    <div class="actions">
      <button id="solve" type="button">Solve now</button>
      <button id="detect" type="button" class="secondary">Detect</button>
    </div>
    <div id="status" class="status">Loading…</div>
  </main>
  <script src="popup.js"></script>
</body>
</html>
"##;

pub const POPUP_JS: &str = r##"(() => {
  "use strict";
  const $ = (id) => document.getElementById(id);
  const fields = ["enabled", "autoSolve", "provider", "maxRounds", "baseUrl", "model", "apiKey", "audioModel"];
  let settings = null;

  function send(message) {
    return new Promise((resolve) => {
      chrome.runtime.sendMessage(message, (reply) => {
        if (chrome.runtime.lastError) { resolve({ ok: false, error: chrome.runtime.lastError.message }); return; }
        resolve(reply || { ok: false, error: "no reply" });
      });
    });
  }

  function show(text) { $("status").textContent = text; }

  function renderSettings() {
    if (!settings) return;
    for (const field of fields) {
      const el = $(field);
      if (!el) continue;
      if (el.type === "checkbox") el.checked = Boolean(settings[field]);
      else el.value = settings[field] === undefined || settings[field] === null ? "" : String(settings[field]);
    }
  }

  function collect() {
    const patch = {};
    for (const field of fields) {
      const el = $(field);
      if (!el) continue;
      if (el.type === "checkbox") patch[field] = el.checked;
      else if (el.type === "number") patch[field] = Number(el.value) || 0;
      else patch[field] = el.value;
    }
    return patch;
  }

  async function persist() {
    const reply = await send({ type: "forge:save-settings", settings: collect() });
    if (reply.ok) {
      settings = reply.settings;
      renderSettings();
      const tabs = await chrome.tabs.query({ active: true, currentWindow: true });
      if (tabs[0] && tabs[0].id !== undefined) chrome.tabs.sendMessage(tabs[0].id, { type: "forge:settings-changed" }, () => void chrome.runtime.lastError);
    } else {
      show("Could not save settings: " + reply.error);
    }
  }

  async function refreshStatus() {
    const reply = await send({ type: "forge:stats" });
    if (!reply.ok) { show("Stats unavailable: " + reply.error); return; }
    const stats = reply.stats;
    const lines = [
      "Attempts: " + stats.attempts + " · solved: " + stats.solved + " · failed: " + stats.failed,
      "Last stage: " + (stats.lastStage || "none") + (stats.updatedAt ? " at " + stats.updatedAt : ""),
      "Last result: " + JSON.stringify(stats.lastResult || null)
    ];
    show(lines.join("\n"));
  }

  async function withActiveTab(message) {
    const tabs = await chrome.tabs.query({ active: true, currentWindow: true });
    const tab = tabs[0];
    if (!tab || tab.id === undefined) return { ok: false, error: "no active tab" };
    return new Promise((resolve) => {
      chrome.tabs.sendMessage(tab.id, message, (reply) => {
        if (chrome.runtime.lastError) { resolve({ ok: false, error: chrome.runtime.lastError.message }); return; }
        resolve(reply || { ok: false, error: "no reply from the page" });
      });
    });
  }

  async function init() {
    const reply = await send({ type: "forge:get-settings" });
    if (reply.ok) { settings = reply.settings; renderSettings(); }
    for (const field of fields) {
      const el = $(field);
      if (el) el.addEventListener("change", persist);
    }
    $("solve").addEventListener("click", async () => {
      show("Solving in the active tab…");
      const result = await withActiveTab({ type: "forge:solve" });
      show(result.ok ? "Result: " + JSON.stringify(result.result) : "Solve failed: " + result.error);
      refreshStatus();
    });
    $("detect").addEventListener("click", async () => {
      const result = await withActiveTab({ type: "forge:detect" });
      show(result.ok ? "Detected: " + JSON.stringify(result.view) : "Detect failed: " + result.error);
    });
    await refreshStatus();
    setInterval(refreshStatus, 2000);
  }

  init();
})();
"##;
