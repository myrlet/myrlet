# Deployment

By the end of this guide you will have a Hub running and at least one Worker enrolled, approved, and connected, using either the published images or a source build. The sections below cover the data root, native startup, Worker enrollment and approval, TLS, and container layouts. For a first local run, start with [Getting started](getting-started.md); for backup, restore, and upgrades, see [Backup and recovery](backup-and-recovery.md).

Myrlet ships three binaries — `hub`, `worker`, and `myrlet` — or the equivalent published images (`ghcr.io/myrlet/{hub,worker,myrlet}`). The Hub and the all-in-one image serve the built-in Web UI from the same origin.

## Data root

Set `MYRLET_HOME` to an absolute path on a local filesystem outside any checkout, for example `/var/lib/myrlet`. Give the service account ownership and mode `0700`. Hub and Worker may run on separate hosts. The canonical layout is owned by [Storage, configuration, and runtime state](../architecture/storage.md#data-root-myrlet_home); file and path safety by [Authorization — Transport and filesystem safety](../architecture/authorization.md#transport-and-filesystem-safety).

| To inspect | Where to look |
| --- | --- |
| Tasks, Activity, Progress, and the latest Result | Hub, in `hub/hub.sqlite` |
| Raw Harness stdout and stderr | Claiming Worker, in `worker/tasks/<taskId>/events.jsonl` and `stderr.log` |

The Hub stores parsed Activity, so a tool call remains readable after the Worker-local raw log is pruned. The Worker keeps a Task's directory at least until the Hub marks the Task archived (24 hours after its first terminal observation) and a further 72 hours have passed, and only once the Finish is acknowledged, no Deliverable write is pending, staged Artifact files are gone, and the stdout archive is confirmed. Plan for roughly 96 hours plus sweep intervals; the exact gates are owned by [Worker Task-directory retention](../architecture/storage.md#worker-task-directory-retention).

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
# On another trusted operator machine, set the Hub URL and the data root that will hold the
# new credential, then start a Device Authorization login and note the Request ID:
export MYRLET_HOME="$HOME/.local/share/myrlet"     # trusted operator path, not a Worker root
export MYRLET_HUB_URL='https://hub.example.invalid'
install -d -m 0700 "$MYRLET_HOME"
myrlet login

# On the Hub host, approve that request over Local Root:
sudo env MYRLET_HOME=/var/lib/myrlet myrlet approve device:<request-id> --local
```

`myrlet login` requires `MYRLET_HOME` because it writes the per-device credential there (`$MYRLET_HOME/credentials.json`, `0600`); unset, the command exits with a usage error. Never point that root at a Worker or Harness environment. The operator machine then receives and stores its own credential, bound to the Hub's `hubId` and origin. When browser access is wanted, create the one shared Web login credential on the Hub host — either a passphrase (entered twice, echo disabled) or a random token (printed once):

```bash
sudo env MYRLET_HOME=/var/lib/myrlet myrlet create password --local
# or:
sudo env MYRLET_HOME=/var/lib/myrlet myrlet create webtoken --local
```

Further CLI devices run `myrlet login` and are approved with `myrlet approve device:<request-id>` from an existing Admin or the Web UI. Revoke a lost device with `myrlet revoke credential:<credential-id>`; only Local Root can `revoke --all --local`. In a container, run these as UID 0 inside the Hub container, for example `docker exec --user 0 --env MYRLET_HOME=/var/lib/myrlet <hub-container> myrlet approve device:<request-id> --local`.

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
printf '%s\n' "$code" | worker pair --hub-url "$MYRLET_HUB_URL"
unset code
```

After pairing, validate and start the Worker as the Worker service account:

```bash
chmod 600 "$MYRLET_HOME/worker/worker.yaml"
worker check-config
worker
```

### 3. Approve the Worker

The approval gate is on by default. A newly paired Worker connects and reports its inventory but claims nothing until an Admin approves it:

```bash
myrlet --json list workers
myrlet --json approve worker:<worker-id>
```

Approval governs later decisions and never acts retroactively on a committed claim. Rotation keeps the approval decision; revoking a Worker and re-pairing the same ID starts a fresh approval. The same operations are in the Web UI Workers page; **Settings → Security & Trust** edits the policy. See [Hub and Worker management](hub-worker-management.md) for tiers, rotation, revocation, and capabilities.

### Worker configuration reload

The Worker watches `worker.yaml`. An invalid edit is rejected locally and the last valid runtime configuration stays active. A valid scheduling change reconnects the Worker, and the new `worker.hello` inventory applies immediately; in-flight work is unaffected. The full reload rule is owned by [Scheduling-change reload](../architecture/worker-protocol.md#scheduling-change-reload).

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

Images are headless: release binaries plus `ca-certificates` on `debian:bookworm-slim`, with no Python, toolchain, dev tools, or demo fixtures. The Worker image also carries the Node.js 22 runtime (`node`, `npm`, `npx`) so npm-distributed Harnesses can be installed as the Worker user; no Harness is bundled. The Hub and Worker images run as unprivileged UID/GID `10001` with a private `0700` data root at `MYRLET_HOME=/var/lib/myrlet`; the Worker's OS home is that same directory (`HOME=/var/lib/myrlet`), and `~/.local/bin` is on its `PATH`. The all-in-one entrypoint starts as root for its two bootstrap steps before dropping to the same identity (see [All-in-one trust boundary](#all-in-one-trust-boundary)).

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

### Compose: independent Hub and Worker

[`docker/compose.yaml`](../../docker/compose.yaml) is the default split deployment. Each service has its own mount, so the Worker home never contains Hub state:

| Service | Host directory (default) | Container path | Holds |
| --- | --- | --- | --- |
| Hub | `/var/lib/myrlet-hub` | `/var/lib/myrlet` | `hub/hub.yaml`, `hub/hub.sqlite`, `hub/artifacts/` |
| Worker | `/var/lib/myrlet-worker` | `/var/lib/myrlet` | `worker/` (identity, `worker.yaml`, Task records) plus operator-installed tools and native Harness state |

Both containers run as UID/GID `10001`, so create the host directories with that owner and mode `0700` before starting the stack, and write the two configuration files as `10001` with mode `0600`:

```bash
sudo install -d -m 0700 -o 10001 -g 10001 \
  /var/lib/myrlet-hub /var/lib/myrlet-hub/hub \
  /var/lib/myrlet-worker /var/lib/myrlet-worker/worker
sudo install -m 0600 -o 10001 -g 10001 /dev/stdin /var/lib/myrlet-hub/hub/hub.yaml <<'YAML'
bindAddr: 0.0.0.0:4140
YAML
sudo install -m 0600 -o 10001 -g 10001 /dev/stdin /var/lib/myrlet-worker/worker/worker.yaml <<'YAML'
hub: http://hub:4140
slots: 2
executors:
  - kind: pi
YAML
```

Set `MYRLET_HUB_HOME` or `MYRLET_WORKER_HOME` in the environment to move either host directory; the example substitutes those variables with the defaults above. Keep both directories outside any Git checkout, and never point the Worker mount at the Hub directory. A Worker that finds Hub state under its own root refuses to start unless the operator accepts the shared boundary ([Security operations](security.md#keep-hub-and-workers-on-separate-data-roots)).

Start the Hub and bootstrap the first Admin as in [Bootstrap the first Admin](#1a-bootstrap-the-first-admin), using `docker compose exec --user 0 hub myrlet ... --local`. Then enroll and pair the Worker over the Compose network:

```bash
docker compose -f docker/compose.yaml up -d hub

# In an Admin shell pointed at http://127.0.0.1:4140:
code="$(myrlet --json enroll | jq -er '.enrollmentCode')"
printf '%s\n' "$code" | docker compose -f docker/compose.yaml run --rm -T --no-deps \
  worker pair --hub-url http://hub:4140
unset code

# Start the Worker so it connects and reports its inventory, then approve it:
docker compose -f docker/compose.yaml up -d worker
myrlet --json list workers
myrlet --json approve worker:<worker-id>
```

`pair` writes `worker/credentials.json` into the Worker home. Reusing that mount is what preserves the Worker identity and Task records; later starts skip enrollment, and approval is needed only for a new pairing or a revoked Worker.

#### First boot: install a Harness as the Worker user

The Worker image provides Node.js and a fresh home; it does not install a Harness. Install Pi through its supported npm path as UID `10001` (the image's default user), so the installation lands in the persistent home:

```bash
docker compose -f docker/compose.yaml run --rm --no-deps --entrypoint sh worker -c \
  'npm install -g --prefix "$HOME/.local" --ignore-scripts @earendil-works/pi-coding-agent@1.4.0'
```

This writes `~/.local/bin/pi` and the package under `~/.local/lib/node_modules/`. The image already has `~/.local/bin` on `PATH`, so `worker.yaml` can name the Executor by kind alone (`- kind: pi`); an absolute `path: /var/lib/myrlet/.local/bin/pi` also works. Pi keeps its configuration and Sessions in `~/.pi/agent/` by its own default, with no `PI_CODING_AGENT_DIR` override. Configure the model provider and authenticate as the operator. A running Worker resolves the installed binary on the next Task; start it with `docker compose -f docker/compose.yaml up -d worker` if it is not running yet. [Harness setup](harness-setup.md#install-a-harness-as-the-worker-user) covers upgrades and non-Node tools.

#### What persists in the Worker home

| Path under `/var/lib/myrlet` | Content | Owner / mode |
| --- | --- | --- |
| `worker/worker.yaml` | Worker Hub URL, Slots, capabilities, Executors | `10001`, `0600` |
| `worker/credentials.json` | Worker identity; recreation does not re-enroll | `10001`, `0600` |
| `worker/tasks/<taskId>/` | Myrlet Task records, local Progress/Result, stdout capture | `10001`, `0700` |
| `worker/metrics-spool.json` | Persistent metric sequence and pending samples | `10001`, `0600` |
| `.local/bin`, `.local/lib` | Operator-installed user-level tools | `10001` |
| `.pi/agent/` | Pi configuration, authentication, and Sessions | `10001`, private files |
| `.claude/`, `.claude.json`, `.codex/` | Claude Code and Codex configuration and Sessions | `10001`, private files |
| `.config/gh/hosts.yml` | GitHub CLI authentication | `10001`, `0600` |

A restart or recreation that mounts the same home keeps every row. The Hub mount is separate, so the Worker cannot read `hub.sqlite` or `hub/admin.sock`. Keeping native Session history does not change execution: the Worker still launches each Task as a fresh native Session in the Task directory and never resumes an earlier one (see [Harness integration — Launch and isolation](../architecture/harness-integration.md#launch-and-isolation)).

#### Credentials in a persistent home

The Worker credential must persist; that is how recreation keeps the same `workerId`. Admin credentials must not: keep them in a trusted operator root outside the Worker home, and never run `myrlet login` as the Worker user.

Authentication for native tools persists by default because it lives under the same home. Compared with a container-local filesystem, `~/.config/gh/hosts.yml`, `~/.pi/agent/auth.json`, and any Claude Code or Codex login now survive recreation and are included in a volume backup. The files are owner-only, but every process running as UID `10001`, including each Harness, can read them; Myrlet neither inspects nor redacts them.

To keep a tool's authentication ephemeral, mount a tmpfs over its configuration directory and sign in again after each start, or inject a short-lived token through the service environment. For example:

```yaml
services:
  worker:
    environment:
      GH_CONFIG_DIR: /run/gh
    tmpfs:
      - /run/gh:mode=0700,uid=10001,gid=10001
```

Back up the Worker home only if you accept that it can contain provider credentials and CLI tokens; otherwise back up `worker/` alone and reinstall the tools and logins. Encrypt any backup that includes the whole home. The on-disk layout is owned by [Storage, configuration, and runtime state](../architecture/storage.md#data-root-myrlet_home).

#### Adopt an existing Worker home

A deployment that already mounts a persistent directory at `/var/lib/myrlet` with `worker/` inside it is already in the target layout: upgrade the image, keep the mount, and install or re-point tools under the same home. That includes a deployment that previously added tool-specific mounts, such as a Pi runtime directory or a separate `gh` configuration directory; move those tools into the home and remove the extra mounts.

A deployment whose mount points directly at the old `worker/` directory has its files one level too high. Stop the Worker, move them under `worker/`, and keep the tool directories at the home root:

```bash
sudo install -d -m 0700 -o 10001 -g 10001 /var/lib/myrlet-worker/worker
# Include metrics-spool.json when the old directory has one: it preserves the
# persistent metric sequence, and a reused lower sequence is rejected as a conflict.
sudo mv /path/to/old/worker.yaml /path/to/old/credentials.json \
  /path/to/old/tasks /path/to/old/metrics-spool.json \
  /var/lib/myrlet-worker/worker/
sudo chown -R 10001:10001 /var/lib/myrlet-worker
sudo find /var/lib/myrlet-worker/worker -type d -exec chmod 0700 {} +
sudo chmod 0600 /var/lib/myrlet-worker/worker/worker.yaml \
  /var/lib/myrlet-worker/worker/credentials.json \
  /var/lib/myrlet-worker/worker/metrics-spool.json
```

Update any Executor `path` that pointed into a removed tool mount to the tool's new location under `~/.local/bin`, or drop `path` so the kind resolves from `PATH`.

Validate before deleting the old layout: `worker check-config` succeeds, `myrlet --json list workers` shows the same `workerId` online, the old `worker/tasks/` records are present, and a new Task reaches `finished`. Pi's earlier Sessions remain under `~/.pi/agent/sessions/`. To roll back, stop the new Worker and restore the previous mount and image. Myrlet does not move or rewrite data; a Worker whose files are still in the old location fails configuration validation until they are moved.

### Standalone Worker on a second host

The Worker connects outbound to the Hub. Create the Worker's persistent home on local disk, owned by UID/GID `10001` with mode `0700`; it doubles as the Worker's OS home, and Myrlet state lives under `worker/`:

```bash
worker_home=/var/lib/myrlet-worker
sudo install -d -m 0700 -o 10001 -g 10001 "$worker_home" "$worker_home/worker"
sudo install -m 0600 -o 10001 -g 10001 /dev/stdin "$worker_home/worker/worker.yaml" <<'YAML'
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
  -v "$worker_home:/var/lib/myrlet" ghcr.io/myrlet/worker:edge pair
unset code
```

Pairing writes `worker/credentials.json` alongside `worker.yaml`. Reuse the mount on every start to preserve the Worker identity, Task records, operator-installed tools, and native Harness configuration and Sessions; the mount is the Worker's home as well as its data root. For an already paired Worker, skip pairing:

```bash
docker run --rm -v "$worker_home:/var/lib/myrlet" ghcr.io/myrlet/worker:edge check-config
docker run -d --name myrlet-worker --restart unless-stopped \
  -v "$worker_home:/var/lib/myrlet" ghcr.io/myrlet/worker:edge
```

Approve the ID printed by `pair` and verify `myrlet --json list workers` shows it online. For a real Harness, install it as the Worker user into `~/.local/bin` as described in [Harness setup](harness-setup.md#install-a-harness-as-the-worker-user), make its credentials available under the same home, and provision any repository checkout its Tasks need. The [Compose example](#compose-independent-hub-and-worker) shows the same layout with both services.

### Readiness and health

`GET /health` (also `/v1/health`) is the unauthenticated liveness probe used by container health checks. Scheduling readiness is separate: a Worker appears in `GET /v1/workers` with `online: true` and `approval: "approved"`. A pending Worker is healthy but claims nothing. See [Operations](operations.md) for monitoring.

Images are published by [`.github/workflows/docker.yml`](../../.github/workflows/docker.yml) on `main` (tags `edge` and `sha-*`) and on `v*` tags (`latest` and semver); pull requests build without pushing to verify the Dockerfile. Keep Hub and Workers on the same tag or digest.
