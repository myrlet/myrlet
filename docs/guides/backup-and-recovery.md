# Backup and Recovery

By the end of this guide you will be able to back up a Hub and its Workers, restore them with Artifacts, Rounds, and Result state intact, and cut over, upgrade, or roll back a deployment in the right order. The on-disk layout is owned by [Storage, configuration, and runtime state](../architecture/storage.md); Round and Result reconciliation rules by [Harness integration — Progress and Result files](../architecture/harness-integration.md#progress-and-result-files).

## What to back up

| Item | Why | Notes |
| --- | --- | --- |
| Hub `hub/hub.sqlite` | Tasks, Rounds, Progress, Task Result, Workers, credentials (as hashes), Spaces, scoped Prompts, Activity, standalone Schedules and occurrences | Back up online; treat as sensitive. Metrics are in-memory only (latest heartbeat sample per connected Worker) and are not in SQLite. |
| Hub `hub/artifacts/` | Confirmed Artifact files | Must be restored with the database. See the warning below. |
| Hub `hub/archives/` | Confirmed compressed Task archives | Must be restored with the database to keep raw archive downloads working. |
| Hub and Worker YAML | Reproducible configuration | `hub/hub.yaml`, `worker/worker.yaml`. |
| Worker `worker/credentials.json` | Preserves Worker identity | Mode `0600`; back up separately. |
| Worker `worker/tasks/` | Local Task records, pending lifecycle reports, per-Round Progress, Task Result | Needed to reconcile after a restore. |

The Hub database contains token verifiers, so protect backups with the same care as the live data root.

**Confirmed Artifacts and Task archives are database rows plus files.** The Hub keeps Artifact metadata in `hub.sqlite` and the confirmed bytes under `hub/artifacts/<taskId>/<artifactId>`, and Task archive metadata in `hub.sqlite` with the confirmed compressed bytes under `hub/archives/<taskId>.gz`. A database restored without its files keeps the metadata, but every download of a missing or corrupt file answers `404`. Back up and restore both directories with the database.

## Back up the Hub database and Artifacts

On the Hub host as the OS administrator, run `myrlet backup --local --output <path.tar.gz>` (the Hub-local Root path over `$MYRLET_HOME/hub/admin.sock`, for example `sudo env MYRLET_HOME=/var/lib/myrlet myrlet backup --local --output /var/lib/myrlet/hub-backup.tar.gz`). The Hub writes a private `0600` archive atomically and never overwrites an existing destination; the Hub service identity must be able to write `--output`, and a relative path resolves against the CLI's working directory.

`myrlet backup` snapshots `hub.sqlite` with the SQLite Online Backup API from a separate read-only connection, so the copy is consistent and retains WAL mode while live Hub writes continue. The `.tar.gz` contains, relative to `$MYRLET_HOME/hub/`:

- `hub.sqlite` — the consistent snapshot;
- `hub.yaml` — when present;
- `archives/<taskId>.gz` and `artifacts/<taskId>/<artifactId>` — every regular file under those roots;
- `manifest.json` — `formatVersion`, `createdAtMs`, `hubVersion`, and each archived file's `path`, `sizeBytes`, and `sha256`, plus the explicitly excluded `admin.sock`, `hub.lock` and `mcp-events.key`.

`admin.sock`, `hub.lock`, live SQLite sidecars (`hub.sqlite-wal`, `hub.sqlite-shm`), and reserved in-progress upload staging files (`.myrlet-upload-*`) are not archived. Verify a backup by extracting it and checking every file against `manifest.json`. Protect the archive: static `hub.yaml` can contain secrets. The Hub-local `mcp-events.key` is excluded, so restoring the database alone cannot recover sealed callback credentials.

Before a cleanup or schema cutover, export one Space as a read-only retrospective summary with `myrlet export --space <id> [--since <ms>] --output <path.jsonl>` (or a `.md` destination, or `--format markdown`). It includes Tasks, Rounds, Usage, Links, Space Chat, and the Inbox summary and never includes credentials or token material. Export streams records incrementally through private temporary files beside the destination and publishes atomically without overwriting an existing file; with `--since`, Space Chat pagination stops at the first message older than the cutoff.

Back up each Worker's `credentials.json` separately with mode `0600`:

```bash
install -m 0600 /var/lib/myrlet-worker/worker/credentials.json /path/to/worker-credentials.json
```

Copy `worker/tasks/` or snapshot the Worker data volume. It holds `task.json`, the Task-wide `result.md`, and `rounds/<number>/progress.json`. Reuse the same data directory on restart so Task records, the current Round, and pending lifecycle reports survive.

## Prune old Task archives and expired idempotency keys

To reclaim disk space without clearing the Hub database, run `myrlet prune --local --older-than <duration> [--dry-run]` on the Hub host as the OS administrator over `$MYRLET_HOME/hub/admin.sock`, for example `sudo env MYRLET_HOME=/var/lib/myrlet myrlet prune --local --older-than 30d --dry-run`. Durations use `ms`, `s`, `m`, `h`, `d`, or `w`, and must be positive. `--older-than` applies to confirmed `hub/archives/<taskId>.gz` files whose Task is `finished`, `failed`, or `cancelled` and whose `terminalAtMs` is older than the threshold; active Tasks are never touched. Expired `idempotency_keys` use the fixed seven-day retention, and credentials, Spaces, Roles, Prompts, and Coordinator Documents are never deleted. Pruning keeps every Task and `task_archives` metadata row for audit, stamps `pruned_at_ms`, and makes the archive download answer `404`. A real run then checkpoints the WAL and runs SQLite `VACUUM`, reporting the removed archive files, expired idempotency keys, and freed bytes; `--dry-run` reports eligible work without changing files or the database. Back up first when you need to preserve raw archive bytes.

## Restore

Restoring each Worker's `worker/tasks/` directory matters for Result and Round reconciliation. A missing volume, failed read, or incomplete restore cannot establish that an operator cleared a Result, so it preserves the Hub copy; only confirmed absence or emptiness after recovery clears it. A restored old Round directory must not be attributed to a newer Round; the Worker resolves the current Round from its own serialized state, not from file ordering.

Order: stop Workers, stop the Hub, restore the Hub database and Artifact/Archive directories, restore Worker data roots, start the Hub, verify callbacks, then start the Workers. Restore the database and `hub/artifacts/` and `hub/archives/` together; files that were not restored stay listed but cannot be downloaded.

1. Stop Workers and the Hub cleanly (`SIGTERM`).
2. On the Hub host as the OS administrator, restore the backup into the stopped Hub directory (here `$MYRLET_HOME/hub/`), for example `sudo env MYRLET_HOME=/var/lib/myrlet myrlet restore --local --input /var/lib/myrlet/hub-backup.tar.gz --target /var/lib/myrlet/hub`. `restore` verifies `manifest.json` and every file's size and SHA-256, rejects unsafe paths, refuses target entries other than `hub.lock` unless `--force` is given, and refuses while the target `hub.lock` is held. Before installing the staged tree, it validates a private temporary copy of `hub.sqlite` read-only (rejecting empty/foreign databases) with `PRAGMA integrity_check` and Myrlet schema checks, then enables WAL mode and requires a non-busy `TRUNCATE` checkpoint on that copy. It restores `hub.sqlite`, `hub.yaml`, `archives/`, and `artifacts/`, installing only the original archived files with private `0600`/`0700` modes and leaving no SQLite sidecars, and preserves the target directory owner/group for the restored tree and lock. The target must be an existing private directory owned by the Hub service account; use `--force` only after stopping the Hub and confirming no active lock.
3. Restore each Worker's `worker/` directory, including `credentials.json` and `tasks/`.
4. Restore `worker.yaml` and any `hub.yaml` not already restored from the backup, keeping file modes private.
5. Start the Hub first. Without the original key, keep affected dynamic webhooks disabled while restoring delivery. Re-subscribe dynamic MCP callbacks and rotate or re-enter webhook signing secrets and bearer tokens.
6. For unreadable custom headers, an Admin must replace the whole `headers` map via PATCH **without** `headersPatch`. Incremental updates need the old values. Alternatively, if authorized to discard them, use `--clear-headers` first, then `--header-stdin <Name>` separately for each value. Test with the receiver’s permission and verify the receipt before re-enabling delivery.
7. Start the Workers. Verify the handshake, check the original claims and run a small automatic Task through `finished` with `claimReleasedAtMs` set.

A claim is never replayed blindly after restore. A Task that was live when the backup was taken may have lost its native stdin; the Hub preserves the last confirmed lifecycle and connectivity, and a Worker that cannot prove a usable control channel does not manufacture resumed control. See [Operations — A Task stays claimed after the Harness exits](operations.md#a-task-stays-claimed-after-the-harness-exits) if a restored Task does not progress.

See [Operations](operations.md#troubleshooting) if a Worker stays pending or a Task stays `held`.

## Upgrade and roll back

Drain the running release before an upgrade or rollback. Pause external submissions and scheduled releases and account for queued work. Close manual Tasks while the old Hub and Workers can still communicate. Idle Tasks still occupy Slots. Wait for process groups to exit, reports to be acknowledged, and deliverables and raw archives to finish uploading. Check every Worker’s local records, especially cancelled Tasks without confirmed termination. Stop the cutover if a Worker is offline, a process identity is uncertain, or a write is unconfirmed. Reconcile with the original tools before proceeding. Never replay ambiguous inputs.

Stop Workers first, then the Hub. Retain a consistent private backup of the complete data roots, including SQLite and its sidecars, Artifacts, configuration and each Worker’s local tasks and credentials. To roll back, drain and back up the new release separately, restore matching previous binaries and roots together, then start the Hub before Workers. Reconcile any work performed after cutover before submitting more work. There is no automatic merge of histories or external side effects.

### Restart a compatible Worker without stopping Harnesses

Use this narrower procedure only for a native Worker binary refresh known to work with the current Hub, data and running standalone shims. For unknown compatibility, schema changes, `worker shim` fallback or plain `process` jobs, drain as above. Keep the same data root, sockets and `myrlet-shim` executable (including its macOS code identity). Pause new work and keep the previous Worker binary for recovery.

1. Download the matching release assets and trusted `SHA256SUMS.txt` from the same release. For example, on Linux amd64 run `sha256sum worker-linux-amd64 myrlet-linux-amd64`; on Apple silicon run `shasum -a 256 worker-macos-arm64 myrlet-macos-arm64`. Compare each full digest with its exact filename in the manifest. Stop on any missing entry or mismatch.
2. From the repository root on the Worker host, use an operator credential with stats access and permission to inspect processes. Record every active Task's `shimPid` from `worker/tasks/<taskId>/task.json` under `MYRLET_HOME`. Run `scripts/verify-worker-upgrade.sh 1234 5678` with those PIDs instead of the examples. Save the output privately. With no live shim, continuity is untested.
3. Stage verified `worker` and CLI as new executable files beside their installed paths with correct ownership and permissions. Rename each into place on the same filesystem (for example `mv worker.new worker` in the install directory); never overwrite a running executable in place. Restart only the Worker:
   - **Linux/systemd:** before restarting, require `systemctl show "$unit" -p KillMode` to report `KillMode=process` for the Worker unit. If needed, use `systemctl edit "$unit"` to set `KillMode=process` under `[Service]`, then `systemctl daemon-reload` and recheck. Group-wide killing would also terminate detached shims. Run `systemctl restart "$unit"`.
   - **macOS/launchd:** confirm the job relaunches on clean exit (`KeepAlive`), then use `launchctl print "$target"` to identify the Worker service and `launchctl kill SIGTERM "$target"` with its service target. Leave detached shim sessions alone; do not unload the job or signal a process group.
4. Confirm a new Worker PID at the expected path and reconnection to the Hub. Repeat the helper with the **original** PIDs. Require identical shim PIDs and start times, continuing Task activity, the expected CLI revision (`myrlet --version` is not the Worker version), healthy `myrlet doctor` and expected online counts and backlog in `myrlet stats`. On failure keep submissions paused, inspect service logs and reconcile Task exits before retrying. Never replay uncertain input.

## Schema changes

Back up before opening an existing database on a newer build. Review the [targeted schema cutovers](../architecture/storage.md#schema-cutover) and check older API credentials: an added `tier` defaults to `admin`. An incompatible database is not automatically migrated.

To start on the current schema, export what you need and use fresh data roots:

1. Export the Tasks, results, files and prompts you need with the previous release. Record external links and pending work.
2. Follow [Upgrade and roll back](#upgrade-and-roll-back) to drain, stop and back up the installation. Verify the backup is readable and leave the old roots intact.
3. Upgrade the Hub, Workers, CLI, SDK consumers and embedded Web assets together. Start the Hub in a separate fresh data root. First start initializes the current schema.
4. Use a fresh private data root for each Worker. Keep the old `worker/tasks/` directories for recovery with the corresponding binaries.
5. The fresh database has no credentials: re-create the first Admin over Local Root (`myrlet create password --local` or `myrlet create webtoken --local`, then issue a CLI credential with `myrlet create credential --local` and store it by piping its secret to `myrlet login --credential-id <id>`) and re-enroll and re-approve each Worker.
6. Re-create each Space you need with `myrlet create space:<id> --name <name>`, and publish each scoped or named Prompt again with `myrlet update prompt:<id> --file <path>`.
7. Check the handshake and run a small automatic Task through one settled Round to `finished`. Confirm Slot release. Resubmit only work you explicitly want to continue. A restored old Task cannot be resumed as live execution; carry forward only the durable result text and Artifacts you exported.

Never delete an operator-owned database, Worker directory, or credential file to force a cutover. Move it aside, verify the new deployment, then remove it deliberately after you are satisfied.
