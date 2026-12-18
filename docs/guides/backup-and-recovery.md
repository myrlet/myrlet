# Backup and Recovery

By the end of this guide you will be able to back up a Hub and its Workers, restore them with Artifacts, Rounds, and Result state intact, and cut over, upgrade, or roll back a deployment in the right order. The on-disk layout is owned by [Storage, configuration, and runtime state](../architecture/storage.md); Round and Result reconciliation rules by [Harness integration — Progress and Result files](../architecture/harness-integration.md#progress-and-result-files).

## What to back up

| Item | Why | Notes |
| --- | --- | --- |
| Hub `hub/hub.sqlite` | Tasks, Rounds, Progress, Task Result, Workers, credentials (as hashes), Spaces, scoped Prompts, Activity, standalone Schedules and occurrences | Back up online; treat as sensitive. Metrics are in-memory only (latest heartbeat sample per connected Worker) and are not in SQLite. |
| Hub `hub/artifacts/` | Confirmed Artifact files | Must be restored with the database. See the warning below. |
| Hub and Worker YAML | Reproducible configuration | `hub/hub.yaml`, `worker/worker.yaml`. |
| Worker `worker/credentials.json` | Preserves Worker identity | Mode `0600`; back up separately. |
| Worker `worker/tasks/` | Local Task records, pending lifecycle reports, per-Round Progress, Task Result | Needed to reconcile after a restore. |

The Hub database contains token verifiers, so protect backups with the same care as the live data root.

**Confirmed Artifacts are database rows plus files.** The Hub keeps Artifact metadata in `hub.sqlite` and the confirmed bytes under `hub/artifacts/<taskId>/<artifactId>`. A database restored without its files keeps the Artifact metadata, but every download of a missing or corrupt file answers `404`. Back up and restore the directory with the database.

## Back up the Hub database and Artifacts

Use SQLite's online backup while the Hub is running, then copy the Artifact directory:

```bash
sqlite3 /var/lib/myrlet/hub/hub.sqlite ".backup '/path/to/backup.sqlite'"
tar -C /var/lib/myrlet -czf /path/to/hub-artifacts.tar.gz hub/artifacts
```

Back up each Worker's `credentials.json` separately with mode `0600`:

```bash
install -m 0600 /var/lib/myrlet-worker/worker/credentials.json /path/to/worker-credentials.json
```

Copy `worker/tasks/` or snapshot the Worker data volume. It holds `task.json`, the Task-wide `result.md`, and `rounds/<number>/progress.json`. Reuse the same data directory on restart so Task records, the current Round, and pending lifecycle reports survive.

## Restore

Restoring each Worker's `worker/tasks/` directory matters for Result and Round reconciliation. A missing volume, failed read, or incomplete restore cannot establish that an operator cleared a Result, so it preserves the Hub copy; only confirmed absence or emptiness after recovery clears it. A restored old Round directory must not be attributed to a newer Round; the Worker resolves the current Round from its own serialized state, not from file ordering.

Order: stop Workers, stop the Hub, restore the Hub database and Artifact directory, restore Worker data roots, start the Hub, then start the Workers. Restore the database and `hub/artifacts/` together; Artifacts whose files were not restored stay listed but cannot be downloaded.

1. Stop Workers and the Hub cleanly (`SIGTERM`).
2. Restore `hub/hub.sqlite` and the `hub/artifacts/` directory into `$MYRLET_HOME/hub/`.
3. Restore each Worker's `worker/` directory, including `credentials.json` and `tasks/`.
4. Restore `hub.yaml` and `worker.yaml`, keeping file modes private.
5. Start the Hub, then the Workers.
6. Verify the Worker handshake and submit one Task to confirm it moves to `starting`, opens a Round, and reaches `finished` with `claimReleasedAtMs` set.

A claim is never replayed blindly after restore. A Task that was live when the backup was taken may have lost its native stdin; the Hub preserves the last confirmed lifecycle and connectivity, and a Worker that cannot prove a usable control channel does not manufacture resumed control. See [Operations — A Task stays claimed after the Harness exits](operations.md#a-task-stays-claimed-after-the-harness-exits) if a restored Task does not progress.

See [Operations](operations.md#troubleshooting) if a Worker stays pending or a Task stays `held`.

## Upgrade and roll back

Drain the running release before an upgrade or rollback. Pause external submissions and scheduled releases and account for queued work. Close manual Tasks while the old Hub and Workers can still communicate. Idle Tasks still occupy Slots. Wait for process groups to exit, reports to be acknowledged, and deliverables and raw archives to finish uploading. Check every Worker’s local records, especially cancelled Tasks without confirmed termination. Stop the cutover if a Worker is offline, a process identity is uncertain, or a write is unconfirmed. Reconcile with the original tools before proceeding. Never replay ambiguous inputs.

Stop Workers first, then the Hub. Retain a consistent private backup of the complete data roots, including SQLite and its sidecars, Artifacts, configuration and each Worker’s local tasks and credentials. To roll back, drain and back up the new release separately, restore matching previous binaries and roots together, then start the Hub before Workers. Reconcile any work performed after cutover before submitting more work. There is no automatic merge of histories or external side effects.

## Schema changes

Current initialization does not write a format or schema version marker (`PRAGMA user_version`); an existing installation may retain a value from an older build, but no current code reads it. The current schema covers the Round model, structured dependency conditions, per-Space Worker grants (`read`/`collaborate`), immutable `created_by_worker_id` provenance, standalone `schedules` / `schedule_occurrences`, immutable task-attributed Inbox content without `updated_at_ms`, authenticated Admin CLI credentials without `admin_device_requests`, and no `worker_metric_samples` table. Initialization creates the schema only for an empty database. It also migrates an existing database with the immediately preceding `task_rounds` shape in place, backfilling the typed derived Round Summary columns before dropping the old JSON Usage column; a failed migration leaves the old database untouched. Any other non-empty database is opened as-is without migration or validation. An incompatible pre-cutover database fails at first use and must be exported and recreated by the operator; the old database is neither rewritten nor deleted. For that incompatible cutover, start the new Hub from a new database and keep the old file until you have verified the upgrade. Pre-cutover Inbox rows without a verified Task origin are not migrated, rewritten, or assigned a synthesized Task; export them before recreating. The policy is owned by [Schema cutover](../architecture/storage.md#schema-cutover).

### Breaking change: Task control, Schedules, metrics, and auth consolidation

This cutover removes Device Authorization and `admin_device_requests` (use authenticated `create credential`/`POST /v1/admin/credentials`), removes the Space `execute` grant (use `read` or `collaborate`), moves Task scheduling to standalone `schedules` and `schedule_occurrences`, removes `triggerAtMs`/`repeatEverySeconds`/`repeat` and successor-Draft chains, removes `worker_metric_samples` and the HTTP metrics history routes (latest metrics ride in `worker.heartbeat`), removes Append delivery-mode fields (running Append uses Harness-native Steer; use `pause`/`interrupt` for session-preserving interruption), makes Inbox content immutable without `updated_at_ms`, and requires every Inbox message to name a Task its sending Worker claimed. The TaskDefinition and Worker protocol reject removed fields; an existing database must be exported and recreated.

### Breaking change: Task/Round model

This release replaces the one-shot `dispatched` lifecycle with the Round model and the `starting`/`running`/`idle`/`closing` lifecycle, stores Progress per Round, and removes the stored Task-level Progress and Deliverable Summary. The Task `progress` and Snapshot `progressSummary` fields, the Run-record `usage`, and the Task read's `executionState` are gone; read `rounds` statistics, per-Round `usage`, `workerOnline`, `controlAvailable`, and `claimReleasedAtMs` instead. There is no additive migration and no dual-write path. A pre-cutover `hub.sqlite` and a pre-cutover Worker `task.json` are incompatible rather than migrated. Upgrade the Hub and Workers together: WSS frames carry no protocol version, and frames carrying the removed version field are rejected.

1. Export the Tasks, results, files and prompts you need with the previous release. Record external links and pending work.
2. Follow [Upgrade and roll back](#upgrade-and-roll-back) to drain, stop and back up the installation. Verify the backup is readable and leave the old roots intact.
3. Upgrade the Hub, Workers, CLI, SDK consumers and embedded Web assets together. Start the Hub in a separate fresh data root. First start initializes the current schema.
4. Use a fresh private data root for each Worker. Keep the old `worker/tasks/` directories for recovery with the corresponding binaries.
5. The fresh database has no credentials: re-create the first Admin over Local Root (`myrlet create password --local` or `myrlet create webtoken --local`, then issue a CLI credential with `myrlet create credential --local` and store it by piping its secret to `myrlet login --credential-id <id>`) and re-enroll and re-approve each Worker.
6. Re-create each Space you need with `myrlet create space:<id> --name <name>`, and publish each scoped or named Prompt again with `myrlet update prompt:<id> --file <path>`.
7. Check the handshake and run a small automatic Task through one settled Round to `finished`. Confirm Slot release. Resubmit only work you explicitly want to continue. A restored old Task cannot be resumed as live execution; carry forward only the durable result text and Artifacts you exported.

Never delete an operator-owned database, Worker directory, or credential file to force a cutover. Move it aside, verify the new deployment, then remove it deliberately after you are satisfied.
