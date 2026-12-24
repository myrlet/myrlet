# Operations

By the end of this guide you will be able to check whether the Hub and Workers are healthy, observe the fleet, find logs and data, drain or stop a Worker safely, and diagnose the most common failures. The underlying state model is owned by the [architecture contract](../architecture/README.md); exact commands by the [CLI reference](../../skills/myrlet/references/cli.md).

## Health and readiness

`GET /v1/health` is the unauthenticated liveness probe. It answers once the Hub is serving.

Scheduling readiness is a separate fact. A Worker is ready to receive work only when it is online and approved:

```bash
myrlet --json list workers
myrlet --json show worker:<worker-id>
```

A pending Worker can be healthy and connected while claiming nothing. A disconnected Worker is not evidence that its running Harness stopped. Worker connectivity (`workerOnline`) and control availability (`controlAvailable`) are reported separately from Task lifecycle; neither proves that a remote process has ended. Heartbeats carry liveness and freshness only and never change Task status.

### Run local diagnostics

`myrlet doctor` runs a read-only checkup of the CLI environment, the selected credential's identity and permission tier, Hub `/v1/health` reachability and latency, clock skew against the Hub response `Date` header, local `worker/worker.yaml` validity and Executor executability when present, `MYRLET_HOME` ownership and permissions across managed paths, local Hub/Worker data usage (including `hub.sqlite` and WAL size when present, with warnings for a WAL above 64 MiB or critically low free disk), and a bounded unauthenticated Remote MCP OAuth reachability probe (`404` is skipped because OAuth metadata is unavailable when Remote MCP or OAuth is disabled; otherwise the check validates `authorization_servers` and requires the issuer's OIDC discovery to return a matching `issuer` and valid `jwks_uri`). It never prints a credential or token.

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

# Read-only full-text search across Tasks, Space Chat, and coordinator Documents
myrlet --json search 'auth refactor' --space general

# Follow invalidations
myrlet --json watch
```

`search` is a read-only SQLite FTS5 query over Task titles and Results, Space Chat messages, and Coordinator Documents within your read visibility; `--space`, `--kind`, and `--limit` narrow the results.

In the Web UI, **Overview** shows reported progress, deliverables and instructions. If a Task has no deliverables, the latest settled Round’s output, when available, is labeled separately. Open **Activity** to inspect all events or select a Round to read its plan, output and attributed events. Choose **All rounds** to return to the full timeline.

For a held Task, check **Overview** for the condition each upstream Task must meet. For a queued Task, the same view shows how many online Workers qualify. They may still have all Slots occupied. Choose **Inspect workers** to check the Task’s Space under **Runtime & access**. Changing the Space there leaves the canvas filter in place.

`stats` reports online/offline/pending Worker counts, execution Task counts per status, and the queued backlog (`count`, `oldestQueuedForMs`, `dependencyReady`). `dependencyReady` is only the dependency condition; it ignores connectivity, approval, Slots, and capabilities, so it is not a claimability verdict. An `idle` Task still occupies its Slot: do not count it as free capacity.

`stats --usage` reports Task terminal-state counts (`finished`, `failed`, `cancelled`), total Rounds, token totals with cache hit rate, settled-Round duration percentiles (`median`, `p90`, `max`), summed observed tool duration/calls/errors with tool latency share and tool error rate, and a per-Worker task/token breakdown. `--space <id>` and `--since <duration|rfc3339>` (for example `--since 24h` or an RFC3339 timestamp) filter the Task cohort by `createdAtMs`; both require `--usage`. Unknown token observations stay unknown rather than zero, and an empty store or window reports zero counts with `null` percentiles, tool fields, and cache hit rate. `--json` prints the complete structured response.

For Prometheus scraping, `GET /metrics` returns a read-only text exposition with online Workers, per-status Task gauges, cumulative finished/failed Tasks, cumulative Rounds, and token counters. It uses the same Owner/Admin credential as `myrlet stats` (for example an Admin CLI bearer token via `Authorization: Bearer` or a Prometheus `bearer_token_file`), and carries no Task or Worker identifiers, per-entity labels, titles, prompts, paths, or secrets; the only label is the fixed `status` token on `myrlet_tasks`.

Subscribe with `myrlet --json watch`. Refresh the Snapshot and visible Tasks on every connection. Events carry `eventSeq` and `epochId`; the CLI resumes reconnects from the last sequence, and `--after-event <seq>` replays retained missed events, while `resyncRequired` means the gap exceeded the in-memory ring or the Hub restarted. Re-read current state over HTTP before acting.

Task and Round changes publish a `task.lifecycle` invalidation hint. Treat it as a signal to reread the Task and `rounds`; it is not a durable event log, carries no payload for replay, and a missed hint changes nothing about the stored facts.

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

Dynamic webhooks take effect immediately without restarting the Hub. Manage them with an Admin credential:

```bash
myrlet list webhooks
myrlet show webhook:ops-dynamic
printf '%s\n' "$MYRLET_WEBHOOK_SECRET" | myrlet create webhook:ops-dynamic \
  --url https://hooks.example.com/myrlet \
  --event task.failed --event task.finished \
  --space general --secret-stdin
myrlet update webhook:ops-dynamic --url https://hooks.example.com/v2 --enabled
myrlet update webhook:ops-dynamic --clear-secret
myrlet delete webhook:ops-dynamic
```

Secrets are read only from standard input (`--secret-stdin` or `--bearer-token-stdin`), sealed in SQLite under `$MYRLET_HOME/hub/mcp-events.key`, and shown only as `hasSecret`/`hasBearerToken` booleans. A static `hub.yaml` id is read-only and collides with dynamic writes as `409 WebhookStaticConflict`; a duplicate dynamic id is `409 WebhookExists`. See the [CLI reference](../../skills/myrlet/references/cli.md) for every flag.

Dynamic Remote MCP Events subscriptions can also be inspected and revoked by Admin:

```bash
myrlet list event-subscriptions
myrlet delete event-subscription:sub_0123456789abcdef0123456789abcdef
```

Each delivery is a Standard Webhooks JSON `POST` (`{"eventId","name","timestamp","data","cursor":null}`) carrying `webhook-id`, `webhook-timestamp`, and, when a `secret` is set, `webhook-signature: v1,<base64>` (HMAC-SHA256 over `"<eventId>.<timestamp>.<raw body>"`). Verify the signature before trusting it, and deduplicate on `webhook-id` (`eventId`), which is reused across retries of the same occurrence.

A receiver that answers 2xx within 10 s is done; otherwise the Hub retries transient errors (`408`/`425`/`429`/`5xx`/timeouts/transport) after 1 s, 5 s, and 15 s (releasing its concurrency slot during backoff so slow receivers never starve healthy ones) and then drops the notification with a warning in the Hub log. Delivery verifies TLS, ignores proxy environment variables, and never follows redirects. Delivery is asynchronous, **best-effort**, and unordered: notifications are lightweight wake-up hints ("something changed") — delivery is not guaranteed, payloads are not guaranteed to match the latest state, and nothing is queued across a Hub restart. Always call the Hub API (`show`, `list`, or `owner brief`) to read authoritative state before acting.

To check one endpoint on demand and inspect recent deliveries (Admin credential):

```bash
myrlet webhook test ops-dynamic
myrlet --json list webhook-deliveries
```

`webhook test <id>` synchronously sends one `webhook.test` event with the configured bearer token and/or signature to either a static or dynamic webhook, makes a single attempt with no retries, and reports the target HTTP status code, latency, and coarse error; it also works for a disabled entry. `list webhook-deliveries` returns the Hub's in-memory recent completed deliveries, newest first and at most 50. Each receipt carries `eventId`, `webhookId`, `eventType`, `statusCode`, `attempts`, `latencyMs`, `timestampMs`, and `error`, never the secret or event body, and clears when the Hub restarts. The full rules are owned by [Hub outbound webhooks](../architecture/webhooks.md#connectivity-test).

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

`show settings` prints each effective value with its `source` (`override` or `default`) and the startup `default`. An archive-retention override applies on the next maintenance sweep; MCP mode, Admin bearer opt-in, and allowlist changes take effect on the next request and immediately revalidate live SSE/MCP streams. While OAuth is configured, clearing both effective allowlists is refused so the Resource Server stays fail-closed. `bindAddr`, `uiEnabled`, `shutdownTimeoutMs`, static `webhooks`, and OAuth `issuer`/`publicResourceUrl`/`jwksUrl` remain `hub.yaml`-only and still need a Hub restart. The wire contract is owned by [Hub API](../architecture/hub-api.md) and [Storage — Overridable defaults](../architecture/storage.md#overridable-defaults).

## Recover Admin access

Admin credentials are per-device and revocable. If the last Admin CLI credential is lost, or the shared Web login credential is lost or compromised, recover on the Hub host with Hub Local Root over `$MYRLET_HOME/hub/admin.sock` (accepted only from the OS administrator; UID 0 on supported hosts):

```bash
sudo env MYRLET_HOME=/var/lib/myrlet myrlet list credentials --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet create credential --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet rotate webtoken --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet rotate password --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet revoke --all --local
```

`revoke --all --local` removes every remote Admin CLI credential, clears the shared Web login credential, and ends every browser session.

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

**Shutdown** stops the process. On `SIGTERM` or `SIGINT`, the Hub stops admitting mutations and drains in-flight requests up to `shutdownTimeoutMs`; the Worker closes WSS, stops admitting claims, drains active work up to `shutdownTimeoutMs`, reaps owned process groups, persists any pending lifecycle reports before network submission, and exits without fabricating `finished` reports. A drain is the gentler step when you only want to stop taking new work.

## Reload Worker configuration

Edit `worker.yaml`, validate it with `myrlet check config`, then send `SIGHUP` to the Worker process:

```bash
kill -HUP <worker-pid>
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
| `409 StaleWrite` on Worker reports | The Worker is using a superseded connection token. It reconnects and retries with the current token; see [Current connection](../architecture/worker-protocol.md#current-connection). |
| `409 StaleObservation` | A Progress or Result write carried an older `observedAtMs` than the stored value. The newer value stays; the Worker advances its stamp. |
| Lifecycle report rejected as stale, gap, or conflict | The Worker reports ordered lifecycle events with monotonic `seq` starting at 1. A stale, gapped, or conflicting report is refused; the Worker resends from its acknowledged `seq` and digest. Check the Worker log for repeated lifecycle rejections. |
| Hub fails to start | Another process holds `hub/hub.lock`. The error names its PID. Do not delete a live lock; stop the other process. An incompatible or foreign database fails at first use on missing tables or columns; export it and start a fresh database as described in [Backup and recovery](backup-and-recovery.md#schema-changes). |
| Worker fails to start | Another process holds `worker/worker.lock`; `worker.yaml` is invalid (run `myrlet check config`); `worker/credentials.json` is bound to a different Hub origin than `worker.yaml` (pair or import again); a pre-cutover `task.json` was found; or `MYRLET_HOME`/`worker.yaml` failed a path, symlink, or permission check. Myrlet fails closed rather than changing operator files. |
| `SECURITY ERROR: Co-located Hub detected` | The Worker's `MYRLET_HOME` also holds Hub state. Run the Worker on its own data root, or set `MYRLET_WORKER_EXECUTION_BOUNDARY=shared` to accept the shared-host risk; see [Security operations — Keep Hub and Workers on separate data roots](security.md#keep-hub-and-workers-on-separate-data-roots). |
| `403 NotTaskOwner` | The Worker is a Worker-tier credential without coordination authority on the Task, or lacks `collaborate` for live control. Take ownership or act as Admin; see [Task ownership](../architecture/authorization.md#task-ownership). |
| `myrlet append` answers `unavailable`, `rejected`, `TaskNotLive`, or `RoundMismatch` | Live `append` reaches only a `running` or `idle` interactive Harness execution whose claiming Worker still holds a usable native control channel. `TaskNotLive` means the current connection cannot prove that; `RoundMismatch` means the guarded `--after-round` did not match. After a Worker restart or once the Task is `closing`, `append` is refused; inspect `show` / `activity` and submit a follow-up Task if needed. |

### A Task stays claimed after the Harness exits

A Task reaches `finished` only after two facts: the Worker proved the original process group gone or a definite no-launch outcome, and the Hub accepted the ordered Finish report. An open Round settles before that Finish. An abnormal termination (`reason=terminated`), including a spawn failure or early abnormal exit before Round 1 (reported as a zero-round `terminated` event with a bounded stderr diagnostic), moves the Task to terminal `failed`, not `finished`; the Task detail exposes the readable `failureDiagnostic` when one was reported. The Worker keeps the claim and Slot until Finish; `cancelled` or `failed` alone does not release it. A missing heartbeat alone cannot tell you whether execution stopped.

1. Check `myrlet show <task-id>` and the claiming Worker's logs. `recorded execution identity is unprovable` or `registered execution has no provable identity` means the Worker cannot prove that the process ended, so its Slot stays occupied and it reports nothing.
2. If the process still runs, let it finish or `cancel` the Task. When the process group disappears, including after an operator ends it by hand, the Worker's probe observes it and reports Finish.
3. If the Worker is offline or reconnecting, the pending lifecycle report stays in `task.json` and is sent in order on the next connection.
4. If the outcome can never be proven, an Owner-tier Worker or an Admin can stop coordination with `myrlet cancel <task-id> --reason "Execution identity unprovable"`. Cancellation is terminal for the Task immediately but is not proof that a remote process stopped and does not release the claim; the Slot stays reserved until the Worker confirms Finish. Dependents stay blocked. Review possible side effects before authorizing a separate retry.

Missing Activity items are accepted loss and never block Finish. The complete stdout stays in the Worker's `events.jsonl` and in the [raw archive](tasks.md#download-the-raw-harness-stdout-archive) once confirmed. Report volume is bounded; the Hub never waits forever for optional telemetry.

## Keep Hub and Workers aligned

Pre-release releases carry no mixed-version wire compatibility. Upgrade Hub and Workers together: drain each Worker (`--draining true`, then wait for `activeTasks` to reach `0`), stop Workers, stop the Hub, back up state, deploy the new binaries, start the Hub then the Workers, clear draining, and verify the handshake plus one submitted Task being claimed, opening a Round, and reaching `finished`. See [Backup and recovery](backup-and-recovery.md).
