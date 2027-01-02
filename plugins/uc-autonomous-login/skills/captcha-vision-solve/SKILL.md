---
name: captcha-vision-solve
description: "Invoke this skill when an image-grid CAPTCHA blocks an authorized engagement and the installed solver extension did not produce a token: reCAPTCHA v2 or enterprise image challenges, hCaptcha image challenges, or any widget that asks you to select tiles. Drive the widget with screenshots and coordinate clicks, read the result from the DOM, and report honestly when the family is not solvable this way."
metadata:
  mcps: uc
---

# CAPTCHA vision solve (image grids, no solver API)

Under an **authorized** engagement, clear an image-grid CAPTCHA by looking at it. The
agent's own vision model classifies the tiles; `mcp_uc_interact_human` clicks them by
absolute coordinate. No solver API, no credits, no third-party service.

## What this skill does not solve

Read this before spending a single tool call.

| Challenge family | Solvable here? | Why |
| --- | --- | --- |
| reCAPTCHA v2 / enterprise image grid | Yes | A perceptual puzzle: the answer is in the pixels. |
| hCaptcha image grid | Yes | Same. |
| Any "select all images with X" widget | Yes | Same. |
| **Cloudflare managed challenge** | **No** | No puzzle is shown. The decision is made from IP reputation, TLS and browser fingerprint, and a proof-of-work token. |
| **Cloudflare Turnstile** | **No** | Same. An invisible widget issues a token or it does not. |
| reCAPTCHA v3 | **No** | Score-only, no interaction surface. |

If the page is showing "Just a moment…" or "Verifying you are human", stop. There is
nothing to look at, and no amount of vision work changes the outcome. The blocker is the
egress ASN; report it and move on. `mcp_uc_resolve_challenge` returns a `hint` saying so.

## Prerequisites

1. `mcp_uc_list_solvers` first. If a solver covers the family, use `mcp_uc_resolve_challenge`
   - an extension that works is faster and cheaper than this playbook. Come here only when
   it returns `resolved: false` (or an extension step with `token_present: false`).
2. A vision-capable model in the loop. This skill is instructions for the agent, not a
   program; the classification step is a model call, not a tool call.
3. A headful session. `mcp_uc_browser_launch` with `headless_mode: false` - the widget
   renders differently headless and the coordinate mapping is less reliable.

## Why the obvious approach fails

Three structural problems, each of which costs a full attempt if you rediscover it:

1. **Cross-origin iframes hide the elements.** The widget renders inside an iframe, so
   `mcp_uc_locate_element` can report the frame but selector-based clicking cannot reach
   a cross-origin frame, and the accessibility tree reports the contents as ignored with
   no usable handles. Do not try to click tiles by selector. Click by **absolute
   coordinate** instead - a coordinate click is a real mouse event at a screen position
   and crosses the iframe boundary without needing a handle.
2. **The timer is short.** reCAPTCHA gives roughly two minutes. Every screenshot and model
   call costs seconds. Never screenshot tiles one at a time; capture the grid once.
3. **The tiles are small.** At native size a 3×3 grid is about 100 px per tile, which is
   where vision models start confusing buses with cars. Capture at the largest scale the
   viewport allows before classifying.

## The flow

### Round 1 - open the challenge

Click the checkbox, then screenshot. The checkbox is usually reachable by selector on the
host page (`#recaptcha-anchor` is inside the iframe, so use the visible anchor area by
coordinate if the selector does not resolve).

```
mcp_uc_screenshot          → confirm the checkbox is visible and get its position
mcp_uc_interact_human      → action: click, target_x/target_y at the checkbox centre
mcp_uc_screenshot          → the grid should now be showing
```

If no grid appears, the widget passed silently. Go to Round 5.

### Round 2 - read the prompt and the grid size

One screenshot gives you both. Read the instruction text ("Select all images with traffic
lights") and count the tiles: 9 means 3×3, 16 means 4×4.

Record the grid's bounding box in the same screenshot - the pixel coordinates of the
top-left tile and the tile pitch. You need these to convert a tile index into a click
coordinate, and recomputing them later costs another screenshot.

### Round 3 - classify

Send the screenshot and the instruction text to the vision model and ask for tile indices
only, in a fixed format:

```
MATCHES: 3, 5, 8
```

Ask for indices, not descriptions. A model that narrates the scene burns the timer.

For a 4×4 grid, split the grid into four row images and classify them in parallel. Sixteen
tiles in one image is past the point where the model is reliable, and four parallel calls
finish faster than one careful sequential pass.

### Round 4 - click and verify

Convert each index to a centre coordinate and click it. Then click verify. Do this in as
few calls as the tool allows; every extra round trip is timer you do not get back.

```
mcp_uc_interact_human  → click tile 3 centre
mcp_uc_interact_human  → click tile 5 centre
mcp_uc_interact_human  → click tile 8 centre
mcp_uc_interact_human  → click the verify button
```

### Round 5 - read the result

`mcp_uc_resolve_challenge` returns `resolved`, `resolved_by`, and a `steps` array.
Read those fields rather than assuming a state name:

| Result | Signal | Action |
| --- | --- | --- |
| solved | `resolved: true`, `resolved_by` is `in_browser`, `extension`, or `provider_api`, and the step reports `token_present: true` | Done. Continue the task. |
| typed, unverified | `resolved: true`, `resolved_by: "ocr"`, `verified: false` | The answer was typed and submitted; compare the page to confirm the target accepted it. |
| widget still showing | `resolved: false` and the extension step has `cleared: false`, `token_present: false`, `widget_present: true` | Screenshot the widget. If only the selected tiles were replaced, re-classify **only** the replaced tiles; if an incorrect-response, select-more, expired, or error message is visible, act on that message (Round 2, Round 3, Round 1, or reload). |
| path unavailable | a step carries `error` (for example no loaded extension, missing secrets, or no API key) or `hint` | Fix that path or try the next one; do not report a solve. |

The `new images` case is the one that wastes attempts. The widget replaces only the tiles
you selected and asks about those. Restarting the whole challenge there throws away a
correct answer.

`steps` records each path that ran (`in_browser`, `ocr`, `extension`,
`claude_proxy_bridge`, `provider_api`) with its own fields, so read the step that
actually produced the token instead of the top-level boolean alone.

## Text-image CAPTCHA, OCR misreads, and submit ownership

A distorted text CAPTCHA next to a login form follows the same evidence-first
discipline as an image grid, with four extra checks:

1. **Stage first.** Call `mcp_uc_capture_page_evidence` and read
   `challenge_stage.stage`. `inline_form_captcha` means the CAPTCHA belongs to
   the login form: type the username and password first, then solve the image,
   then submit. Do not run a page-challenge solve before the form is filled.
2. **Read once, answer once.** Screenshot the CAPTCHA image at the largest
   viewport scale available and read the characters in one pass. If the image
   is distorted or the reading is uncertain, do not guess repeatedly against
   the same image.
3. **Detect no-reading and rejection.** Treat an empty OCR reading as
   `ocr_unreadable`: reload the login page for a fresh image and retry up to
   the route's `attempts` cap. Match the site's rejection text against the
   configured `retry_text` markers (for example incorrect/invalid/wrong/
   captcha was incorrect); on a match, reload for a fresh challenge and retry
   instead of resubmitting the same answer. Record every attempt, reading, and
   marker in the report.
4. **Check submit ownership.** OCR paths may type the answer and click the
   form's submit control themselves; extension paths may only fill the answer
   field. Inspect the last solver step's `submitted` flag. Click the form's
   submit control only when the solver did not submit, then capture evidence
   again and check for a post-submit challenge before evaluating login success.

After the challenge clears, still verify the login outcome on the official
domain with multiple signals and configured `failure_url_contains`/`failure_text`
markers. A cleared CAPTCHA is not proof that the credentials were accepted.

## Reporting

A cleared CAPTCHA is not a finding. Record it as an obstacle overcome, with the family,
`challenge_stage`, the number of attempts (including reloads after no reading or rejection),
the rejection markers observed, whether the solver or the route clicked submit, and whether
a solver extension or this playbook produced the token. If the family is one of the
unsolvable ones above, record that too - an honest "blocked by managed challenge, egress ASN
is the deciding variable" is worth more than a fabricated success, and it tells the operator
exactly what to change.

Never report a token you did not observe in the response field.
