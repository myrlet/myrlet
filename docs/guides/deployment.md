# Deployment

By the end of this guide you will have a Hub running and at least one Worker enrolled, approved, and connected, using either the published images or a source build. The sections below cover the data root, native startup, Worker enrollment and approval, TLS, and container layouts. For a first local run, start with [Getting started](getting-started.md); for backup, restore, and upgrades, see [Backup and recovery](backup-and-recovery.md).

Myrlet ships three binaries — `hub`, `worker`, and `myrlet` — or the equivalent published images (`ghcr.io/myrlet/{hub,worker,myrlet}`). The Hub and the all-in-one image serve the built-in Web UI from the same origin.

## Data root

Set `MYRLET_HOME` to an absolute path on a local filesystem outside any checkout, for example `/var/lib/myrlet`. Give the service account ownership and mode `0700`. Hub and Worker may run on separate hosts. The canonical layout is owned by [Storage, configuration, and runtime state](../architecture/storage.md#data-root-myrlet_home); file and path safety by [Authorization — Transport and filesystem safety](../architecture/authorization.md#transport-and-filesystem-safety).

| To inspect | Where to look |
| --- | --- |
| Tasks, Rounds, per-Round Progress, Task Result, and Activity | Hub, in `hub/hub.sqlite` |
| Raw Harness stdout and stderr | Claiming Worker, in `worker/tasks/<taskId>/events.jsonl` and `stderr.log` |
| Per-Round Progress and Task Result | Claiming Worker, in `worker/tasks/<taskId>/rounds/<number>/progress.json` and `result.md` |

The Hub stores parsed Activity, so a tool call remains readable after the Worker-local raw log is pruned. The Worker keeps a Task's directory at least until the Hub marks the Task archived (24 hours after its first terminal observation) and a further 72 hours have passed, and only once the Finish is acknowledged, no lifecycle report or Deliverable write is pending, staged Artifact files are gone, and the stdout archive is confirmed. Plan for roughly 96 hours plus sweep intervals; the exact gates are owned by [Worker Task-directory retention](../architecture/storage.md#worker-task-directory-retention).

## Build from source

Build the Web UI before the Hub so the binary embeds it. Run from the repository root with Node.js 22 and stable Rust:

```bash
npm --prefix apps/web ci
npm --prefix apps/web run build
cargo build --release -p hub -p worker -p myrlet
```

The binaries land under `target/release/`.

## Native Hub and Worker

### 1. Start the Hub

```bash
export MYRLET_HOME=/var/lib/myrlet
hub
```

The Hub starts with no Admin credential; it does not read `MYRLET_ADMIN_TOKEN`. The Hub creates `$MYRLET_HOME/hub/admin.sock` (`0600`) once it holds `hub/hub.lock`.

### 1a. Bootstrap the first Admin

Hub Local Root is the first-Admin path and the recovery path. It is available only to the OS administrator on the Hub host, over the local socket, never over HTTP:

```bash
# On the Hub host, issue a per-device Admin CLI credential over Local Root; it prints the
# single-token credential (`<credentialId>.<secret>`) once plus a copy-paste login command:
sudo env MYRLET_HOME=/var/lib/myrlet myrlet create credential --local

# On another trusted operator machine, store the issued credential from stdin (or paste
# interactively with echo disabled). `myrlet login` defaults `MYRLET_HOME` to
# `$XDG_CONFIG_HOME/myrlet` (or `$HOME/.config/myrlet`), creates it with mode `0700`,
# and remembers `--hub-url` as the default Hub for future CLI commands:
printf '%s\n' '<credentialId>.<secret>' | myrlet login --hub-url 'https://hub.example.invalid'
```

To keep a separate operator root instead of the default `$XDG_CONFIG_HOME/myrlet`, export `MYRLET_HOME` first. Never point that root at a Worker or Harness environment. The credential is validated against the configured Hub and stored bound to its origin (`$MYRLET_HOME/credentials.json`, `0600`). When browser access is wanted, create the one shared Web login credential on the Hub host — either a passphrase (entered twice, echo disabled) or a random token (printed once):

```bash
sudo env MYRLET_HOME=/var/lib/myrlet myrlet create password --local
# or:
sudo env MYRLET_HOME=/var/lib/myrlet myrlet create webtoken --local
```

An authenticated Admin issues further per-device CLI credentials with `POST /v1/admin/credentials` (or the Web UI Admin access dialog); each returns the secret once and stores only its verifier. Store one on a machine by piping the secret to `myrlet login --credential-id <id>`. Revoke a lost device with `myrlet revoke credential:<credential-id>`; only Local Root can `revoke --all --local`. In a container, run Local Root commands as UID 0 inside the Hub container, for example `docker exec --user 0 --env MYRLET_HOME=/var/lib/myrlet <hub-container> myrlet revoke --all --local`.

The Hub listens on `127.0.0.1:4140` by default and serves the Web UI same-origin. Configuration lives only in `$MYRLET_HOME/hub/hub.yaml`; environment variables never override it. To serve the API without the Web UI, set `uiEnabled: false` there. See [`hub.yaml`](../architecture/storage.md#hubyaml) for the accepted keys and [Fixed constants](../architecture/storage.md#fixed-constants) for the bounds. Put a TLS reverse proxy in front of the Hub for any non-loopback network.

The Hub holds `hub/hub.lock` for its process lifetime. A second Hub on the same `MYRLET_HOME` exits non-zero naming the holder's PID; see [Single-instance locks](../architecture/storage.md#single-instance-locks).

### 2. Configure, enroll, and pair a Worker

In an Admin shell (one that has run `myrlet login` and stored a credential), request a one-time enrollment code and deliver the `enrollmentCode` value to the Worker operator through a private channel. When the Hub uses a private CA, also point the Admin CLI at the CA bundle:

```bash
export MYRLET_HUB_URL='https://hub.example.invalid'
export MYRLET_HUB_CA_FILE='/etc/myrlet/hub-ca.pem'   # private CA only
myrlet --json enroll
```

On the Worker host, create `$MYRLET_HOME/worker/worker.yaml` before pairing. Pairing reads the Hub URL and any `hubCaFile` trust anchor from that file. Use the shape owned by [`worker.yaml`](../architecture/storage.md#workeryaml), including `hub` and, for a private CA, `hubCaFile` (for example `/etc/myrlet/hub-ca.pem`).

Then redeem the code. Pairing prints the new Worker ID; keep it for approval.

```bash
export MYRLET_HOME=/var/lib/myrlet
export MYRLET_HUB_URL='https://hub.example.invalid'
read -rs -p 'Enrollment code: ' code; printf '\n'
printf '%s\n' "$code" | myrlet pair --hub-url "$MYRLET_HUB_URL"
unset code
```

After pairing, validate and start the Worker as the Worker service account:

```bash
chmod 600 "$MYRLET_HOME/worker/worker.yaml"
myrlet check config
worker
```

### 3. Approve the Worker

The approval gate is on by default. A newly paired Worker connects and reports its inventory but claims nothing until an Admin approves it:

```bash
myrlet --json list workers
myrlet --json approve worker:<worker-id>
```

Approval governs later decisions and never acts retroactively on a committed claim. Rotation keeps the approval decision; revoking a Worker and re-pairing the same ID starts a fresh approval. The same operations are in the Web UI Workers page; **Settings → Security & Trust** edits the policy. See [Hub and Worker management](hub-worker-management.md) for tiers, rotation, revocation, and capabilities.

### Apply Worker configuration

After changing `worker.yaml`, validate it with `myrlet check config`. Reloadable inventory and executor settings apply on `SIGHUP` without interrupting live Tasks; changes to `hub`, `hubCaFile`, or `shutdownTimeoutMs` require draining and restarting the Worker. See [Reload Worker configuration](operations.md#reload-worker-configuration).

### Worker TLS

`wss://` always verifies the Hub certificate chain and hostname; verification cannot be disabled. Mozilla public roots work out of the box. For a private CA, set `hubCaFile` in `worker.yaml` to the CA bundle (for example `/etc/myrlet/hub-ca.pem`). Plaintext `ws://` is for loopback or private container networks only. The rule is owned by [Authorization — Transport and filesystem safety](../architecture/authorization.md#transport-and-filesystem-safety).

### Harness environment boundary

Myrlet does not bundle Harnesses, manage Provider Credentials, or sandbox execution. It launches Harnesses in one unrestricted mode, so run each Worker in an isolated VM or container and install Harnesses and configure OS users, mounts, and network controls externally. See [Authorization — Non-Invasive Harness Boundary](../architecture/authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox) and [Security operations](security.md).

## Containers

The repository-root [`Dockerfile`](../../Dockerfile) is a multi-stage build matching the three published images 1:1:

| Target | Image | Entrypoint |
| --- | --- | --- |
| `hub` | `ghcr.io/myrlet/hub` | `hub` (Hub with the embedded Web UI; bundles `myrlet` for in-container administration) |
| `worker` | `ghcr.io/myrlet/worker` | `worker` (Worker only; bundles `myrlet` for Harnesses inside the container) |
| `myrlet` | `ghcr.io/myrlet/myrlet` | All-in-one local/homelab image: Hub, Web UI, and an auto-paired local Worker |

Every push to `main` publishes the `edge` and `sha-*` tags; a `v*` tag additionally publishes `latest` and the semver tag. Pull the images directly:

```bash
docker pull ghcr.io/myrlet/hub:edge
docker pull ghcr.io/myrlet/worker:edge
docker pull ghcr.io/myrlet/myrlet:edge
```

If a pull is denied, the package is not publicly readable in that environment: either authenticate with `docker login ghcr.io` or build the same target locally (`docker build --target hub|worker|myrlet -t myrlet/<target>:0.1.0 .`). Keep Hub and Workers on the same tag or digest.

Images are headless: release binaries plus `ca-certificates` on `debian:bookworm-slim`, with no Python, toolchain, dev tools, or demo fixtures. The Hub and Worker images run as unprivileged UID/GID `10001` with a private `0700` data root at `MYRLET_HOME=/var/lib/myrlet`; the all-in-one entrypoint starts as root for its two bootstrap steps before dropping to the same identity (see [All-in-one trust boundary](#all-in-one-trust-boundary)).

The examples bind port 4140 to host loopback. Both the Hub-only and all-in-one images run as UID/GID `10001`, so prepare the host bind-mount directory with that owner before starting either example:

```bash
sudo install -d -m 0700 -o 10001 -g 10001 /var/lib/myrlet
```

For the Hub-only image, also set `bindAddr: 0.0.0.0:4140` in `hub/hub.yaml`; the all-in-one entrypoint writes that default when no configuration is mounted. Run one example at a time.

```bash
# Hub only: API and, by default, the built-in Web UI on the same origin
docker run --rm \
  -v /var/lib/myrlet:/var/lib/myrlet \
  -p 127.0.0.1:4140:4140 \
  ghcr.io/myrlet/hub:edge

# All-in-one local/homelab: Hub, Web UI, and an auto-paired local Worker.
# The shared data root needs the operator's explicit acknowledgement.
docker run --rm \
  -e MYRLET_WORKER_EXECUTION_BOUNDARY=shared \
  -v /var/lib/myrlet:/var/lib/myrlet \
  -p 127.0.0.1:4140:4140 \
  ghcr.io/myrlet/myrlet:edge
```

No shared Admin token is passed to either image. For a Hub-only container, bootstrap the first Admin as described in [Bootstrap the first Admin](#1a-bootstrap-the-first-admin) with `docker exec --user 0`. The all-in-one entrypoint bootstraps its own Admin credential over Local Root on first boot (see below).

The all-in-one image always gives its Hub and local Worker one `MYRLET_HOME`, so it refuses to start unless the service environment sets exactly `MYRLET_WORKER_EXECUTION_BOUNDARY=shared`; the value is never defaulted. In a Compose file, add `MYRLET_WORKER_EXECUTION_BOUNDARY: shared` to the service `environment:`. See [Security operations — Keep Hub and Workers on separate data roots](security.md#keep-hub-and-workers-on-separate-data-roots).

The all-in-one image leaves the approval policy untouched. Its entrypoint approves only the Worker it enrolled, converging again on every restart; any other Worker stays subject to the configured gate. The local Worker runs `slots: 2` with a single `process` Executor for a visible first Task. The `process` Executor is for tests, demos, and custom bridges only: it captures no Activity and has no session. Production Workers run a real Harness in an isolated VM or container.

#### All-in-one trust boundary

Treat `ghcr.io/myrlet/myrlet` as a trusted local or demo deployment, not as an isolation boundary. The container starts as root for exactly two steps: it creates the service data root (owned by UID/GID `10001`, mode `0700`) when absent, and it creates the root-only `MYRLET_ADMIN_HOME` (`/var/lib/myrlet-operator`, `0700`, credential `0600`). Everything written beneath `MYRLET_HOME` — the Hub and Worker state trees, a generated `hub.yaml` or `worker.yaml`, and the Worker credential — is created by the service identity through `setpriv`, never by root, so no privileged write or `chown` follows a path the service user can replace. The entrypoint refuses a managed directory that is a symlink. The Worker and every Harness therefore cannot read that credential, and no Admin credential is passed through the environment. The Hub, the Worker, and Harnesses still share the container and `MYRLET_HOME`, so data owned by UID `10001` remains readable to a Harness in this image.

Do not use the all-in-one image to execute untrusted Agents or Harnesses. For production, run the Hub and each Worker separately and isolate every Worker in its own VM or container, as described in [Harness environment boundary](#harness-environment-boundary) and [Security operations](security.md).

### Standalone Worker on a second host

The Worker connects outbound to the Hub. Create a private directory on local disk and run as UID/GID `10001`:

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

Replace the URL with the reachable HTTPS address of the Hub. Add `hubCaFile` to this file when the Hub uses a private CA; pairing reads it from the same mounted directory. Obtain a one-time code in the enrollment step, then pair once on the Worker host:

```bash
read -rs -p 'Enrollment code: ' code
printf '\n'
printf '%s\n' "$code" | docker run --rm -i \
  --entrypoint /usr/local/bin/myrlet \
  -v "$worker_data:/var/lib/myrlet" ghcr.io/myrlet/worker:edge pair
unset code
```

Pairing writes `worker/credentials.json` alongside `worker.yaml`. Reuse the mount on every start to preserve the Worker identity and Task records. For an already paired Worker, skip pairing:

```bash
docker run --rm --entrypoint /usr/local/bin/myrlet \
  -v "$worker_data:/var/lib/myrlet" ghcr.io/myrlet/worker:edge check config
docker run -d --name myrlet-worker --restart unless-stopped \
  -v "$worker_data:/var/lib/myrlet" ghcr.io/myrlet/worker:edge
```

Approve the ID printed by `pair` and verify `myrlet --json list workers` shows it online. For a real Harness, make the executable and its credentials available inside the container as described in [Harness setup](harness-setup.md), and provision any repository checkout its Tasks need.

### Readiness and health

`GET /v1/health` is the unauthenticated liveness probe used by container health checks. Scheduling readiness is separate: a Worker appears in `GET /v1/workers` with `online: true` and `approval: "approved"`. A pending Worker is healthy but claims nothing. See [Operations](operations.md) for monitoring.

The unified [CI workflow](../../.github/workflows/ci.yml) publishes images on `main` (tags `edge` and `sha-*`) and on `v*` tags (`latest` and semver). It also publishes rolling Edge binaries from `main` when shipped binary inputs change. Pull requests build without pushing to verify the Dockerfile. Keep Hub and Workers on the same tag or digest.
