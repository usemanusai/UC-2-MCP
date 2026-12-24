# Releasing uc-mcp

A release is a tag. Pushing `v<major>.<minor>.<patch>` runs
`.github/workflows/release.yml`, which verifies the tree, builds the container
image, publishes it to GHCR, and records the digest on the GitHub release.

## Cutting a release

```sh
git checkout main
git pull --ff-only
git tag -a v1.0.0 -m "v1.0.0"
git push origin v1.0.0
```

The workflow does the rest:

1. **verify** — `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`.
2. **publish** — builds the ARTEX-RAVERSE MCP runtime base from the commit in
   `ARTEX_RAVERSE_REF`, builds this image on top of it, pushes
   `ghcr.io/usemanusai/uc-2-mcp` with `1.0.0`, `1.0`, `1`, and `latest` tags.
3. Creates the GitHub release with generated notes and the image digest.

Re-running a release for an existing tag is safe: `workflow_dispatch` takes the
tag as an input and republishes the same digests.

## What the version means

The crate version in `Cargo.toml` is not the release version; the tag is. Bump
the crate version only when the change warrants it, and keep the tag as the
single source of truth for what shipped.

## Bumping the ARTEX base

`ARTEX_RAVERSE_REF` in the workflow pins the base image. The base carries
`artex-mcp-bridge`, which is the process the server talks to, so a base bump is
a compatibility change:

1. Build and test against the new commit locally (`docs/artex-deployment.md`,
   section 1).
2. Update `ARTEX_RAVERSE_REF`.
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

CI runs the unit tests, the MCP conformance smoke test, a headless browser
end-to-end pass, and the solver-extension end-to-end pass (which downloads the
Raptor Turnstile and Captcha Helper packages from the Chrome Web Store). It does
not exercise:

- a real ARTEX task container (the bridge, the egress proxy, the read-only
  rootfs),
- the solver extensions against a live CAPTCHA on a target site,
- the hosted `rea-extractor` archive, which `mcp_uc_seed_session` downloads from
  the solver registry and verifies against its pinned SHA-256 (a `local` record
  still resolves from `UC_REA_EXTENSION_DIR`, default
  `C:\Users\<user>\.mcp\rea-chrome-extension`), so a failed install silently
  loses the fourth locator tier and the live-selector bridge,
- a Cloudflare managed challenge, which needs a headful browser.

Run those against the test lab before tagging a release that touches the
browser, challenge, or solver paths. `docs/artex-deployment.md` has the setup.
