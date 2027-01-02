# Releasing uc-mcp

A release is a tag. Pushing `v<major>.<minor>.<patch>` runs
`.github/workflows/release.yml`, which verifies the tree, builds the container
image, publishes it to GHCR, and records the digest on the GitHub release.

## Cutting a release

```sh
git checkout main
git pull --ff-only
git tag -a v2.0.0 -m "v2.0.0"
git push origin v2.0.0
```

The tag must match the `uc-mcp` crate version in `Cargo.toml`
(`[workspace.package] version`); the verify job fails when they differ.

The workflow does the rest:

1. **verify** - checks the tag against the crate version, then runs
   `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, the egress
   bridge Python tests, the STDIO conformance smoke test, the HTTP transport and
   CLI checks, the browser end-to-end pass, and the solver-extension end-to-end
   pass.
2. **publish** - builds the ARTEX-RAVERSE MCP runtime base from the commit in
   `ARTEX_RAVERSE_REF`, builds this image on top of it with `UC_OCR_DEPS=1`,
   pushes `ghcr.io/usemanusai/uc-2-mcp` with the version, `major.minor`,
   `major`, and `latest` tags (for `v2.0.0`: `2.0.0`, `2.0`, `2`, `latest`).
3. Creates the GitHub release with generated notes and the image digest.

Re-running a release for an existing tag with `workflow_dispatch` checks out the
tag input, rebuilds the image, and publishes a fresh digest. Pin the digest
recorded on the release you deploy; a re-run does not reproduce the earlier
digest byte for byte.

## What the version means

The tag and the `uc-mcp` crate version must agree. `SERVER_VERSION` and the
`--version` output report the crate version, so bump `Cargo.toml` before
tagging. The tag is what names the release; the crate version is what the
running server reports.

## Bumping the ARTEX base

`ARTEX_RAVERSE_REF` in the workflow pins the base image. The base carries
`artex-mcp-bridge`, which is the process the server talks to, so a base bump is
a compatibility change:

1. Build and test against the new commit locally (`docs/artex-deployment.md`,
   section 1).
2. Update `ARTEX_RAVERSE_REF` to the full 40-character commit SHA; a short SHA
   is not a fetchable ref for `actions/checkout`.
3. Note the bump in the release notes.

## Verifying a published image

```sh
docker pull ghcr.io/usemanusai/uc-2-mcp@sha256:<digest>
docker run --rm --entrypoint /usr/local/bin/uc-mcp \
  ghcr.io/usemanusai/uc-2-mcp@sha256:<digest> --version
```

Then follow `docs/artex-deployment.md` section 6 to confirm the container wiring
inside a real task.

## Pre-release checks that CI does not cover

CI runs the unit tests, the egress bridge Python tests, the MCP conformance
smoke test, the HTTP transport and CLI checks, a headless browser end-to-end
pass, the solver-extension end-to-end pass (which downloads the Raptor reCAPTCHA,
NoneCap hCaptcha, Raptor Turnstile and Captcha Helper packages from the Chrome
Web Store), and a container image
build with the OCR tier. It does not exercise:

- a real ARTEX task container (the bridge, the egress proxy, the read-only
  rootfs),
- the solver extensions against a live CAPTCHA on a target site, including a live
  inpainting slider challenge or XTest pointer input (which needs a headful
  browser with `xdotool` and a live slider widget),
- the hosted `rea-extractor` archive, which `mcp_uc_seed_session` downloads from
  the solver registry and verifies against its pinned SHA-256 (a `local` record
  still resolves from `UC_REA_EXTENSION_DIR`, default
  `C:\Users\<user>\.mcp\rea-chrome-extension`), so a failed install silently
  loses the fourth locator tier and the live-selector bridge,
- a Cloudflare managed challenge, which needs a headful browser.

Run those against the test lab before tagging a release that touches the
browser, challenge, or solver paths. `docs/artex-deployment.md` has the setup.
