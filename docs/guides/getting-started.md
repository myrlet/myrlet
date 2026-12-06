# Getting Started

Myrlet is a self-hosted Task Broker. One Hub owns the Task record; enrolled Workers on the machines you control claim ready Tasks, launch the configured coding Harness (Claude Code, Codex, or Pi), and report Progress, a Markdown Result, and Activity back to the Hub. An Owner Agent or operator decides what the work means; the Hub never declares success or failure.

This guide builds a local Hub, pairs one Worker, approves it, and submits a first Task. For containers, TLS, and multi-host deployment, continue with [Deployment](deployment.md). For the full command surface, see the [CLI reference](../../skills/myrlet/references/cli.md).

Choose how you want to start:

- **From source** — follow this page.
- **With containers** — see [Deployment](deployment.md).
- **With an agent** — give it [llms.txt](https://myrlet.fabian4.site/llms.txt) and ask it to set up Myrlet.

## Prerequisites

- Git, stable Rust, Node.js 22 with npm, `curl`, and `jq`.
- Port `4140` available on loopback.
- An isolated VM or container for this walkthrough. The local example runs Hub and Worker on one machine with the same data root, and Myrlet launches Harnesses without its own sandbox. Verify the chosen Harness works under the Worker account; see [Harness setup](harness-setup.md).

## 1. Build the Web UI

The Hub embeds the browser application at compile time. From the repository root:

```bash
npm --prefix apps/web ci
npm --prefix apps/web run build
```

The full contributor check sequence is in [Development verification](../contributing/verification.md#local-checks).

## 2. Start the Hub

Use an absolute `MYRLET_HOME` on a local filesystem outside the Git checkout. Startup rejects roots inside a repository, and the layout is owned by [Storage, configuration, and runtime state](../architecture/storage.md#data-root-myrlet_home).

```bash
export MYRLET_HOME="$HOME/.local/share/myrlet"
export MYRLET_ADMIN_TOKEN='replace-with-local-admin-token'

cargo run -p myrlet-hub            # runs the `hub` binary
```

Leave the Hub running. From a second terminal, check liveness:

```bash
curl --fail-with-body http://127.0.0.1:4140/v1/health
```

Open `http://127.0.0.1:4140` for the built-in Web UI. It requires the Admin token and stores it only in memory and an origin-bound `sessionStorage` entry.

## 3. Pair and start a Worker

In the second terminal, export the same `MYRLET_HOME` and `MYRLET_ADMIN_TOKEN`, then issue a one-time pairing code and redeem it:

```bash
export MYRLET_HUB_URL='http://127.0.0.1:4140'

code="$(cargo run --quiet -p myrlet-cli -- --json workers enroll | jq -er '.enrollmentCode')"
printf '%s\n' "$code" | cargo run -p myrlet-worker-daemon -- pair --hub-url "$MYRLET_HUB_URL"
```

Create `$MYRLET_HOME/worker/worker.yaml` with the Worker-level shape owned by [`worker.yaml`](../architecture/storage.md#workeryaml):

```yaml
hub: http://127.0.0.1:4140
slots: 2
executors:
  - kind: claude
```

The Hub enables the Worker approval gate by default, so a freshly paired Worker is `pending` and claims nothing until an Admin approves it. Validate the file, approve the Worker, then start it without the Admin token:

```bash
chmod 600 "$MYRLET_HOME/worker/worker.yaml"
cargo run -p myrlet-worker-daemon -- check-config

worker_id="$(jq -er '.workerId' "$MYRLET_HOME/worker/credentials.json")"
cargo run --quiet -p myrlet-cli -- --json workers approve "$worker_id"

unset MYRLET_ADMIN_TOKEN
# This walkthrough shares one MYRLET_HOME between the Hub and the Worker, so the Worker
# requires the explicit shared-root acknowledgement to start.
export MYRLET_WORKER_EXECUTION_BOUNDARY=shared
cargo run -p myrlet-worker-daemon
```

The local example deliberately puts the Hub and the Worker on one data root, which Myrlet treats as a trusted shared-host deployment rather than an isolation boundary. `shared` only acknowledges that risk; it adds no sandbox. For untrusted Harnesses, run the Worker on its own VM or Host with its own `MYRLET_HOME`; the Worker then starts with no setting. See [Security operations — Keep Hub and Workers on separate data roots](security.md#keep-hub-and-workers-on-separate-data-roots).

The Worker does not become ready until the Hub answers its `worker.hello` with a matching `hub.welcome`, and only then does it bind `worker/control.sock`. If the Hub is not running, or its identity does not match the stored credential, the Worker exits non-zero instead of retrying; start the Hub first, then run the Worker again. After the first session, a later Hub disconnect does not stop the Worker; it reconnects on its own. See [Deployment — Worker startup and reconnection](deployment.md#worker-startup-and-reconnection).

The Hub schedules against the inventory the Worker reports in `worker.hello`; there is no separate configuration-apply step. A later scheduling change to `worker.yaml` reconnects the Worker and applies the new inventory immediately. See [Scheduling-change reload](../architecture/worker-protocol.md#scheduling-change-reload).

## 4. Submit and observe a Task

In a third terminal:

```bash
export MYRLET_HOME="$HOME/.local/share/myrlet"
export MYRLET_HUB_URL='http://127.0.0.1:4140'
export MYRLET_ADMIN_TOKEN='replace-with-local-admin-token'

cargo run -p myrlet-cli -- tasks submit \
  --idempotency-key local-task-1 \
  --title 'Verify local Worker' \
  --prompt 'Run the configured Executor'

cargo run --quiet -p myrlet-cli -- --json tasks list
cargo run -p myrlet-cli -- tasks show '<task-id>'
cargo run -p myrlet-cli -- events watch
```

Submission authorizes execution. With no earlier prerequisites the Task becomes `queued`, the Hub wakes an eligible Worker, and that Worker claims it for a free Slot. The five statuses and their readiness rules are owned by the [Task model](../architecture/task-model.md#lifecycle). `finished` means handling ended; it is not a success or failure verdict.

A Harness can publish execution steps to `progress.json` and a Markdown report to `result.md` in the Task directory. The Worker reconciles both to the Hub, and `tasks show <task-id>` lists the steps and latest Result even if the Worker later disconnects. The exact file rules are owned by [Harness integration — Progress and Result files](../architecture/harness-integration.md#progress-and-result-files).

## Next steps

- [Deployment](deployment.md) covers release binaries, containers, TLS, and multi-host installs.
- [Hub and Worker management](hub-worker-management.md) covers approval, tiers, capabilities, Workspaces, and prompt/skill bindings.
- [Task workflow](tasks.md) covers dependencies, edits, cancellation, retries, and bundles.
- [Owner Agent integration](agent-integration.md) shows the autonomous submission and evaluation loop.
- [Operations](operations.md) covers monitoring, drain, shutdown, and troubleshooting.
