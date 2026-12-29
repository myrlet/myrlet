# Getting Started

This guide takes you from a source checkout to your first Task running on a Worker you control. You will build the binaries and Web UI, start a Hub, create the first Admin, pair and approve one Worker, and submit one Task. When you finish, the Task will be visible from the CLI and the Web UI, and the Worker will be ready for more work.

The pieces you will use: the **Hub** stores Tasks and coordinates Workers; a **Worker** is an enrolled machine that runs one Task per Slot; a **Harness** is the coding agent (Claude Code, Codex, Pi, or an ACP-compatible agent) that a Worker launches for a Task; your **Owner Agent** is the coding agent you already use, driving Myrlet through the `myrlet` CLI. The Hub records what happened but never decides whether the work succeeded; you or your Owner Agent do.

For containers, TLS, and multi-host deployment, continue with [Deployment](deployment.md). For every command and flag, see the [CLI reference](../../skills/myrlet/references/cli.md).

Choose how you want to start:

- **From source** — follow this page.
- **With containers** — see [Deployment](deployment.md).
- **With an agent** — give it the [repository](https://github.com/myrlet/myrlet) and this guide, and ask it to set up Myrlet.

## Prerequisites

- Git, stable Rust, Node.js 22 with npm, `curl`, and `jq`.
- Port `4140` available on loopback.
- OS administrator rights on the Hub host for the first Admin bootstrap. Hub Local Root accepts only the local administrator identity (UID 0), so the `myrlet … --local` commands below need `sudo`.
- An isolated VM or container for this walkthrough. The local example runs Hub and Worker on one machine, and Myrlet launches Harnesses without its own sandbox. Verify the chosen Harness works under the Worker account; see [Harness setup](harness-setup.md).

This walkthrough uses **two data roots**: the Hub and Worker share one (`$HOME/.local/share/myrlet`), and the Admin CLI credential lives outside it in a separate operator root (`$HOME/.local/share/myrlet-operator`). Never store the Admin credential in the Hub/Worker root. A Harness launched by that Worker runs under the same OS identity, so it can read every file that identity can read. On one host, the separate directory keeps the Admin credential out of the Worker tree, but it is **directory separation, not security isolation**: the same OS identity can still read the credential. For anything untrusted, run the operator CLI on a separate trusted machine as [Deployment](deployment.md#1a-bootstrap-the-first-admin) describes.

## 1. Build the binaries and Web UI

**Goal:** release binaries for the Hub, Worker, `myrlet-shim`, and CLI in `$REPO/target/release/`.

The Hub embeds the browser application at compile time, and every command below runs a release binary. From the repository root:

```bash
npm --prefix apps/web ci
npm --prefix apps/web run build
cargo build --release -p hub -p worker -p myrlet

export REPO="$PWD"        # absolute repository path; re-export it in every new terminal
```

The binaries land in `$REPO/target/release/`: `hub`, `worker`, `myrlet-shim`, and `myrlet`. Keep the shim beside `worker` or on `PATH`; otherwise the daemon falls back to its internal shim. Using the absolute path avoids a `PATH` entry the administrator shell may not have. Every command below runs from its own terminal, so set `REPO` there again (or paste the absolute path) if the shell is new. The full contributor check sequence is in [Development verification](../contributing/verification.md#local-checks).

## 2. Start the Hub (terminal 1)

**Goal:** a Hub listening on `127.0.0.1:4140` with no Admin credential yet.

Use an absolute `MYRLET_HOME` on a local filesystem outside the Git checkout. Startup rejects roots inside a repository, and the layout is owned by [Storage, configuration, and runtime state](../architecture/storage.md#data-root-myrlet_home).

```bash
export MYRLET_HOME="$HOME/.local/share/myrlet"

"$REPO/target/release/hub"
```

The Hub starts with no Admin credential. `MYRLET_ADMIN_TOKEN` is not required (or read) by the Hub; Admin access is provisioned from the Hub host. Leave the Hub running.

## 3. Bootstrap the first Admin (terminals 2 and 3)

**Goal:** a revocable Admin CLI credential in the operator root and a shared Web login credential (passphrase or Web Admin Token) for browser access.

Open a second terminal (terminal 2) as the operator who will hold the Admin credential, a third terminal (terminal 3) for the Hub host administrator, and later a fourth terminal (terminal 4) for the Worker. The Hub host administrator provisions the shared Web login credential on the Hub host; the operator then stores a per-device Admin CLI credential issued by an authenticated Admin operation.

Check liveness in terminal 2:

```bash
curl --fail-with-body http://127.0.0.1:4140/v1/health
```

In terminal 2, set the operator root and the Hub URL.

```bash
export REPO="$HOME/path/to/myrlet"                        # same repository path as step 1
export MYRLET_HOME="$HOME/.local/share/myrlet-operator"   # separate from the Hub/Worker root
export MYRLET_HUB_URL='http://127.0.0.1:4140'             # keep exported for later commands
export HUB_HOME="$HOME/.local/share/myrlet"               # the Hub/Worker root from step 2
install -d -m 0700 "$MYRLET_HOME"  # Optional: login creates a missing operator root
```

In terminal 3, create the shared Web login credential over Local Root. Local Root is a local OS capability over the **Hub's** `$MYRLET_HOME/hub/admin.sock`; it accepts only the OS administrator identity (UID 0 on macOS/Linux), so run it as root against the Hub root, not the operator root. Choose one:

```bash
export REPO="$HOME/path/to/myrlet"     # same repository path as step 1
export HUB_HOME="$HOME/.local/share/myrlet"

# Create the Web login credential for browser access. Choose one:
#  - a passphrase you enter twice (echo is disabled, nothing is printed):
sudo env MYRLET_HOME="$HUB_HOME" \
  "$REPO/target/release/myrlet" create password --local
#  - or a randomly generated token, printed once:
sudo env MYRLET_HOME="$HUB_HOME" \
  "$REPO/target/release/myrlet" create webtoken --local
```

Open `http://127.0.0.1:4140` and sign in. In **Admin access**, choose **Issue credential** with tier `admin`, or run `sudo env MYRLET_HOME="$HUB_HOME" "$REPO/target/release/myrlet" create credential --local` in terminal 3. Paste the full `<credentialId>.<secret>` into the prompt in terminal 2. The CLI infers the ID, validates the credential and remembers the Hub origin. Without an explicit operator home, login creates `$XDG_CONFIG_HOME/myrlet` or `$HOME/.config/myrlet` with mode `0700`:

```bash
"$REPO/target/release/myrlet" login --hub-url "$MYRLET_HUB_URL"
```

Each CLI device gets its own independently revocable credential the same way; the secret is always read from stdin, never a command argument. `myrlet login` writes `$MYRLET_HOME/credentials.json` (`0600`); if `sudo` cannot execute the repository path, copy the binaries to a root-readable directory and use that path instead. The Web UI is a Task and Schedule monitor plus operator console. Its **Settings** menu groups **This Browser** (appearance and keyboard shortcuts), **Spaces & Work** (Board & Memory, Space Chat, Spaces, Roles, Prompts, Schedules, and Manage workers), and **Hub Configuration** (Capabilities, Admin access, Worker Approval Policy, and Webhooks & deliveries); **Disconnect** sits below the configuration group, and the footer shows the running Hub version and short revision when available plus Remote MCP status. **Board & Memory** opens a full-workspace reader with Board, Memory, and Hub memory slots, an outline, revision history, and Markdown editing; **Inbox** is a compact inline feed with filters, inline decision answers, and shared read state; and **Space Chat** is a chronological handoff ledger with sender/recipient, tag, Hub delivery outcome, and recent-handoff views. Task submission, workflow authoring, standalone Schedule authoring, and direct live Harness control stay on `myrlet`; Space Chat can route explicit Admin mentions of `@task`, `@role`, or `@handle` through the ordinary Task `append` path to wake a live Task. The Hub keeps only a separate HttpOnly browser-session cookie; the credential is never stored by the browser.

The workspace **Topology** canvas remains free-form and zoomable at every width, with density tiers, lineage highlighting, an optional quiet **Minimap**, and a resizable **History** dock. **Metrics** in the top-right opens the selected Space’s wall-time, Rounds, rework, role-efficiency, and capacity views. For collaboration, Space Chat draws directional handoffs with per-recipient Hub receipts, while Inbox presents compact flat decisions with explicit review. See [Operations](operations.md) for Canvas and Metrics interpretation and limits, and the [Owner Agent guide](agent-integration.md) for the collaboration surfaces.

## 4. Pair and start a Worker (terminals 2 and 4)

**Goal:** an approved Worker connected to the Hub and ready to claim work.

The enrollment code is an Admin operation, so terminal 2 keeps the operator root and Hub URL. The Worker itself uses the shared Hub/Worker root:

```bash
# Terminal 2 (operator): issue a one-time code
code="$("$REPO/target/release/myrlet" --json enroll | jq -er '.enrollmentCode')"

# Terminal 2 (operator): redeem it into the Hub/Worker root
worker_id="$(printf '%s\n' "$code" | env MYRLET_HOME="$HUB_HOME" \
  "$REPO/target/release/myrlet" --json pair --hub-url "$MYRLET_HUB_URL" | jq -er '.workerId')"
unset code
```

Create `$HUB_HOME/worker/worker.yaml` with the Worker-level shape owned by [`worker.yaml`](../architecture/storage.md#workeryaml):

```yaml
hub: http://127.0.0.1:4140
slots: 2
executors:
  - kind: claude
```

The Hub enables the Worker approval gate by default, so a freshly paired Worker is `pending` and claims nothing until an Admin approves it. Confirm that pairing returned an ID and approve it in the operator terminal. Then validate the configuration and start the Worker. The Worker reads only its own credential and never an Admin one:

```bash
# Terminal 2 (operator): approve the pending Worker
test -n "$worker_id" && \
  "$REPO/target/release/myrlet" --json approve "worker:$worker_id"

# Terminal 4 (Hub host, after the Hub is running): validate and start the Worker
export REPO="$HOME/path/to/myrlet"
export MYRLET_HOME="$HOME/.local/share/myrlet"
chmod 600 "$MYRLET_HOME/worker/worker.yaml"
export PATH="$REPO/target/release:$PATH"
"$REPO/target/release/myrlet" check config

# The Hub shares this data root, so the Worker needs the explicit acknowledgement.
export MYRLET_WORKER_EXECUTION_BOUNDARY=shared
"$REPO/target/release/worker"
```

This walkthrough deliberately puts the Hub and the Worker on one data root, which Myrlet treats as a trusted shared-host deployment, not an isolation boundary. `shared` only acknowledges that risk. For untrusted Harnesses, run the Worker on its own VM or Host with its own `MYRLET_HOME`; it then needs no setting. See [Security operations — Keep Hub and Workers on separate data roots](security.md#keep-hub-and-workers-on-separate-data-roots).

After changing `worker.yaml`, validate it with `myrlet check config`. Reloadable inventory and executor settings apply on `SIGHUP` without interrupting live Tasks; changes to `hub`, `hubCaFile`, or `shutdownTimeoutMs` require draining and restarting the Worker. See [Reload Worker configuration](operations.md#reload-worker-configuration).

## 5. Submit and observe a Task (terminal 2)

**Goal:** one submitted Task that a Worker claims and that reaches a terminal status.

Submission is an Admin or owner operation, so it runs in the operator context, not the Hub/Worker root:

```bash
export REPO="$HOME/path/to/myrlet"                      # same repository path as step 1
export MYRLET_HOME="$HOME/.local/share/myrlet-operator" # the operator root from step 3
export MYRLET_HUB_URL='http://127.0.0.1:4140'

"$REPO/target/release/myrlet" submit \
  --idempotency-key local-task-1 \
  --title 'Verify local Worker' \
  --prompt 'Run the configured Executor'

"$REPO/target/release/myrlet" --json list tasks
"$REPO/target/release/myrlet" show '<task-id>'
"$REPO/target/release/myrlet" watch
```

Submission authorizes execution. With no earlier prerequisites the Task becomes `queued`, the Hub wakes an eligible Worker, and that Worker claims it for a free Slot: the claim moves it to `starting`, actual execution opens Round 1 and moves it to `running`, and a settled Round can leave it `idle` or close it to `finished`. A `draft` is the exception: `myrlet create task --title …` captures it without authorizing execution, and `myrlet trigger <task-id>` releases it manually, and a standalone [Schedule](tasks.md#schedule-work-with-standalone-schedules) creates ordinary Tasks when due. The lifecycle and readiness rules are owned by the [Task model](../architecture/task-model.md#lifecycle). `finished` means handling ended; it is not a success or failure verdict.

A Harness can publish per-Round execution steps to `rounds/<number>/progress.json` and a Task-wide Markdown report to `result.md` in the Task directory. The Worker reconciles both to the Hub, and `myrlet show <task-id>`, `myrlet rounds <task-id>`, and `myrlet show <task-id> --round <number>` show the Rounds, Round results, and Task Result even if the Worker later disconnects. The exact file rules are owned by [Harness integration — Progress and Result files](../architecture/harness-integration.md#progress-and-result-files).

## Next steps

- [Deployment](deployment.md) covers published images, containers, TLS, and multi-host installs.
- [Hub and Worker management](hub-worker-management.md) covers approval, tiers, capabilities, Spaces, and scoped Prompts.
- [Task workflow](tasks.md) covers dependencies, edits, Rounds, in-flight `append`, cancellation, follow-up Tasks, retries, bundles, and an owner-driven Review/Fix example.
- [Owner Agent guide](agent-integration.md) shows how your coding Harness coordinates and evaluates cross-host work over `myrlet`.
- [Operations](operations.md) covers monitoring, drain, shutdown, and troubleshooting.
