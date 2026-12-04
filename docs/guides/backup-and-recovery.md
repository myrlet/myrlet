# Backup and Recovery

This guide covers backing up Myrlet, restoring it, and upgrading or rolling back a deployment. The on-disk layout is owned by [Storage, configuration, and runtime state](../architecture/storage.md); Result reconciliation rules by [Harness integration — Progress and Result files](../architecture/harness-integration.md#progress-and-result-files).

## What to back up

| Item | Why | Notes |
| --- | --- | --- |
| Hub `hub/hub.sqlite` | Tasks, Workers, credentials (as hashes), catalogs, events | Back up online; treat as sensitive. |
| Hub and Worker YAML | Reproducible configuration | `hub/hub.yaml`, `worker/worker.yaml`. |
| Worker `worker/credentials.json` | Preserves Worker identity | Mode `0600`; back up separately. |
| Worker `worker/tasks/` | Local Task records, pending reports, Progress/Result content | Needed to reconcile after a restore. |

The Hub database contains token verifiers, so protect backups with the same care as the live data root.

## Back up the Hub database

Use SQLite's online backup while the Hub is running:

```bash
sqlite3 /var/lib/myrlet/hub/hub.sqlite ".backup '/path/to/backup.sqlite'"
```

Back up each Worker's `credentials.json` separately with mode `0600`:

```bash
install -m 0600 /var/lib/myrlet-worker/worker/credentials.json /path/to/worker-credentials.json
```

Copy `worker/tasks/` or snapshot the Worker data volume. Reuse the same data directory on restart so Task records and pending reports survive.

## Restore

Restoring each Worker's `worker/tasks/` directory matters for Result reconciliation. A missing volume, failed read, or incomplete restore cannot establish that an operator cleared a Result, so it preserves the Hub copy; only confirmed absence or emptiness after recovery clears it.

Order: stop Workers, stop the Hub, restore the Hub database and Worker data roots, start the Hub, then start the Workers.

1. Stop Workers and the Hub cleanly (`SIGTERM`).
2. Restore `hub/hub.sqlite` into `$MYRLET_HOME/hub/`.
3. Restore each Worker's `worker/` directory, including `credentials.json` and `tasks/`.
4. Restore `hub.yaml` and `worker.yaml`, keeping file modes private.
5. Start the Hub, then the Workers.
6. Verify the Worker handshake and submit one Task to confirm it reaches `finished`.

See [Operations](operations.md#troubleshooting) if a Worker stays pending or a Task stays `held`.

## Upgrade and roll back

Myrlet `0.1.0` is pre-release and has no mixed-version wire compatibility. Upgrade Hub and Workers together:

1. Stop Workers.
2. Stop the Hub.
3. Back up the Hub database, service configuration, Worker credentials, and per-Task directories.
4. Deploy the new binaries or images.
5. Start the Hub, then the Workers.
6. Verify the handshake and one submitted Task being claimed to `finished`.

To roll back, stop all processes, restore the matching backup and previous binaries together, then start the Hub before the Workers. Keep Hub and Workers on the same release.

## Schema changes

The pre-release policy applies schema changes in place with no migration, compatibility column, dual-read path, or data rewrite. A Hub database created before an incompatible cutover is neither rewritten nor deleted; the operator must start the new Hub from a fresh `hub.sqlite`. See [Schema cutover](../architecture/storage.md#schema-cutover). Removing a database or Worker Task directory is destructive: confirm the exact path and take a backup first.
