# Operations

By the end of this guide you will be able to check whether the Hub and Workers are healthy, observe the fleet, find logs and data, drain or stop a Worker safely, and diagnose the most common failures. The underlying state model is owned by the [architecture contract](../architecture/README.md); exact commands by the [CLI reference](../../skills/myrlet/references/cli.md).

## Health and readiness

`GET /health` and `GET /v1/health` are unauthenticated liveness probes. They answer once the Hub is serving.

Scheduling readiness is a separate fact. A Worker is ready to receive work only when it is online and approved:

```bash
myrlet --json list workers
myrlet --json show worker:<worker-id>
```

A pending Worker can be healthy and connected while claiming nothing. A disconnected Worker is not evidence that its running Harness stopped.

## Observe the fleet

```bash
# Read-only operational overview
myrlet --json stats

# Global observation
myrlet --json list tasks --status queued
myrlet --json show '<task-id>'
myrlet --json eligibility '<task-id>'

# Follow invalidations
myrlet --json watch
```

`stats` reports online/offline/pending Worker counts, Task counts per status, and the queued backlog (`count`, `oldestQueuedForMs`, `dependencyReady`). `dependencyReady` is only the dependency condition; it ignores connectivity, approval, Slots, and capabilities, so it is not a claimability verdict.

SSE lines are invalidation hints, not authoritative state. Re-read the Snapshot or Task detail before acting. A `410 CursorExpired` means the requested event cursor fell outside retention; the CLI re-reads the Snapshot and continues from its `eventCursor`. The embedded Web UI renders the same read-only fleet and Task views for visual monitoring alongside Admin management; Task mutations and in-flight `append` stay on `myrlet`.

## Recover Admin access

Admin credentials are per-device and revocable. If the last Admin CLI credential is lost, or the shared Web login credential is lost or compromised, recover on the Hub host with Hub Local Root over `$MYRLET_HOME/hub/admin.sock` (accepted only from the OS administrator; UID 0 on supported hosts):

```bash
sudo env MYRLET_HOME=/var/lib/myrlet myrlet list devices --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet approve device:<request-id> --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet rotate webtoken --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet rotate password --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet revoke --all --local
```

`revoke --all --local` removes every remote Admin CLI credential, clears the shared Web login credential and every browser session, and invalidates pending Device Authorization requests; it does not touch Worker credentials. `rotate password --local` reads a new passphrase twice with echo disabled and may replace either a token or a passphrase. Re-provision remote Admin access afterwards by running `myrlet login` and approving over Local Root. In a container, run the same commands as UID 0 inside the Hub container, for example `docker exec --user 0 --env MYRLET_HOME=/var/lib/myrlet <hub-container> myrlet revoke --all --local`. In the all-in-one image the entrypoint's own Admin credential is kept in the root-only `MYRLET_ADMIN_HOME` (`/var/lib/myrlet-operator`), not in the shared data root.

## Where the data lives

| To inspect | Look on |
| --- | --- |
| Tasks, Activity, Progress, latest Result | Hub `hub/hub.sqlite` under `MYRLET_HOME` |
| Admin CLI credentials | Hub `hub/hub.sqlite` (`admin_credentials`) stores only a SHA-256 verifier; the plaintext credential exists only in the operator's `$MYRLET_HOME/credentials.json` (`0600`), an explicit `MYRLET_ADMIN_TOKEN`, or the CLI's memory |
| Shared Web login credential | Hub `hub/hub.sqlite` (`hub_settings.web_admin_token_hash`) stores only its verifier — SHA-256 for a random token, salted PBKDF2 for a chosen passphrase; Myrlet never persists or logs the plaintext |
| Browser session credentials | Hub `hub/hub.sqlite` (`web_admin_sessions`) stores only a SHA-256 verifier of each opaque session; the session value itself exists only in the browser's HttpOnly `myrlet_admin` cookie |
| Raw Harness stdout/stderr | Claiming Worker, `worker/tasks/<taskId>/events.jsonl` and `stderr.log` |
| Worker identity and credential | Claiming Worker, `worker/credentials.json` (`0600`) |
| Configuration | `hub/hub.yaml`, `worker/worker.yaml` |

Hub and Worker log to `stdout`/`stderr` for the supervisor (`systemd`, `launchd`, Docker). The layout and file permissions are owned by [Storage, configuration, and runtime state](../architecture/storage.md#data-root-myrlet_home).

## Drain and shutdown

**Drain** retires a Worker from rotation without stopping it. Send `SIGUSR1` to the Worker process. In drain the Worker ignores wakeups and admits no new claims, but keeps its WSS session, heartbeats, cancellation handling, and in-flight Tasks until they finish. Drain is in-memory only; a restart clears it. The rule is owned by [Drain mode](../architecture/worker-protocol.md#drain-mode).

**Shutdown** stops the process. On `SIGTERM` or `SIGINT`, the Hub stops admitting mutations and drains in-flight requests up to `shutdownTimeoutMs`; the Worker closes WSS, stops admitting claims, drains active work up to `shutdownTimeoutMs`, reaps owned process groups, and exits without fabricating `finished` reports. A drain is the gentler step when you only want to stop taking new work.

## Troubleshooting

| Symptom | Check |
| --- | --- |
| A freshly paired Worker never claims | Approval is pending. `list workers`, then `approve worker:<id>`; confirm the gate policy with `show policy`. |
| A Worker is offline | Check the Worker process and its Supervisor logs. The Hub marks a Worker offline after the fixed lease TTL of missing frames; missing heartbeats do not prove execution stopped. |
| A Task stays `held` | `show <task-id>` lists `blockedBy`. Finish the prerequisite or edit the dependencies. Cancelling a prerequisite does not release dependents. |
| A Task stays `queued` | `eligibility <task-id>` reports missing capabilities, online eligible Worker count, and soft-preference matches. Slot count and capabilities are hard constraints; preferences are not. |
| No Progress or Result | The Hub Prompt asks for Progress and treats the Result as optional, but neither report is a liveness signal or a success/failure verdict. Check the Worker-local `stderr.log`, the run record's optional `endOutcome` (`completed`, `failed`, or `interrupted`; absent = unknown), and `activity <task-id>`. |
| `409 StaleWrite` on Worker reports | The Worker is using a superseded connection token. It reconnects and retries with the current token; see [Current connection](../architecture/worker-protocol.md#current-connection). |
| `409 StaleObservation` | A Progress or Result write carried an older `observedAtMs` than the stored value. The newer value stays; the Worker advances its stamp. |
| `410 CursorExpired` | The SSE cursor is older than the retained event window. Restart from the current Snapshot `eventCursor`. |
| Hub fails to start | Another process holds `hub/hub.lock`. The error names its PID. Do not delete a live lock; stop the other process. |
| Worker fails to start | Another process holds `worker/worker.lock`, or `MYRLET_HOME`/`worker.yaml` failed a path, symlink, or permission check. Myrlet fails closed rather than changing operator files. |
| `SECURITY ERROR: Co-located Hub detected` | The Worker's `MYRLET_HOME` also holds Hub state. Run the Worker on its own data root, or set `MYRLET_WORKER_EXECUTION_BOUNDARY=shared` to accept the shared-host risk; see [Security operations — Keep Hub and Workers on separate data roots](security.md#keep-hub-and-workers-on-separate-data-roots). |
| `403 NotTaskOwner` | The Worker is not the effective owner of the Task or an ancestor. Take ownership or act as Admin; see [Task ownership](../architecture/authorization.md#task-ownership). |
| `myrlet append` answers `unavailable` or `rejected` | Live `append` reaches only an active `dispatched` Harness execution whose claiming Worker still holds the native stdin pipe. After a Worker restart (`controlChannelLost`) or once handling begins closing (`closing`), `append` is refused; inspect `show` / `activity` and submit a follow-up Task if needed. |

### A Task stays dispatched after the Harness exits

Check `myrlet show <task-id>`, `myrlet activity <task-id>`, and the claiming Worker's logs. If you see `Activity replay blocked`, `incomplete accepted Activity prefix`, or `events.jsonl read failed`, the Worker still owes the final Activity flush. It keeps retrying. A missing heartbeat alone cannot tell you whether execution stopped.

1. Verify that the original process group is gone. Preserve the Task directory and take a private [backup](backup-and-recovery.md) before attempting a repair. Raw output can contain secrets.
2. Check the volume, file ownership, and read access under `$MYRLET_HOME/worker/tasks/<task-id>/`. Restore access to the original `events.jsonl` or restore a verified, complete copy from that same execution. Leave `task.json` and its checkpoint intact. Never substitute an empty log or splice output from a new run into it.
3. The next successful poll resumes delivery. Verify the last Activity, the recorded outcome if available, and the Task status. Archive confirmation can follow Finish separately.
4. If the evidence is irrecoverable, the Task owner or an Admin can explicitly end coordination with `myrlet cancel <task-id> --reason "Original Activity log unrecoverable"`. Check the cancellation response. Cancellation leaves dependent Tasks blocked and preserves outstanding local evidence. It neither confirms delivery nor stops the Worker's attempts to recover missing evidence. Review possible side effects before authorizing a separate retry.

## Keep Hub and Workers aligned

Pre-release releases carry no mixed-version wire compatibility. Upgrade Hub and Workers together: stop Workers, stop the Hub, back up state, deploy the new binaries, start the Hub then the Workers, and verify the handshake plus one submitted Task reaching `finished`. See [Backup and recovery](backup-and-recovery.md).
