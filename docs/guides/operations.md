# Operations

Check Hub and Worker health, diagnose a waiting Task, or find your way around the [Web workspace](#web-workspace). For the underlying state model, see the [architecture contract](../architecture/README.md). For command syntax, see the [CLI reference](../../skills/myrlet/references/cli.md).

## Health and readiness

`GET /v1/health` is the unauthenticated liveness probe. It answers once the Hub is serving with `{ status, version?, revision? }`: `status` is `"ok"`, `version` is the Hub package version, and `revision` is the embedded Git revision when built from a checkout.

For a resident Worker, check WSS connectivity, approval, draining, free Slots and eligibility. An approved Pull Worker can claim directly **without** a live WSS connection, subject to grants, inventory and Slot checks. Inspect the fleet:

```bash
myrlet --json list workers
myrlet --json show 'worker:<worker-id>'
```

A pending Worker can be healthy and connected while claiming nothing. A disconnected Worker is not evidence that its running Harness stopped. Worker connectivity (`workerOnline`) and control availability (`controlAvailable`) are reported separately from Task lifecycle; neither proves that a remote process has ended. Heartbeats carry liveness and freshness only and never change Task status.

### Run local diagnostics

`myrlet doctor` runs a read-only checkup of the CLI environment, the selected credential's identity and permission tier, Hub `/v1/health` reachability and latency, clock skew against the Hub response `Date` header, local `worker/worker.yaml` validity and Executor executability when present, `MYRLET_HOME` ownership and permissions across managed paths, local Hub/Worker data usage (including `hub.sqlite` and WAL size when present, with warnings for a WAL above 64 MiB or critically low free disk), and a bounded unauthenticated Remote MCP OAuth reachability probe (`404` is skipped because OAuth metadata is unavailable when Remote MCP or OAuth is disabled; otherwise the check validates `authorization_servers` and requires the issuer's OIDC discovery to return a matching `issuer` and valid `jwks_uri`). It never prints a credential or token. Human output ends with a one-line onboarding hint; `--json` output never includes it.

```bash
myrlet doctor
myrlet --json doctor
```

Each check reports `OK`, `WARN`, `FAIL`, or `SKIP`. The command exits `0` when the checkup completes even if a check fails; scripts should inspect the JSON `ok` and `status` fields. Exact check ids, fields, and flags are in the [CLI reference](../../skills/myrlet/references/cli.md#diagnostics-and-shell-completions).

`myrlet version` (also `myrlet --version` / `myrlet -V`) prints the installed package version and, when built from a Git checkout, the embedded Git revision. It is read-only and never contacts the Hub.

Generate a completion script for your shell when you want tab completion for commands and flags. Generation is offline and never contacts the Hub:

```bash
myrlet completions zsh > ~/.zfunc/_myrlet
myrlet completions bash
myrlet completions fish
```

## Observe the fleet

```bash
# Read-only operational overview
myrlet --json stats

# Usage and latency analytics for a Space and time window
myrlet --json stats --usage --space general --since 24h

# Global observation
myrlet --json list tasks --status queued
myrlet --json list tasks --status idle
myrlet --json show '<task-id>'
myrlet --json eligibility '<task-id>'
myrlet --json rounds '<task-id>'

# Follow invalidations
myrlet --json watch
```

`stats` reports online/offline/pending Worker counts, Task counts per status, and the queued backlog (`count`, `oldestQueuedForMs`, `dependencyReady`). `dependencyReady` is only the dependency condition; it ignores connectivity, approval, Slots, and capabilities, so it is not a claimability verdict. An `idle` Task still occupies its Slot: do not count it as free capacity.

`stats --usage` reports Task terminal-state counts (`finished`, `failed`, `cancelled`), total Rounds, token totals with cache hit rate, settled-Round duration percentiles (`median`, `p90`, `max`), summed observed tool duration/calls/errors with tool latency share and tool error rate, and a per-Worker task/token breakdown. `--space <id>` and `--since <duration|rfc3339>` (for example `--since 24h` or an RFC3339 timestamp) filter the Task cohort by `createdAtMs`; both require `--usage`. Unknown token observations stay unknown rather than zero, and an empty store or window reports zero counts with `null` percentiles, tool fields, and cache hit rate. `--json` prints the complete structured response.

Compare **model × Harness** pairs in the JSON `models` array. Each row groups the observed model and the claim’s `executorKind` across Workers. Each claimed Task counts once, even before its first Round. Median duration covers settled Rounds only. Token totals include all Rounds. A missing model appears as `null` in JSON and `unknown` in text.

For Prometheus, use a `readonly` API credential in a protected `bearer_token_file` for `GET /metrics`. This global reader can also read Task content. The endpoint exposes aggregate gauges and counters, not Task or Worker identifiers.

Subscribe with `myrlet --json watch`. Refresh the Snapshot and visible Tasks on every connection. Events carry `eventSeq` and `epochId`; the CLI resumes reconnects from the last sequence, and `--after-event <seq>` replays retained missed events, while `resyncRequired` means the gap exceeded the in-memory ring or the Hub restarted. Re-read current state over HTTP before acting.

Task and Round changes publish a `task.lifecycle` invalidation hint. Treat it as a signal to reread the Task and `rounds`; it is not a durable event log, carries no payload for replay, and a missed hint changes nothing about the stored facts.

## Web workspace

In the Web UI, **Overview** shows reported progress, deliverables and instructions. If a Task has no deliverables, the latest settled Round’s output, when available, is labeled separately. Open **Activity** to inspect all events or select a Round to read its plan, output and attributed events. Choose **All rounds** to return to the full timeline.

For a held Task, check **Overview** for the condition each upstream Task must meet. For a queued Task, the same view shows how many online Workers qualify. They may still have all Slots occupied. Choose **Inspect workers** to check the Task’s Space under **Runtime & access**. Changing the Space there leaves the canvas filter in place.

### Topology canvas

Pan and zoom **Topology** to trace dependencies.

Switch to **List** and use **Group by** to group Tasks by **Worker**, **Role** or **Status** (default). Worker groups use the Worker that claimed each Task. Role groups put Tasks without a declared Role under **No role**. Choose **Worker → Slots and timeline** to inspect occupancy and timing. Click a row or press `Enter` to open its Task. In **Search** (`⌘K` or `Ctrl+K`), use the arrow keys to highlight a Task and `Shift+Enter` to locate it in the current view when available. Open **History** for terminal and archived Tasks.

Drag empty space or scroll to pan. Drag a card to reposition it. Pinch or hold `Ctrl`/`⌘` while scrolling to zoom. Press `0` to reset to 100% or `F` to fit the loaded graph. Moving cards never changes Tasks or dependencies.

Zoom adjusts information density without making text unreadable:

- below 55%, cards are **compact**;
- from 55% through 115%, cards are **regular**;
- above 115%, cards are **expanded**.

Below 75%, the status and title remain visible. Hovering, focusing, or selecting a Task dims unrelated cards and edges while keeping its connected dependency lineage at full contrast; **More → Related nodes** isolates that lineage until cleared.

The optional **Minimap** encodes graph extent, the current viewport, and selection rather than Task status, and opens automatically only when the graph extends beyond a large stage. The **Minimap** control toggles it; clicking or dragging pans the canvas, arrow keys move the viewport, Enter recenters, and the collapse control or Escape hides it. At 120 or more nodes it also searches by title, ID, or `@handle`.

Resize **History** below the canvas by dragging its top edge or pressing `↑` or `↓` on the separator. `Home` and `End` set the minimum and maximum height. Press `Enter` or double-click to toggle it. `Escape` cancels a resize or closes History.

In a Task’s **Overview → Artifacts**, choose **Preview** for images (up to 10 MiB), Markdown, text, JSON, CSV, logs or single-file HTML (up to 2 MiB). The HTML sandbox blocks network requests. Embed images as data URLs and include styles in the file. The embedded Hub’s security policy blocks inline scripts, so interactive controls may be unavailable. Press `Esc` or use the close button to return. Select the filename to download larger or unsupported files.

### Metrics workbench

Select a Space and open **Metrics** in the top right. From **All Tasks**, **Metrics** opens the Space picker. Choose a Space to open its metrics directly. Press `Escape` to return to the workspace.

Opening the workbench or choosing **Refresh metrics** captures one frozen sample; it does not poll. The sample is bounded to the newest 200 loaded Tasks in the selected Space, plus the Space usage aggregate and the latest 50 Space Chat messages for handoff receipts. The workbench labels partial sampling or reads and marks a detached Hub snapshot as stale:

- **Wall time** decomposes valid finished-Task wall time into queue time (creation to claim, including any earlier held time), active Round time, and post-claim wait (startup, gaps between Rounds, and closing). Bars show cumulative shares; columns are independent P50 values and are not additive.
- **Rounds** groups settled Rounds by the Task’s stored Role and shows R1, R2, R3, and R4+ medians for active duration, uncached input plus output, and cache reads. R4+ pools later Rounds, and an ongoing session’s settled Rounds are included.
- **Rework** limits the development cohort to finished `dev` and `dev-codex` Tasks: 1–2 Rounds is clean, 3+ is whole-Task rework, and R3+ shows incremental rework. Round count is a proxy, not a defect verdict; other Roles, including standing reviewers, are excluded. Failed and cancelled outcomes and Space Chat handoff receipts appear separately, and an Inbox handoff is not a failure.
- **Efficiency** groups finished Tasks by declared Role with active-time and Round P50, mean uncached input plus output per Task with complete usage, and cache hit rate. **Finished** means closed, not accepted.
- **Capacity** summarizes global Worker inventory and the selected Space’s queued count. It separates running, idle, other held, and free Slots; idle still occupies a Slot, and free Slots may not match queued work. Only online, claim-admitting, reconciled inventory contributes to totals; offline, draining, unknown, or conflicting inventory is not counted as free.

Metrics use only the stored `role`; a missing Role appears as **Unspecified** and is never inferred from Worker identity or tags. Unknown or incomplete observations remain unknown rather than zero, and a disconnected snapshot cannot establish current Worker capacity.

### Board and Memory

Select a Space and open **Board & Memory** (on phones, under **Settings → Preferences**). Use **Board** for current work, blockers and next steps, and **Memory** for lasting decisions. Without a Space selected, only **Hub memory** is available.

Check **Revisions** before editing. If someone saves first, compare the changes and copy your draft before reloading. See the [Space Board template](agent-integration.md#maintain-the-space-board) for a handoff example.

### Space Chat

Choose a Space and open **Space Chat** (on phones, under **Settings → Preferences**). Expand **Recent handoffs** or search the loaded messages. Check the Hub receipt for each recipient: a tag in the message does not confirm delivery.

A plain message wakes no Task. Mentioning `@task:<id>`, `@role:<name>` or `@<handle>` can send the message to a live Task through `append` and start a new Round if it’s idle. This never creates a Task.

### Inbox

**Inbox** is shared across Spaces. Open **Pending Decisions**, select a request and check the originating Task. Choose an option or write a reply, then select **Review** and **Confirm**. You can answer only once. Check **Delivery** for the outcome. Even an accepted reply does not prove the Task acted on it.

Opening a message does not mark it read. **Mark read for all** and **Mark unread for all** update **Shared Unread** for everyone without changing the decision.

### Settings

The gear opens Settings directly. Use **This Browser → Preferences** for appearance and keyboard shortcuts. Under **Spaces & Work**, manage Spaces, Roles, Prompts and Workers, or inspect Schedules. Use the CLI to submit Tasks and author Schedules.

Under **Hub Configuration**, manage capabilities, Admin access, Worker approval policy and webhooks. **Preferences** shows Remote MCP status and, when available, the Hub version and short revision. Compare the version and revision with `/v1/health`.

## Outbound webhooks

The Hub can POST Myrlet's six unified high-signal notifications to external HTTP endpoints, sharing the same Standard Webhooks format and in-memory dispatcher as dynamic Remote MCP `events/*` subscriptions. Endpoints can be declared statically in `$MYRLET_HOME/hub/hub.yaml` or managed dynamically in SQLite through the Admin API and CLI. The event set, URL safety rules, signing, retry bounds, and conflict rules are owned by [Hub outbound webhooks](../architecture/webhooks.md); secret and bearer-token values are never logged or returned by the API.

Static entries are read at Hub startup only; after editing `hub.yaml`, restart the Hub. They remain read-only through the CLI/API, and a dynamic entry cannot reuse a static id:

```yaml
webhooks:
  - id: ops-alerts
    url: https://hooks.example.com/myrlet
    secret: whsec_replace_with_base64_key
    events: [task.failed, task.finished, inbox.attention_required, chat.owner_mentioned, worker.offline, worker.pending_approval]
  - id: local-test
    url: http://127.0.0.1:9000/hook
    events: [inbox.attention_required]
  - id: bearer-example
    url: https://hooks.example.com/bearer
    bearerToken: replace-with-your-bearer-token
    events: [task.failed]
```

When the receiver requires `Authorization: Bearer` authentication, set `bearerToken`; it can be used alone or alongside `secret`, and is never logged or returned by the API.

With Admin authority, choose a new dynamic ID and replace the URLs with authorized receivers. Changes apply immediately. For an existing entry skip creation; static entries are read-only.

```bash
myrlet list webhooks
printf '%s\n' "$MYRLET_WEBHOOK_SECRET" | myrlet create webhook:ops-dynamic \
  --url https://hooks.example.com/myrlet \
  --event task.failed --event task.finished \
  --space general --secret-stdin
myrlet show webhook:ops-dynamic
myrlet update webhook:ops-dynamic --url https://hooks.example.com/v2 --enabled
```

Secrets are read only from standard input (`--secret-stdin`, `--bearer-token-stdin` or `--header-stdin <Name>`), sealed in SQLite under `$MYRLET_HOME/hub/mcp-events.key`, and redacted to `hasSecret`, `hasBearerToken` and `headerNames`. A static `hub.yaml` id is read-only and collides with dynamic writes as `409 WebhookStaticConflict`; a duplicate dynamic id is `409 WebhookExists`. See the [CLI reference](../../skills/myrlet/references/cli.md) for every flag.

Dynamic Remote MCP Events subscriptions can also be inspected and revoked by Admin:

```bash
myrlet list event-subscriptions
myrlet delete event-subscription:sub_0123456789abcdef0123456789abcdef
```

Each delivery is a Standard Webhooks JSON `POST` (`{"eventId","name","timestamp","data","cursor":null,"onboardingHint"}`) carrying `webhook-id`, `webhook-timestamp`, and, when a `secret` is set, `webhook-signature: v1,<base64>` (HMAC-SHA256 over `"<eventId>.<timestamp>.<raw body>"`). `onboardingHint` points to `prompt:hub` and, for Space-scoped events, that Space's `prompt:space:<id>`, `doc:space:<id>:memory`, and `doc:space:<id>:board` before the receiver acts. Verify the signature before trusting it, and deduplicate on `webhook-id` (`eventId`), which is reused across retries of the same occurrence.

Delivery is best-effort and unordered. The Hub verifies TLS, ignores proxy settings and does not follow redirects. After a missed notification or restart, reconcile with `show`, `list` or `owner brief` before acting. See [delivery and retries](../architecture/webhooks.md#delivery).

With the receiver’s permission, send a **real** test and inspect receipts via Web UI or CLI. A Hub HTTP 200 does not mean the target accepted the request:

```bash
myrlet webhook test ops-dynamic
myrlet --json list webhook-deliveries
```

`webhook test <id>` synchronously sends one `webhook.test` event with the configured bearer token and/or signature to either a static or dynamic webhook, makes a single attempt with no retries, and reports the target HTTP status code, latency, and coarse error; it also works for a disabled entry. `list webhook-deliveries` returns the Hub's in-memory recent completed deliveries, newest first and at most 50. Each receipt carries `eventId`, `webhookId`, `eventType`, `statusCode`, `attempts`, `latencyMs`, `timestampMs`, and `error`, never the secret or event body, and clears when the Hub restarts. The full rules are owned by [Hub outbound webhooks](../architecture/webhooks.md#connectivity-test). Optional cleanup after verification: `myrlet delete webhook:ops-dynamic` (dynamic entries only).

## Runtime settings

`archiveRetentionDays`, Remote MCP `mcp.mode`, `mcp.allowAdminToken`, and the OAuth `allowedSubjects`/`allowedEmails` allowlists can be changed through the Admin Hub API without editing `hub.yaml` or restarting the Hub. `hub.yaml` supplies their startup defaults; a stored override in `hub/hub.sqlite` wins until explicitly cleared.

```bash
myrlet show settings
myrlet update settings --archive-retention-days 30
myrlet update settings --clear-archive-retention-days
myrlet update settings --mcp-mode light_actions
myrlet update settings --mcp-allow-admin-token true
myrlet update settings --mcp-allowed-subject alice --mcp-allowed-subject carol --mcp-allowed-email bob@example.test
```

`show settings` prints each effective value with its `source` (`override` or `default`) and the startup `default`. An archive-retention override applies on the next maintenance sweep; MCP mode, Admin bearer opt-in, and allowlist changes take effect on the next request and immediately revalidate live SSE/MCP streams. While OAuth is configured, clearing both effective allowlists is refused so the Resource Server stays fail-closed. `bindAddr`, `uiEnabled`, `shutdownTimeoutMs`, static `webhooks`, and OAuth `issuer`/`publicResourceUrl`/`jwksUrl` remain `hub.yaml`-only and still need a Hub restart. The wire contract is owned by [Hub API](../architecture/hub-api.md) and [Storage — Overridable defaults](../architecture/storage.md#overridable-defaults). The Web Remote MCP indicator can be `Unknown` because `GET /mcp` requires a bearer, not a Web cookie. Check `mcp.enabled` in `hub.yaml` and verify with an authorized client; a missing OAuth metadata endpoint alone is inconclusive.

## Recover Admin access

Admin credentials are per-device and revocable. If the last Admin CLI credential is lost, or the shared Web login credential is lost or compromised, recover on the Hub host with Hub Local Root over `$MYRLET_HOME/hub/admin.sock` (accepted only from the OS administrator; UID 0 on supported hosts): For a lost CLI credential, identify and revoke only the lost credential, then issue a replacement:

```bash
sudo env MYRLET_HOME=/var/lib/myrlet myrlet list credentials --local
# Substitute the lost ID before revoking it
sudo env MYRLET_HOME=/var/lib/myrlet myrlet revoke 'credential:<credential-id>' --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet create credential --local
```

For an existing Web login, choose **one** rotation: `sudo env MYRLET_HOME=/var/lib/myrlet myrlet rotate password --local` or `sudo env MYRLET_HOME=/var/lib/myrlet myrlet rotate webtoken --local`. Either ends every browser session.

**Emergency reset only.** `myrlet revoke --all --local` deletes every device credential (`admin`, `owner`, `readonly`), clears the Web login and ends all browser sessions. Do not run it after issuing a replacement. If a full reset is authorized, bootstrap access again afterwards and reconnect integrations.

## Where the data lives

| To inspect | Look on |
| --- | --- |
| Tasks, Rounds, per-Round Progress, Task Result, Activity | Hub `hub/hub.sqlite` under `MYRLET_HOME` |
| Admin CLI credentials | Hub `hub/hub.sqlite` (`admin_credentials`) stores only a SHA-256 verifier; the plaintext credential exists only in the operator's `$MYRLET_HOME/credentials.json` (`0600`), an explicit `MYRLET_ADMIN_TOKEN`, or the CLI's memory |
| Shared Web login credential | Hub `hub/hub.sqlite` (`hub_settings.web_admin_token_hash`) stores only its verifier — SHA-256 for a random token, salted PBKDF2 for a chosen passphrase; Myrlet never persists or logs the plaintext |
| Browser session credentials | Hub `hub/hub.sqlite` (`web_admin_sessions`) stores only a SHA-256 verifier of each opaque session; the session value itself exists only in the browser's HttpOnly `myrlet_admin` cookie |
| Raw Harness stdout/stderr | Claiming Worker, `worker/tasks/<taskId>/events.jsonl` and `stderr.log` |
| Per-Round Progress and Task Result | Claiming Worker, `worker/tasks/<taskId>/rounds/<number>/progress.json` and `result.md` |
| Worker lifecycle reports | Claiming Worker, `worker/tasks/<taskId>/task.json` |
| Worker identity and credential | Claiming Worker, `worker/credentials.json` (`0600`) |
| Configuration | `hub/hub.yaml`, `worker/worker.yaml`; Hub runtime overrides in `hub/hub.sqlite` (`hub_settings`) |

Hub and Worker log to `stdout`/`stderr` for the supervisor (`systemd`, `launchd`, Docker). The layout and file permissions are owned by [Storage, configuration, and runtime state](../architecture/storage.md#data-root-myrlet_home).

To retain or inspect a Space before cleanup, `myrlet export --space <id> --output <path>` writes a read-only JSONL or Markdown summary of its Tasks, Rounds, Usage, Links, Space Chat, and Inbox summary without credentials. `myrlet backup --local --output <path.tar.gz>` archives the Hub database snapshot, configuration, Archives, and Artifacts with a SHA-256 manifest; see [Backup and recovery](backup-and-recovery.md#back-up-the-hub-database-and-artifacts). To reclaim space from old terminal Task archives and expired idempotency keys without deleting Task metadata, use `myrlet prune --local --older-than <duration> [--dry-run]`; see [Backup and recovery — Prune old Task archives](backup-and-recovery.md#prune-old-task-archives-and-expired-idempotency-keys).

## Drain and shutdown

**Drain** retires a Worker from rotation without stopping it. Two independent switches do this: the Hub-side `myrlet update worker:<worker-id> --draining true` (shown by `list workers` and `show worker:<id>`, cleared with `--draining false`; see [Hub and Worker management](hub-worker-management.md#drain-a-worker-before-maintenance)) stops the Hub from waking that Worker or accepting its new claims while existing Tasks continue, and the Worker-local `SIGUSR1` ignores wakeups and admits no new claims inside the process. In both cases the Worker keeps its WSS session, heartbeats, cancellation handling, and in-flight Tasks (including idle manual executions) until they finish. The Worker-local signal is in-memory only; a restart clears it, while the Hub-side switch persists until Admin clears it or a revoked Worker is re-paired. The rules are owned by [Drain mode](../architecture/worker-protocol.md#drain-mode) and [Hub-configured draining](../architecture/worker-protocol.md#hub-configured-draining).

**Shutdown** (`SIGTERM` or `SIGINT`) stops admission. The Hub drains requests; the Worker closes WSS and applies `shutdownTimeoutMs` to bounded cleanup. Live interactive shims and their Harnesses can survive and reconnect on restart with the same data root. A stop is not a Finish. Check the original Task, `claimReleasedAtMs` and `controlAvailable` before acting.

## Reload Worker configuration

Edit `worker.yaml`, validate it with `myrlet check config`, then send `SIGHUP` to the Worker process:

```bash
kill -HUP '<worker-pid>'
```

The running Worker revalidates the file with the same rules and applies reloadable inventory changes (`slots`, `capabilities`, `executors`, including `models` and future-claim `path`/`args`) without reconnecting or restarting. Existing `running` and `idle` Tasks, including live manual Harnesses, remain untouched. Scaling `slots` up makes new Slots claimable immediately; scaling down stops new claims while occupied Slots meet or exceed the new count and lets existing Tasks drain naturally without terminating them. The refreshed inventory reaches the Hub immediately over the existing Worker session.

Invalid configuration or a change to `hub`, `hubCaFile`, or `shutdownTimeoutMs` rejects the whole reload and logs why; the previous configuration keeps running. For those fields, drain and restart the Worker instead. The rule is owned by [Startup configuration](../architecture/worker-protocol.md#startup-configuration).

## Troubleshooting

| Symptom | Check |
| --- | --- |
| A freshly paired Worker never claims | Approval is pending. `list workers`, then `approve worker:<id>`; confirm the gate policy with `show policy`. |
| A Worker is offline | Check the Worker process and its Supervisor logs. The Hub marks a Worker offline after the fixed lease TTL of missing frames; missing heartbeats do not prove execution stopped. |
| A Task stays `held` | `show <task-id>` lists `blockedBy` with each dependency's status and condition. Finish the prerequisite, let a manual prerequisite settle a durable `idle` Round for an `idle` condition, or edit the dependencies. Cancelling a prerequisite does not release dependents unless a durable `idle` Round already satisfied the condition. |
| A Task stays `queued` | `eligibility <task-id>` reports missing capabilities, online eligible Worker count, and soft-preference matches. Slot count and capabilities are hard constraints; preferences are not. |
| A Task stays `starting` | The claim committed but no Round has opened yet. Check the claiming Worker's logs and `show` for `workerOnline` and `controlAvailable`. A start that conclusively fails to launch produces no Round. |
| A Task is `idle` but `controlAvailable` is false | The current connection cannot prove a usable live control channel. Do not send `append`; wait for a fresh connection or submit a follow-up Task. |
| No Progress or Result | Progress and the Task Result are optional observations, not a liveness signal or a success/failure verdict. Check the Worker-local `stderr.log`, the run record's optional `endOutcome` (`completed`, `failed`, or `interrupted`; absent = unknown), the settled Round Result, and `activity <task-id>`. Unreported `rounds.usage` is unknown, never zero. |
| `409 StaleWrite` on Worker reports | Check which process owns the connection and Worker lock. The resident Worker uses the current connection token; Pull requires no live WSS and no stale header. See [Current connection](../architecture/worker-protocol.md#current-connection). |
| `409 StaleObservation` | A Progress or Result write carried an older `observedAtMs` than the stored value. The newer value stays; the Worker advances its stamp. |
| Lifecycle report rejected as stale, gap, or conflict | The Worker reports ordered lifecycle events with monotonic `seq` starting at 1. A stale, gapped, or conflicting report is refused; the Worker resends from its acknowledged `seq` and digest. Check the Worker log for repeated lifecycle rejections. |
| Hub fails to start | Another process holds `hub/hub.lock`. The error names its PID. Do not delete a live lock; stop the other process. An incompatible or foreign database fails at first use on missing tables or columns; export it and start a fresh database as described in [Backup and recovery](backup-and-recovery.md#schema-changes). |
| Worker fails to start | Another process holds `worker/worker.lock`; `worker.yaml` is invalid (run `myrlet check config`); `worker/credentials.json` is bound to a different Hub origin than `worker.yaml` (pair or import again); a pre-cutover `task.json` was found; or `MYRLET_HOME`/`worker.yaml` failed a path, symlink, or permission check. Myrlet fails closed rather than changing operator files. |
| `SECURITY ERROR: Co-located Hub detected` | The Worker's `MYRLET_HOME` also holds Hub state. Run the Worker on its own data root, or set `MYRLET_WORKER_EXECUTION_BOUNDARY=shared` to accept the shared-host risk; see [Security operations — Keep Hub and Workers on separate data roots](security.md#keep-hub-and-workers-on-separate-data-roots). |
| `403 NotTaskOwner` | For live control of a visible Task, ask Admin to check the `worker` tier’s `collaborate` grant. `take` changes ownership metadata, not permissions. Task edits require `owner` or `admin`. |
| `myrlet append` returns `unavailable` or `rejected` | Re-read `show`. Check `controlAvailable`, `taskNotLive`, `closing` or a `roundMismatch` against `--after-round`. Wait for proven control after restart. |

### A Task stays claimed after the Harness exits

A Task reaches `finished` only after two facts: the Worker proved the original process group gone or a definite no-launch outcome, and the Hub accepted the ordered Finish report. An open Round settles before that Finish. An abnormal termination (`reason=terminated`), including a spawn failure or early abnormal exit before Round 1 (reported as a zero-round `terminated` event with a bounded stderr diagnostic), moves the Task to terminal `failed`, not `finished`; the Task detail exposes the readable `failureDiagnostic` when one was reported. The Worker keeps the claim and Slot until Finish; `cancelled` or `failed` alone does not release it. A missing heartbeat alone cannot tell you whether execution stopped.

1. Check `myrlet show <task-id>` and the claiming Worker's logs. `recorded execution identity is unprovable` or `registered execution has no provable identity` means the Worker cannot prove that the process ended, so its Slot stays occupied and it reports nothing.
2. If the process still runs, let it finish or `cancel` the Task. When the process group disappears, including after an operator ends it by hand, the Worker's probe observes it and reports Finish. In Linux containers, ensure PID 1 reaps adopted children. An unreaped zombie can keep the group visible indefinitely, leaving the Worker probing with the Slot occupied.
3. If the Worker is offline or reconnecting, the pending lifecycle report stays in `task.json` and is sent in order on the next connection.
4. If the outcome can never be proven, an `owner` or `admin` caller can stop the Task with `myrlet cancel <task-id> --reason "Execution identity unprovable"`. Cancellation is terminal for the Task immediately but is not proof that a remote process stopped and does not release the claim; the Slot stays reserved until the Worker confirms Finish. Dependents stay blocked. Review possible side effects before authorizing a separate retry.

Missing Activity items are accepted loss and never block Finish. The complete stdout stays in the Worker's `events.jsonl` and in the [raw archive](tasks.md#download-the-raw-harness-stdout-archive) once confirmed. Report volume is bounded; the Hub never waits forever for optional telemetry.

## Keep Hub and Workers aligned

For a compatible native Worker refresh, follow the [Worker restart runbook](backup-and-recovery.md#restart-a-compatible-worker-without-stopping-harnesses). Standalone shims keep existing Harnesses running while the Worker reconnects.

Pre-release versions provide no mixed-version wire compatibility guarantee. For Hub or schema changes or uncertain compatibility, [drain and upgrade together](backup-and-recovery.md#upgrade-and-roll-back). Before resuming submissions, confirm reconnection, clear draining and verify that a test Task is claimed, opens a Round and reaches `finished`.
