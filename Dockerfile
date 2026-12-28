# syntax=docker/dockerfile:1
#
# Myrlet V1 (0.1.0) runtime images. Source and prebuilt binary stages feed three published targets
# that map 1:1 to `ghcr.io/myrlet/{hub,worker,myrlet}`. PR CI builds each target
# and runs a host-side runtime smoke test before the change can be merged:
#
#   docker build --target hub    -t myrlet/hub:0.1.0 .
#   docker build --target worker -t myrlet/worker:0.1.0 .
#   docker build --target myrlet -t myrlet/myrlet:0.1.0 .
#
#   hub    Hub only, plus the built-in Web UI (embedded at compile time) and the
#          `myrlet` CLI for Owner Agents.
#   worker Worker only (`worker.yaml` + paired credentials are mounted in),
#          plus `myrlet-shim` for per-Task interactive Harness control and the
#          `myrlet` CLI so in-container harnesses can act on Tasks.
#   myrlet All-in-One image for local machine / homelab use: Hub + Web UI + an
#          auto-paired local Worker, `myrlet-shim`, supervised by
#          `docker/myrlet-start.sh`.
#
# `myrlet` is the last stage, so a plain `docker build .` produces the local
# all-in-one image. Runtime images hold only the release binaries,
# `ca-certificates`, and a private `MYRLET_HOME`: no Python, no toolchain, no dev
# tools, and no demo fixtures. Hub-serving targets probe `GET /v1/health` with a
# dependency-free Bash `/dev/tcp` healthcheck; the Worker has no local listener
# and reports readiness through Hub `online`/`approval` state instead.

# CI can select the prebuilt-binaries stage to reuse platform artifacts.
# Local builds default to source-builder and continue compiling from source.
ARG BINARY_STAGE=source-builder

# --- Stage 1: web-builder ---------------------------------------------------
# The Hub embeds `apps/web/dist`, so the SPA is built first with Node and the
# resulting static bundle is then dropped into the Rust build tree.
FROM node:22-bookworm-slim AS web-builder

WORKDIR /src/apps/web

# Copy manifests first so `npm ci` stays cached across source-only changes.
# `.dockerignore` keeps a stale local `node_modules/` and `dist/` out of context.
COPY apps/web/package.json apps/web/package-lock.json* ./
RUN --mount=type=cache,target=/root/.npm \
    if [ -f package-lock.json ]; then npm ci --no-audit --no-fund; else npm install --no-audit --no-fund; fi

COPY apps/web/ ./
RUN npm run build

# --- Stage 2: source-builder ------------------------------------------------
# `rust:1-bookworm` tracks stable Rust (modern workspace crates require it) and
# matches the `bookworm` glibc ABI of the slim runtime base.
FROM rust:1-bookworm AS source-builder

WORKDIR /src

# Copy workspace manifests first and cache the registry download layer keyed only
# on `Cargo.toml`/`Cargo.lock`; source edits do not re-fetch dependencies.
COPY Cargo.toml Cargo.lock ./
COPY crates/protocol/Cargo.toml crates/protocol/
COPY crates/store/Cargo.toml crates/store/
COPY crates/worker/Cargo.toml crates/worker/
COPY crates/sdk/Cargo.toml crates/sdk/
COPY crates/client/Cargo.toml crates/client/
COPY crates/transport/Cargo.toml crates/transport/
COPY apps/hub/Cargo.toml apps/hub/
COPY apps/worker/Cargo.toml apps/worker/
COPY apps/cli/Cargo.toml apps/cli/
# Cargo needs a target file for each workspace member to resolve the lockfile.
RUN for dir in \
        crates/protocol crates/store crates/worker crates/sdk \
        crates/client crates/transport apps/hub apps/worker apps/cli; do \
      mkdir -p "$dir/src"; \
      : > "$dir/src/lib.rs"; \
    done \
 && mkdir -p apps/worker/src/bin \
 && : > apps/hub/src/main.rs \
 && : > apps/worker/src/main.rs \
 && : > apps/worker/src/bin/myrlet-shim.rs \
 && : > apps/cli/src/main.rs \
 && cargo fetch --locked

# Copy only the release build inputs staged by `.dockerignore` (no test trees,
# docs, site, skills, or `.ci-binaries/`).
COPY crates/ ./crates/
COPY apps/hub/ ./apps/hub/
COPY apps/worker/ ./apps/worker/
COPY apps/cli/ ./apps/cli/

# The embedded Web UI bundle, built by `web-builder` from the very same sources.
COPY --from=web-builder /src/apps/web/dist /src/apps/web/dist

# Ship strictly the headless binaries: hub, worker (with its standalone shim), and
# the myrlet CLI. Only `target/` is a cache mount; the fetched registry stays in
# the cached layer above instead of being shadowed by an empty mount.
RUN --mount=type=cache,target=/src/target \
    cargo build --release --locked \
        -p hub \
        -p worker \
        -p myrlet \
 && install -m 0755 \
        target/release/hub \
        target/release/worker \
        target/release/myrlet-shim \
        target/release/myrlet \
        /usr/local/bin/

# --- Prebuilt binaries (CI) -------------------------------------------------
# Actions artifacts do not preserve Unix file modes, so COPY restores executable bits.
FROM scratch AS prebuilt-binaries

COPY --chmod=0755 .ci-binaries/hub /usr/local/bin/hub
COPY --chmod=0755 .ci-binaries/worker /usr/local/bin/worker
COPY --chmod=0755 .ci-binaries/myrlet-shim /usr/local/bin/myrlet-shim
COPY --chmod=0755 .ci-binaries/myrlet /usr/local/bin/myrlet

# Select either the normal source build or the platform binaries shared by CI.
FROM ${BINARY_STAGE} AS binary-source

# --- Shared runtime base ----------------------------------------------------
FROM debian:bookworm-slim AS runtime-base

# Verified TLS (`wss://`) needs the Mozilla roots and nothing else: `rusqlite`
# vendors SQLite and all TLS is pure Rust (`ring`), so no OpenSSL is linked.
# One layer installs the CA bundle, creates the fixed-ID unprivileged runtime
# account (so bind-mounted data dirs keep stable ownership), and makes the
# private `0700` data root.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && groupadd --gid 10001 myrlet \
 && useradd --uid 10001 --gid myrlet --no-create-home \
        --home-dir /var/lib/myrlet --shell /usr/sbin/nologin myrlet \
 && install -d -m 0700 -o myrlet -g myrlet /var/lib/myrlet

ENV MYRLET_HOME=/var/lib/myrlet
WORKDIR /var/lib/myrlet
USER myrlet

# Hub liveness probe: `GET /v1/health` (unauthenticated) on the configured
# bindAddr port. Bash's `/dev/tcp` keeps the runtime image free of curl/wget;
# targets with no Hub listener disable this check explicitly.
HEALTHCHECK --interval=30s --timeout=3s --start-period=10s --retries=3 \
  CMD ["/bin/bash", "-c", "port=$(sed -n 's/^[[:space:]]*bindAddr:[[:space:]]*//p' \"$MYRLET_HOME/hub/hub.yaml\" 2>/dev/null | head -n 1 | sed 's/.*://' | tr -cd '0-9'); exec 3<>\"/dev/tcp/127.0.0.1/${port:-4140}\" || exit 1; printf 'GET /v1/health HTTP/1.0\\r\\nHost: 127.0.0.1\\r\\nConnection: close\\r\\n\\r\\n' >&3; IFS= read -r status <&3; case \"$status\" in *' 200 '*) exit 0;; *) exit 1;; esac"]

# --- Target: Hub (HTTP/SSE control plane, Worker WSS server, built-in UI) ----
# Published as `ghcr.io/myrlet/hub`. It starts with no Admin credential and never
# reads `MYRLET_ADMIN_TOKEN`; bootstrap the first Admin over Local Root inside the
# container (docs/guides/deployment.md#1a-bootstrap-the-first-admin). Inherits the
# `/v1/health` healthcheck from `runtime-base`.
FROM runtime-base AS hub

COPY --from=binary-source /usr/local/bin/hub /usr/local/bin/hub
# Operator and Owner Agent CLI, pointed at this Hub with `MYRLET_HUB_URL`.
COPY --from=binary-source /usr/local/bin/myrlet /usr/local/bin/myrlet

# The Hub reads `bindAddr` from `$MYRLET_HOME/hub/hub.yaml` only; mount one that
# listens on 0.0.0.0:4140 to publish the port.
EXPOSE 4140
ENTRYPOINT ["/usr/local/bin/hub"]

# --- Target: Worker (outbound WSS daemon) -----------------------------------
# Published as `ghcr.io/myrlet/worker`. `MYRLET_HOME/worker/worker.yaml` and the
# paired `worker/credentials.json` are mounted or imported by the operator.
# The Worker owns no inbound listener: liveness is Hub-side `online`/`approval`
# state, so Docker health probing is disabled instead of probing a missing port.
FROM runtime-base AS worker

HEALTHCHECK NONE

COPY --from=binary-source /usr/local/bin/worker /usr/local/bin/worker
COPY --from=binary-source /usr/local/bin/myrlet-shim /usr/local/bin/myrlet-shim
# Harnesses launched inside this container act on Myrlet Tasks through this CLI.
COPY --from=binary-source /usr/local/bin/myrlet /usr/local/bin/myrlet

ENTRYPOINT ["/usr/local/bin/worker"]

# --- Target: All-in-One (Hub + Web UI + auto-paired local Worker) -----------
# Published as `ghcr.io/myrlet/myrlet`; last stage on purpose, so a plain
# `docker build .` builds the local all-in-one image. `myrlet-start` runs the Hub,
# enrolls and pairs a local Worker on first boot, then supervises both under
# `tini` (PID 1) so `docker stop` reaches both daemons.
#
# This entrypoint starts as root because Hub Local Root is the UID-0 peer that
# bootstraps the first Admin credential; it drops the Hub and Worker to UID/GID
# 10001 with `setpriv` and keeps its own credential in a root-only home. Inherits
# the `/v1/health` healthcheck from `runtime-base`.
FROM runtime-base AS myrlet

USER root
RUN apt-get update \
 && apt-get install -y --no-install-recommends tini util-linux \
 && rm -rf /var/lib/apt/lists/*

COPY --from=binary-source /usr/local/bin/hub /usr/local/bin/hub
COPY --from=binary-source /usr/local/bin/worker /usr/local/bin/worker
COPY --from=binary-source /usr/local/bin/myrlet-shim /usr/local/bin/myrlet-shim
COPY --from=binary-source /usr/local/bin/myrlet /usr/local/bin/myrlet
COPY --chmod=0755 docker/myrlet-start.sh /usr/local/bin/myrlet-start

# Configuration is YAML only: `myrlet-start` writes a default `hub/hub.yaml`
# (`bindAddr: 0.0.0.0:4140`) when none is mounted, and the Hub reads only that
# file. Mount a `hub/hub.yaml` to choose a different listen address.
EXPOSE 4140
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/myrlet-start"]
