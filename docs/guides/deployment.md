# Deployment

Covers native binaries, containers, TLS, backup/restore, and rollback for Myrlet V1. For local source development, see [Developer quickstart](getting-started.md).

V1 ships three binaries — `hub`, `worker`, and `myrlet` — or the equivalent pre-built container images (`ghcr.io/myrlet/{hub,worker,myrlet}`). The Hub (and the all-in-one image) also serves the built-in Web UI from the same origin.

## Local State (`MYRLET_HOME`)

Set `MYRLET_HOME` to an absolute path on a local filesystem outside the checkout (for example `/var/lib/myrlet`). Give the service account ownership of the data directory and mode `0700`. Hub and Worker may use separate hosts. See the [directory layout](../architecture/storage.md#data-root-myrlet_home) and [file permissions](../architecture/security.md#transport-and-filesystem-safety).

| To inspect | Look on |
| --- | --- |
| Tasks, Activity, Progress, and the latest Result | The Hub, in `hub/hub.sqlite` under its data root |
| Raw Harness stdout and stderr | The claiming Worker, in `worker/tasks/<taskId>/events.jsonl` and `stderr.log` |

The Worker uploads parsed Activity. For example, the Hub can display a tool call after the Worker's raw log has expired. A settled Task directory becomes eligible for cleanup 24 hours after its terminal report once outstanding uploads are acknowledged. See [Worker retention](../architecture/storage.md#worker-task-directory-retention) and [Activity capture](../architecture/harness-integration.md#activity-capture).

## Build from Source

Build the Web UI before compiling the Hub so the binary includes the browser application. Run these commands from the repository root with Node.js 22 and stable Rust.

```bash
npm --prefix apps/web ci
npm --prefix apps/web run build
# Produces binaries `hub`, `worker`, and `myrlet` under target/release/
cargo build --release -p myrlet-hub -p myrlet-worker-daemon -p myrlet-cli
```

## Native Hub and Worker

### 1. Start Hub

```bash
export MYRLET_HOME=/var/lib/myrlet
export MYRLET_ADMIN_TOKEN='<long-random-secret>'
hub
```

The Hub listens on `127.0.0.1:4140` by default and embeds and serves the Web UI same-origin. Both are configured only in `$MYRLET_HOME/hub/hub.yaml`, which accepts only `bindAddr`, `uiEnabled`, and `shutdownTimeoutMs`; environment variables never override it (see [Configuration](../architecture/configuration.md)). Set `uiEnabled: false` to serve the API only; UI paths then return `404 NotFound`. Every other bound is fixed (see [Configuration — Fixed Constants](../architecture/configuration.md#fixed-constants)). Put a TLS reverse proxy in front of Hub for any non-loopback network.

The Hub holds `hub/hub.lock` for its process lifetime; a second Hub on the same `MYRLET_HOME` exits non-zero naming the holder's PID (see [Storage — Single-instance locks](../architecture/storage.md#single-instance-locks)).

### 2. Enroll and Start Worker (Single-Step Pairing)

In an Admin shell with `MYRLET_ADMIN_TOKEN` set, request a one-time enrollment code. Deliver the `enrollmentCode` value to the Worker operator through a private channel.

```bash
export MYRLET_HUB_URL='https://hub.example.invalid'
myrlet --json workers enroll
```

In a Bash shell on the Worker host, pair using the code. The command prints the new Worker ID. Keep it for the approval step.

```bash
export MYRLET_HOME=/var/lib/myrlet
export MYRLET_HUB_URL='https://hub.example.invalid'
read -rs -p 'Enrollment code: ' code; printf '\n'
printf '%s\n' "$code" | worker pair --hub-url "$MYRLET_HUB_URL"
unset code
```

Create `$MYRLET_HOME/worker/worker.yaml` with the same Hub URL, a Slot count, and your configured Executors. The [configuration reference](../architecture/configuration.md#workeryaml) defines the fields. Run the following as the Worker service account:

```bash
chmod 600 "$MYRLET_HOME/worker/worker.yaml"
worker check-config
worker
```

### 3. Approve the Worker

Return to the Admin shell. The Hub enables the **Worker approval** gate by default. A newly paired Worker is `pending`: it
connects, reports its inventory, and can read, but it **claims nothing** until an Admin approves it. The gate semantics are owned by [Authorization — Worker trust and approval](../architecture/authorization.md#worker-trust-and-approval).

```bash
myrlet --json workers list        # match the ID printed by worker pair
myrlet --json workers approve '<worker-id>'
```

Approval governs later decisions and never acts retroactively on a committed claim. Rotation keeps the approval decision; revoking a Worker and re-pairing the same ID starts a fresh approval. The same operations live in the Web UI: the Workers page filters pending Workers and offers Approve and Revoke. Web **Settings → Security & Trust** edits the policy; it is also editable without the Web UI through the Admin CLI (`myrlet policy show`, `myrlet policy set --auto-approve true|false`) or `GET`/`PATCH /v1/settings/security-trust`. The Hub schedules against the latest inventory the Worker reports, so there is no configuration-approval step.

### Worker Configuration Reload

The Worker watches `worker.yaml`. An invalid edit is rejected locally and the last valid runtime configuration stays active. A valid scheduling change reconnects the Worker, its `worker.hello` carries the new inventory, and the Hub schedules against it immediately; in-flight work is unaffected. The full reload rule is owned by [Worker protocol — Scheduling-change reload](../architecture/worker-protocol.md#scheduling-change-reload).

### Worker TLS (`wss://`)

`wss://` always verifies the Hub TLS certificate chain and hostname (never disabled). Mozilla public CA roots work out of the box; for a private CA, point `hubCaFile` in `worker.yaml` at your CA bundle (for example `/etc/myrlet/hub-ca.pem`). Plaintext `ws://` is for loopback or private container networks only. The mandatory verification rule is owned by [Security — Transport and filesystem safety](../architecture/security.md#transport-and-filesystem-safety).

### Harness Environment Boundary

Myrlet does not bundle Harnesses, manage Provider Credentials, or sandbox execution. It launches Harnesses in one unrestricted mode, so run each Worker in an isolated VM or container and install Harnesses and configure OS users, container mounts, and network controls externally (see [Security — Non-Invasive Harness Boundary](../architecture/security.md#non-invasive-harness-boundary-explicitly-no-sandbox)).

## Containers

The repo-root [`Dockerfile`](../../Dockerfile) is a multi-stage build matching the three published GHCR images 1:1:

| Target | Image | Entrypoint |
| --- | --- | --- |
| `hub` | `ghcr.io/myrlet/hub` | `hub` (Hub only, with the built-in Web UI embedded; toggle it with `uiEnabled: false` in `hub/hub.yaml`; bundles `myrlet` for in-container administration) |
| `worker` | `ghcr.io/myrlet/worker` | `worker` (Worker only; bundles `myrlet` for Harnesses inside the container) |
| `myrlet` | `ghcr.io/myrlet/myrlet` | all-in-one local/homelab image: Hub + built-in Web UI + auto-paired local Worker |

```bash
docker build --target hub    -t myrlet/hub:0.1.0 .
docker build --target worker -t myrlet/worker:0.1.0 .
docker build --target myrlet -t myrlet/myrlet:0.1.0 .

# Or pull the published images
docker pull ghcr.io/myrlet/hub:edge
docker pull ghcr.io/myrlet/worker:edge
docker pull ghcr.io/myrlet/myrlet:edge
```

Images are lean and headless (no GUI dependencies): release binaries plus `ca-certificates` on `debian:bookworm-slim`, with no Python, toolchain, dev tools, or demo fixtures. Each runs as unprivileged UID/GID `10001` with a private `0700` data root at `MYRLET_HOME=/var/lib/myrlet`. Use an explicit `--target` to select an image. The final Dockerfile stage builds the all-in-one image.

The examples bind port 4140 to host loopback. Before starting a Hub-only container, prepare the private bind mount for UID/GID `10001` and set `bindAddr: 0.0.0.0:4140` in its `hub/hub.yaml` so the published port reaches the Hub. Run one example at a time.

```bash
# Hub only: serves the API and (by default) the built-in Web UI on the same origin
docker run --rm \
  -e MYRLET_ADMIN_TOKEN="$MYRLET_ADMIN_TOKEN" \
  -v /var/lib/myrlet:/var/lib/myrlet \
  -p 127.0.0.1:4140:4140 \
  ghcr.io/myrlet/hub:edge

# All-in-one local/homelab: Hub + built-in Web UI + auto-paired local Worker
docker run --rm \
  -e MYRLET_ADMIN_TOKEN="$MYRLET_ADMIN_TOKEN" \
  -v /var/lib/myrlet:/var/lib/myrlet \
  -p 127.0.0.1:4140:4140 \
  ghcr.io/myrlet/myrlet:edge
```

The all-in-one image starts the Hub with the Worker approval gate on, exactly like the other images. The container entrypoint never changes that policy. Instead it identifies the Worker it enrolled from the `workerId` that pairing reported, waits for that Worker to come online, and approves it through the same Admin CLI an operator would use — converging again on every restart. Because the policy is untouched, any other Worker enrolled with the same Hub stays subject to the configured trust gate, and no other Worker is ever approved. The local Worker runs `slots: 1` with a single `process` Executor that writes one complete Progress step (`done`) and exits, so a first Task visibly completes with a stored step report. The Process executor is kept for tests, demos, and custom bridges only: it captures no Activity and has no session, so a production Worker runs a real Harness in an isolated VM or container (see [Harness integration — Activity capture](../architecture/harness-integration.md#activity-capture)).

### Standalone Worker on a second host

The Worker connects outbound to the Hub. On the Worker host, create a private directory on a local disk. The container runs as UID/GID `10001`. This example uses the `process` executor for a connectivity check.

```bash
worker_data=/var/lib/myrlet-worker
sudo install -d -m 0700 -o 10001 -g 10001 "$worker_data" "$worker_data/worker"
sudo install -m 0600 -o 10001 -g 10001 /dev/stdin "$worker_data/worker/worker.yaml" <<'YAML'
hub: https://hub.example.invalid
slots: 1
executors:
  - kind: process
    path: /bin/true
YAML
```

Replace the example URL with the reachable HTTPS address of your Hub. Obtain a one-time code in the [Admin enrollment step](#2-enroll-and-start-worker-single-step-pairing). For a new Worker, run this once in Bash on the Worker host:

```bash
read -rs -p 'Enrollment code: ' code
printf '\n'
printf '%s\n' "$code" | docker run --rm -i \
  -v "$worker_data:/var/lib/myrlet" ghcr.io/myrlet/worker:edge pair
unset code
```

Pairing writes `worker/credentials.json` alongside `worker.yaml` in the bind mount. Reuse that mount on every start to preserve the Worker identity and Task records. For an already paired Worker, use its existing data directory and skip pairing.

```bash
docker run --rm -v "$worker_data:/var/lib/myrlet" ghcr.io/myrlet/worker:edge check-config
docker run -d --name myrlet-worker --restart unless-stopped \
  -v "$worker_data:/var/lib/myrlet" ghcr.io/myrlet/worker:edge
```

In the Admin shell, approve the ID printed by `pair` and verify that `myrlet --json workers list` shows it online. For Claude Code, Codex, or Pi, make the chosen Harness and its credentials available inside the container as described in [Harness setup](harness-setup.md). Provision any repository checkout needed by its Tasks on that Worker.

### Readiness and Health

`GET /health` (also `/v1/health`) is the unauthenticated liveness probe used by the all-in-one entrypoint and container health checks; it answers once the Hub is serving. Readiness for scheduling is a separate, explicit fact: a Worker appears in `GET /v1/workers` with `online: true` and `approval: "approved"` (see [Authorization — Worker trust and approval](../architecture/authorization.md#worker-trust-and-approval)). A pending Worker is healthy but not scheduling; it will claim nothing until an Admin approves it.

Published by [`.github/workflows/docker.yml`](../../.github/workflows/docker.yml) on `main` (tag `edge` + `sha-*`), on `v*` tags (`latest` + semver), and on `workflow_dispatch`. Pull requests build with `push: false` to verify the Dockerfile. Bind-mount data dirs with the `10001` owner so state stays readable/writable, and keep Hub/Workers on the same release per the rollback rules below.

## Backup and Rollback

Restore each Worker's `worker/tasks/` directory — including `task.json` and its local Progress/Result content — before reconciliation. A missing volume, failed read, or incomplete restore cannot establish that an operator cleared a Result, so it preserves the Hub copy; only confirmed absence or emptiness after recovery clears it. See the [Result file rules](../architecture/harness-integration.md#progress-and-result-files).

Use SQLite's online backup (`sqlite3 /var/lib/myrlet/hub/hub.sqlite ".backup '/path/to/backup.sqlite'"`) and back up each Worker's `worker/credentials.json` separately with mode `0600`. Treat database backups as sensitive (they contain token verifiers).

Upgrade Hub and Workers together on wire changes (no mixed-version compatibility in pre-release): stop Workers, stop Hub, back up the Hub database, service configuration, Worker credentials, and per-Task directories, deploy new binaries, start Hub then Workers, and verify handshake + one submitted Task being claimed to `finished`.
