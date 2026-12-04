# Developer Quickstart

Local source-development setup. For deployment, see [Deployment](deployment.md).

> Pre-release: commands follow the [#41 contract](https://github.com/myrlet/myrlet/issues/41); parts of it are still being implemented.

## Prerequisites

- Git and stable Rust (`rustfmt`, `clippy`).
- A free local port (default Hub port: `4140`).
- No LLM key is required for workspace checks or Process Executor tests.

## 1. Verify Workspace

```bash
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
```

## 2. Start Local Hub

Use an absolute `MYRLET_HOME` on a local filesystem, outside the Git checkout (startup rejects roots inside a repository; the layout is owned by [Storage](../architecture/storage.md)):

```bash
export MYRLET_HOME="$HOME/.local/share/myrlet"
export MYRLET_ADMIN_TOKEN='replace-with-local-admin-token'

cargo run -p myrlet-hub            # runs the `hub` binary
```

Check liveness:

```bash
curl --fail-with-body http://127.0.0.1:4140/v1/health
```

## 3. Enroll and Start Worker

In a second terminal (export the same `MYRLET_HOME` and `MYRLET_ADMIN_TOKEN`):

```bash
export MYRLET_HUB_URL='http://127.0.0.1:4140'

# `-p myrlet-cli` runs the `myrlet` binary; `-p myrlet-worker-daemon` runs `worker`.
code="$(cargo run --quiet -p myrlet-cli -- --json workers enroll | jq -er '.enrollmentCode')"
printf '%s\n' "$code" | cargo run -p myrlet-worker-daemon -- pair --hub-url "$MYRLET_HUB_URL"
```

Create `$MYRLET_HOME/worker/worker.yaml` with the flat Worker-level shape (the shape is owned by [Configuration — worker.yaml](../architecture/configuration.md#workeryaml)):

```yaml
hub: http://127.0.0.1:4140
slots: 2
executors:
  - kind: claude
```

The Hub enables the **Worker approval** gate by default, so a freshly paired Worker is `pending`
and claims nothing until an Admin approves it (see [Authorization — Worker trust and approval](../architecture/authorization.md#worker-trust-and-approval)). Validate the file, approve the Worker, then run it:

```bash
cargo run -p myrlet-worker-daemon -- check-config

worker_id="$(cargo run --quiet -p myrlet-cli -- --json workers list | jq -er '.workers[0].workerId')"
cargo run --quiet -p myrlet-cli -- --json workers approve "$worker_id"

unset MYRLET_ADMIN_TOKEN
cargo run -p myrlet-worker-daemon
```

The Hub schedules against the latest inventory the Worker reports, so there is no configuration-apply step. A later scheduling change to `worker.yaml` is picked up live: the Worker validates the new file, reconnects, and presents the new inventory in `worker.hello`, which applies immediately (see [Worker protocol — Scheduling-change reload](../architecture/worker-protocol.md#scheduling-change-reload)).

## 4. Submit a Task

In a third terminal:

```bash
export MYRLET_HUB_URL='http://127.0.0.1:4140'
export MYRLET_ADMIN_TOKEN='replace-with-local-admin-token'

cargo run -p myrlet-cli -- tasks submit \
  --idempotency-key local-task-1 \
  --title 'Verify local Worker' \
  --prompt 'Run the configured Executor'

cargo run -p myrlet-cli -- events watch
```

Submission authorizes the Task; readiness and `blockedBy` behavior are owned by [Task model — Submission and readiness](../architecture/task-model.md#submission-and-readiness): with no earlier prerequisites the Task becomes `queued`, the Hub wakes an eligible Worker, and that Worker claims it for a free Slot.

A Harness may optionally write its execution steps to `$MYRLET_HOME/worker/tasks/<task-id>/progress.json` and run `myrlet progress sync <task-id>` after each complete write (see [Harness integration — Progress steps](../architecture/harness-integration.md#progress-steps) and [Worker protocol — Progress sync](../architecture/worker-protocol.md#progress-sync)). It may also write the final Markdown result to `$MYRLET_HOME/worker/tasks/<task-id>/result.md`. The Worker reconciles the latest values to the Hub (see [Harness integration — Progress and Result files](../architecture/harness-integration.md#progress-and-result-files)); `tasks show <task-id>` lists the ordered steps, and the Web Task Detail shows them with the Harness's own times, even if the Worker later goes offline. The Harness asks the Worker to sync and finish by running `myrlet done <task-id>` before exit.

## Next Steps

- [Owner Agent integration](agent-integration.md) — recommended CLI/HTTP loop for an external Owner Agent.
- [Agent Skill](../../skills/myrlet/SKILL.md) · [CLI Reference](../../skills/myrlet/references/cli.md) — installable Agent instructions and exact command syntax.
- [Deployment](deployment.md) — native binaries, pre-built container images (`ghcr.io/myrlet/{hub,worker,myrlet}`), TLS, and backup/rollback.
- [Architecture contract](../architecture/README.md) — the normative V1 source of truth.
- Maintainers: [contributor runbooks](../contributing/README.md) — CI and E2E verification boundaries on GitHub.
