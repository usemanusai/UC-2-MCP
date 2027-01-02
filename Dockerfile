# syntax=docker/dockerfile:1
#
# Container image for the uc-mcp server, for ARTEX-RAVERSE task-scoped stdio MCP.
#
# ARTEX runs a stdio MCP server inside a per-task container whose entrypoint is
# `artex-mcp-bridge`. The image therefore has to derive from ARTEX's own MCP
# runtime target, which supplies the bridge and the exec wrapper, and then add
# Chrome plus the uc-mcp binary.
#
# Build the base first, from the ARTEX-RAVERSE checkout:
#
#   docker build -f Dockerfile.mcp-rea --target runtime -t artex-mcp-runtime:local .
#
# Then build this image from a checkout that has the UC-2 submodule populated:
#
#   git clone --recurse-submodules https://github.com/usemanusai/UC-2-MCP.git
#   docker build -t artex-mcp-uc:local .
#
# See docs/artex-deployment.md for the runner profile and registration.

ARG ARTEX_MCP_RUNTIME=artex-mcp-runtime:local

# ---------------------------------------------------------------------------
# Build the server binary.
# ---------------------------------------------------------------------------
FROM rust:1.100.1-bookworm AS build

WORKDIR /src

# rusqlite bundles SQLite and tree-sitter builds C sources, so a C toolchain and
# cmake are required. They stay in this stage.
RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential cmake pkg-config \
    && rm -rf /var/lib/apt/lists/*

# The UC-2 engine is a git submodule; the build context must have it populated.
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates ./crates
COPY vendor ./vendor
# The forge embeds the skills/*/SKILL.md files (the trigger serves them), so
# the skills tree has to be in the build context and is not dockerignored.
COPY skills ./skills

RUN cargo build --release -p uc-mcp \
    && strip target/release/uc-mcp

# ---------------------------------------------------------------------------
# Runtime: ARTEX's MCP base plus Chrome and the server.
# ---------------------------------------------------------------------------
FROM ${ARTEX_MCP_RUNTIME} AS runtime

USER root

# Google Chrome from Google's own repository, so every shared library it needs
# is resolved by the package rather than guessed at here. `xvfb` supplies the
# window server a headful Chrome needs: Cloudflare's managed challenge clears
# for a headful browser and never clears for `--headless=new`. `xdotool`
# supplies XTest pointer input for the slider driver.
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl gnupg xvfb xdotool \
    && install -d -m 0755 /usr/share/keyrings \
    && curl -fsSL https://dl.google.com/linux/linux_signing_key.pub \
        | gpg --dearmor -o /usr/share/keyrings/google-chrome.gpg \
    && printf 'deb [arch=%s signed-by=/usr/share/keyrings/google-chrome.gpg] http://dl.google.com/linux/chrome/deb/ stable main\n' \
        "$(dpkg --print-architecture)" > /etc/apt/sources.list.d/google-chrome.list \
    && apt-get update \
    && apt-get install -y --no-install-recommends google-chrome-stable \
    && rm -rf /var/lib/apt/lists/*

# The server binary lives in the image, never in a writable task directory.
COPY --from=build /src/target/release/uc-mcp /usr/local/bin/uc-mcp

# The local OCR tier is a Python child process. It is opt-in because ONNX
# Runtime and the PP-OCRv6 models add a few hundred megabytes to an image that
# already carries Chrome, and a deployment that never meets a text CAPTCHA
# should not pay for it. Build with --build-arg UC_OCR_DEPS=1 to include it.
ARG UC_OCR_DEPS=0
COPY vendor/UC-2/requirements-ocr.txt /opt/uc-ocr/requirements-ocr.txt
COPY vendor/UC-2/ai_captcha /opt/uc-ocr/ai_captcha
# `onnxruntime` is installed alongside the requirements file because rapidocr
# 3.10 does not declare it: the wheel lists opencv, Pillow, Shapely and friends
# but leaves the inference engine to the caller, so `pip install rapidocr` alone
# yields a package whose every detection raises "onnxruntime is not installed".
RUN if [ "$UC_OCR_DEPS" = "1" ]; then \
        apt-get update \
        && apt-get install -y --no-install-recommends python3 python3-pip python3-venv \
        && python3 -m venv /opt/uc-ocr/venv \
        && /opt/uc-ocr/venv/bin/pip install --no-cache-dir -r /opt/uc-ocr/requirements-ocr.txt onnxruntime \
        && rm -rf /var/lib/apt/lists/*; \
    fi

# The tier's default command is `python -m ai_captcha.ocr_cli`, so the venv has
# to be on PATH and the UC-2 Python package importable.
ENV PATH=/opt/uc-ocr/venv/bin:$PATH \
    PYTHONPATH=/opt/uc-ocr

# The unpacked inpainting slider solver ships with the image: the built-in
# catalogue points at /opt/uc-extensions/inpainting_slider, so the slider
# family needs no download and no mount. UC_INPAINTING_SLIDER_EXTENSION_DIR
# overrides the path on a checkout.
COPY vendor/UC-2/chrome_extensions/inpainting_slider /opt/uc-extensions/inpainting_slider

# ARTEX runs MCP containers as 10001:10001 with a read-only rootfs. Chrome needs
# a writable home for its crash database; /home/exec is the tmpfs ARTEX mounts
# for exactly this.
ENV HOME=/home/exec \
    UC_MCP_PROFILE_ROOT=/workspace/.uc-mcp/profiles \
    UC_MCP_TELEMETRY_DB=/workspace/.uc-mcp/telemetry.sqlite \
    RUST_LOG=info
# The forge workspaces default to the profile root's parent (UC_MCP_FORGE_ROOT
# overrides them): /workspace/.uc-mcp/uc-mcp-forge under the task's writable
# /workspace. Catalogue registration writes only where registry_dir or
# registry_index points, so mount a checkout or copy the record out to open
# the uc-solver-registry pull request.

USER 10001:10001
WORKDIR /workspace

# The bridge supplies the entrypoint; this is only the default for a manual run.
ENTRYPOINT ["/usr/local/bin/uc-mcp", "--transport", "stdio"]
