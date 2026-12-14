# Backup and Recovery

By the end of this guide you will be able to back up a Hub and its Workers, restore them with Artifacts, Rounds, and Result state intact, and cut over, upgrade, or roll back a deployment in the right order. The on-disk layout is owned by [Storage, configuration, and runtime state](../architecture/storage.md); Round and Result reconciliation rules by [Harness integration — Progress and Result files](../architecture/harness-integration.md#progress-and-result-files).

## What to back up

| Item | Why | Notes |
| --- | --- | --- |
| Hub `hub/hub.sqlite` | Tasks, Rounds, Progress, Task Result, Workers, credentials (as hashes), Spaces, scoped Prompts, Activity, metric history | Back up online; treat as sensitive. |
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

Myrlet `0.1.0` is pre-release and has no mixed-version wire compatibility. Upgrade Hub and Workers together:

1. Stop Workers.
2. Stop the Hub.
3. Back up the Hub database, the Hub Artifact directory, service configuration, Worker credentials, and per-Task directories.
4. Deploy the new binaries or images.
5. Start the Hub, then the Workers.
6. Verify the handshake and one submitted Task being claimed, opening a Round, and reaching `finished`.

To roll back, stop all processes, restore the matching backup and previous binaries together, then start the Hub before the Workers. Keep Hub and Workers on the same release.

## Schema changes

SQLite `user_version` is `0x4D595203` (MYR, format 3). It covers the Round model: `task_claims`, `task_rounds`, `task_activity`, and `task_dependencies` are distinct tables, and Task-level Progress, Usage, and Summary are no longer stored. An incompatible schema cutover requires a fresh `hub.sqlite`; the old database is neither rewritten nor deleted. A Hub or Worker that meets an older format refuses safely — it fails closed with a format-version error and writes nothing — rather than reinterpreting or corrupting rows. Start the new Hub from a new database and keep the old file until you have verified the upgrade. The policy is owned by [Schema cutover](../architecture/storage.md#schema-cutover).

### Breaking change: Task/Round model

This release replaces the one-shot `dispatched` lifecycle with the Round model and the `starting`/`running`/`idle`/`closing` lifecycle, stores Progress per Round, and removes the stored Task-level Progress and Deliverable Summary. The Task `progress` and Snapshot `progressSummary` fields, the Run-record `usage`, and the Task read's `executionState` are gone; read `rounds` statistics, per-Round `usage`, `workerOnline`, `controlAvailable`, and `claimReleasedAtMs` instead. There is no additive migration and no dual-write path. A pre-cutover `hub.sqlite` (format 2 or earlier) and a pre-cutover Worker `task.json` are rejected safely rather than loaded. Cut over deliberately: Upgrade both ends to `myrlet.worker/2` together. The Hub rejects older Worker frames.

1. While the **previous** release is still running, export anything you must keep with the previous tools: the Hub database online backup, the Artifact directory, and each Worker's `worker/tasks/` and `credentials.json`. Copy each Task's durable `result.md` and any registered Artifacts out if you want to keep the prose in a new Task.
2. Stop the Hub and every Worker. Keep the old `hub.sqlite` under a separate name; it is never auto-deleted.
3. Start the new Hub from a fresh `hub.sqlite`; it initializes the format-3 schema on first start. The new Hub refuses to start on the old file and says so.
4. Move each old `worker/tasks/` directory aside (or start the Worker from a fresh `MYRLET_HOME`): the new Worker refuses to load pre-cutover `task.json` records rather than reinterpreting them. Confirm the exact path before moving anything.
5. The fresh database has no credentials: re-create the first Admin over Local Root (`myrlet create password --local` or `myrlet create webtoken --local`, then `myrlet login` with approval) and re-enroll and re-approve each Worker.
6. Re-create each Space you need with `myrlet create space:<id> --name <name>`, and publish each scoped Prompt again with `myrlet update prompt:<scope> --file <path>`.
7. Resubmit the work you want to continue as new Tasks. A restored old Task cannot be resumed as live execution; carry forward only the durable result text and Artifacts you exported.

Never delete an operator-owned database, Worker directory, or credential file to force a cutover. Move it aside, verify the new deployment, then remove it deliberately after you are satisfied.

### Earlier breaking changes

- **Spaces and scoped Prompts.** A release that renamed the logical Workspace to Space and replaced the named Prompt catalog, Skill catalog, and ordered bindings with one Prompt per Hub/Space/Worker scope refuses to start on a pre-cutover `hub.sqlite`. Migrate by exporting Prompt/Skill/binding content with the previous release's CLI (`myrlet prompts read <name>`, `myrlet skills read <name>`, `myrlet bindings show <scope>`), then rewriting that guidance into one Prompt per scope with `myrlet update prompt:<scope> --file <path>` on a fresh database. The removed catalog and replacement rules are owned by [Scoped Prompts and Context — Removed Catalog and Skills](../architecture/context.md#removed-catalog-and-skills).
- **Identity format.** A Hub database or Worker credential created under an earlier identity format must be discarded and recreated; there is no parser or credential migration. See [Architecture — Authority Order](../architecture/README.md#authority-order).
