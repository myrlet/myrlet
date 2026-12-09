# Backup and Recovery

By the end of this guide you will be able to back up a Hub and its Workers, restore them with Artifacts and Result state intact, and upgrade or roll back a deployment in the right order. The on-disk layout is owned by [Storage, configuration, and runtime state](../architecture/storage.md); Result reconciliation rules by [Harness integration — Progress and Result files](../architecture/harness-integration.md#progress-and-result-files).

## What to back up

| Item | Why | Notes |
| --- | --- | --- |
| Hub `hub/hub.sqlite` | Tasks, Workers, credentials (as hashes), Spaces, scoped Prompts, events | Back up online; treat as sensitive. |
| Hub `hub/artifacts/` | Confirmed Deliverable Artifact files | Must be restored with the database. See the warning below. |
| Hub and Worker YAML | Reproducible configuration | `hub/hub.yaml`, `worker/worker.yaml`. |
| Worker `worker/credentials.json` | Preserves Worker identity | Mode `0600`; back up separately. |
| Worker `worker/tasks/` | Local Task records, pending reports, Progress/Result content | Needed to reconcile after a restore. |
| Worker home, minus `worker/` | Operator-installed tools, native Harness configuration, Sessions, CLI authentication | Optional; can contain provider credentials and tokens. |

The Hub database contains token verifiers, so protect backups with the same care as the live data root.

**Confirmed Artifacts are database rows plus files.** The Hub keeps Artifact metadata in `hub.sqlite` and the confirmed bytes under `hub/artifacts/<taskId>/<artifactId>`. At startup it removes any confirmed Artifact row whose file is missing or no longer verifies, so a database-only restore silently deletes those Deliverables. Back up and restore the directory with the database.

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

Copy `worker/tasks/` or snapshot the Worker data volume. Reuse the same data directory on restart so Task records and pending reports survive.

The Worker home is also the Worker's OS home in the container layout. Installing tools or signing in stores data under that volume: `~/.local/bin` and `~/.local/lib`, `~/.pi/agent/`, `~/.claude*`, `~/.codex/`, and `~/.config/gh/`. Only `worker/` is required to restore Myrlet identity and Task records; the rest is operator state. A whole-home backup can contain provider credentials and CLI tokens, so encrypt it or exclude those paths. See [Deployment — What persists in the Worker home](deployment.md#what-persists-in-the-worker-home).

## Restore

Restoring each Worker's `worker/tasks/` directory matters for Result reconciliation. A missing volume, failed read, or incomplete restore cannot establish that an operator cleared a Result, so it preserves the Hub copy; only confirmed absence or emptiness after recovery clears it.

Order: stop Workers, stop the Hub, restore the Hub database and Artifact directory, restore Worker data roots, start the Hub, then start the Workers. Restore the database and `hub/artifacts/` together; a database restored without its Artifact files drops every confirmed Artifact at the next Hub startup.

1. Stop Workers and the Hub cleanly (`SIGTERM`).
2. Restore `hub/hub.sqlite` and the `hub/artifacts/` directory into `$MYRLET_HOME/hub/`.
3. Restore each Worker's `worker/` directory, including `credentials.json` and `tasks/`.
4. Restore `hub.yaml` and `worker.yaml`, keeping file modes private.
5. Start the Hub, then the Workers.
6. Verify the Worker handshake and submit one Task to confirm it reaches `finished`.

See [Operations](operations.md#troubleshooting) if a Worker stays pending or a Task stays `held`.

## Upgrade and roll back

Myrlet `0.1.0` is pre-release and has no mixed-version wire compatibility. Upgrade Hub and Workers together:

1. Stop Workers.
2. Stop the Hub.
3. Back up the Hub database, the Hub Artifact directory, service configuration, Worker credentials, and per-Task directories.
4. Deploy the new binaries or images.
5. Start the Hub, then the Workers.
6. Verify the handshake and one submitted Task being claimed to `finished`.

To roll back, stop all processes, restore the matching backup and previous binaries together, then start the Hub before the Workers. Keep Hub and Workers on the same release.

## Schema changes

An incompatible schema cutover requires a fresh `hub.sqlite`; the old database is neither rewritten nor deleted. Start the new Hub from a new database and keep the old file until you have verified the upgrade. The policy is owned by [Schema cutover](../architecture/storage.md#schema-cutover). Removing a database or Worker Task directory is destructive: confirm the exact path and take a backup first.

### Breaking change: Spaces and scoped Prompts

A release that renames the logical Workspace to Space and replaces the named Prompt catalog, Skill catalog, and ordered bindings with one Prompt per Hub/Space/Worker scope refuses to start on a pre-cutover `hub.sqlite`. It fails closed rather than rewriting or deleting the file. Migrate deliberately:

1. With the **previous** release's CLI, export the content you rely on: `myrlet prompts read <name>` for each Prompt, `myrlet skills read <name>` for each Skill, and `myrlet bindings show <scope>` for each scope.
2. Stop the Hub and keep the old `hub.sqlite`; start the new Hub from a fresh `hub.sqlite`.
3. Stop every Worker and move its `worker/tasks/` directory aside after backing it up (or start the Worker from a fresh `MYRLET_HOME`): the new Worker refuses to load pre-cutover `task.json` records rather than reinterpreting them. Confirm the exact path before moving anything.
4. The fresh database has no credentials: re-create the first Admin over Local Root (`myrlet create password --local` or `myrlet create webtoken --local`, then `myrlet login` with approval) and re-enroll and re-approve each Worker.
5. Re-create each Space you need with `myrlet create space:<id> --name <name>`.
6. Rewrite the exported guidance into one Prompt per scope and publish it with `myrlet update prompt:<scope> --file <path>`.
7. Install each Skill natively in the Harness that needs it; the Hub no longer stores Skill content.

The removed catalog and the Prompt replacement rules are owned by [Scoped Prompts and Context — Removed Catalog and Skills](../architecture/context.md#removed-catalog-and-skills); the storage policy by [Schema cutover](../architecture/storage.md#schema-cutover).
