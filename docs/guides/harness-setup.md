# Harness Setup

**Optional operational guidance, not part of the Worker Core contract.** Myrlet does not install, configure, update, or authenticate a Harness. The user and their Agent decide which executable to use and how it is obtained.

Use this checklist when you want a Harness to be available to a Worker. The adapter contract and launch behavior are owned by [Harness integration](../architecture/harness-integration.md); the `worker.yaml` field shape by [`worker.yaml`](../architecture/storage.md#workeryaml).

## What the Worker needs

1. A Harness executable that the Worker can launch: Claude Code (`claude`), Codex (`codex`), or Pi (`pi`).
2. The executable reachable through the Worker process's `PATH`, or an absolute `path` in `worker.yaml`.
3. A usable model or service configuration for that Harness.
4. An `executors` entry with the matching `kind` in `worker.yaml`.
5. A successful `worker check-config`.
6. One real invocation from the Worker environment that returns the Harness's own output.

Only configure the Harness types you intend to use. A Worker can expose any nonempty subset of the supported Executor kinds. The first configured Executor is the default.

An Executor may also declare `models`: an advisory list of native CLI model strings that Task submitters can choose from. The list is operator-maintained; Myrlet never probes, installs, or verifies it, the Harness default applies when it is absent or empty, and a Task may still request any value. See [`worker.yaml`](../architecture/storage.md#workeryaml).

A Harness Executor may also set `sessionDir`, a read-only locator for that Harness's native Session store. Give it an absolute path or one beginning with `~/` (expanded against the Worker's own home); relative paths and the `process` Executor are rejected. When it is omitted, the Worker uses the Harness default (`~/.claude/projects` or `$CLAUDE_CONFIG_DIR/projects`; `~/.codex/sessions` or `$CODEX_HOME/sessions`; `~/.pi/agent/sessions` or `$PI_CODING_AGENT_SESSION_DIR`). `sessionDir` is only used to look up a preferred native Session for reuse; it is never passed to the Harness as a storage override, never reported in Worker inventory, and changes apply to newly started Tasks after a reload.

Example `worker.yaml`:

```yaml
hub: https://hub.example.invalid
slots: 2
executors:
  - kind: claude
    path: /usr/local/bin/claude
    models: [claude-sonnet-5-5, claude-opus-5-5]
    sessionDir: /srv/myrlet/claude-sessions
  - kind: codex
    models: [gpt-5-codex]
```

Replace the placeholder Hub URL with the Worker's real Hub. The example then matches the required `worker.yaml` shape and is ready for `worker check-config` once the named executables exist.

Each kind appears at most once. The `process` kind is for tests, demos, and custom bridges; it captures no Activity and has no session.

## What a Harness does inside a Task

Once the Worker launches the Harness, the Harness reports through the execution-local `myrlet` CLI on the Worker's control socket; it never receives Hub credentials and never talks to the Hub directly. Start every Task by running `myrlet context <task-id>` once; every other command names the same Task ID from the startup prompt. Exact flags and reply semantics are owned by the [CLI reference](../../skills/myrlet/references/cli.md); the reporting contract by [Harness integration](../architecture/harness-integration.md).

```bash
myrlet context '<task-id>'                      # the complete Hub/Space/Worker/Task Context, read once
myrlet progress '<task-id>'                     # after each complete progress.json write
myrlet result '<task-id>'                       # reconcile the Hub Result copy now
myrlet result '<task-id>' --check               # advisory Markdown feedback
myrlet result '<task-id>' --status              # compare the local and Hub Result copies
myrlet attach '<task-id>' ./dist/report.pdf
myrlet link '<task-id>' https://example.com/report
myrlet done '<task-id>'                         # signals work finished; requests Result reconciliation
```

- **Context** is the complete claim-captured input in one call: `# Hub`, `# Space`, `# Worker`, and `# Task` Markdown sections, including the Task's own prompt and the system-owned execution instructions. It reads the local snapshot, works while the Hub is unreachable, and never paginates. See [Scoped Prompts and Context — Context](../architecture/context.md#context).
- **Progress** is one complete JSON plan written to `progress.json`; the Worker validates it and reconciles the latest snapshot. Progress never changes Task status.
- **Result** is the latest Markdown written to `result.md`; the Worker is the only component that reads and syncs it. `done` signals that the Harness finished its work and requests Result reconciliation; Finish is reported only when the Worker observes execution end. A missing `done` does not block Finish.
- **Deliverables** are explicit: a file becomes an Artifact only after `attach`, and a URL becomes a Link only after `link`. The Worker stages the file and uploads it; the Hub verifies length and SHA-256 before it is downloadable.
- The local receipt and Hub confirmation are separate facts; a printed local receipt does not prove the Hub stored the value. `hubConfirmed` is true only for a confirmed write.

## Run it in the Worker environment

A Harness must be installed and authenticated under the same OS account and container or VM that runs the Worker. Myrlet launches it in one unrestricted mode, so the Worker itself must be isolated externally; see [Security operations](security.md) and [Authorization — Non-Invasive Harness Boundary](../architecture/authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox).

## Suggested setup prompt

Send the following to an Agent on the Worker machine, adapting the goal to the environment:

```text
Prepare one of Myrlet's supported Harnesses for this Worker.

First inspect the Worker runtime, its PATH, and the current worker.yaml. Determine what is already installed and usable. Install or configure the selected Harness only if needed, and keep credentials out of the repository, Task prompts, and logs.

When finished:
1. Tell me the executable path for each configured Harness.
2. Show the exact executor entries I should add to worker.yaml.
3. Run worker check-config.
4. Make one real invocation through the Harness.
5. Report what was verified and anything that remains unavailable.

Do not modify Myrlet source code or treat a Harness installation as part of Worker Core.
```

## Verification checklist

- The command found by the Worker runtime is the intended executable.
- `worker.yaml` names the supported `kind` and, when needed, the executable `path`.
- `worker check-config` succeeds without exposing credentials.
- The chosen Harness produces one real response from the Worker environment.
- Restarting the Worker preserves the executable and configuration where they are expected to persist.

Authentication, installation methods, package sources, model providers, and credential storage are deployment choices. This guide intentionally does not prescribe them.
