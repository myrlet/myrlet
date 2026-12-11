# Harness Setup

**Optional operational guidance, not part of the Worker Core contract.**

By the end of this checklist, the Worker can launch the Harness you choose, `myrlet check config` passes, and one real invocation has produced a response. Myrlet does not install, configure, update, or authenticate a Harness; you and your Agent decide which executable to use and how it is obtained.

The adapter contract and launch behavior are owned by [Harness integration](../architecture/harness-integration.md); the `worker.yaml` field shape by [`worker.yaml`](../architecture/storage.md#workeryaml).

## What the Worker needs

1. A Harness executable that the Worker can launch: Claude Code (`claude`), Codex (`codex`), or Pi (`pi`).
2. The executable reachable through the Worker process's `PATH`, or an absolute `path` in `worker.yaml`.
3. A usable model or service configuration for that Harness.
4. An `executors` entry with the matching `kind` in `worker.yaml`.
5. A successful `myrlet check config`.
6. One real invocation from the Worker environment that returns the Harness's own output.

Only configure the Harness types you intend to use. A Worker can expose any nonempty subset of the supported Executor kinds. The first configured Executor is the default.

An Executor may also declare `models`: an advisory list of native CLI model strings that Task submitters can choose from. The list is operator-maintained; Myrlet never probes, installs, or verifies it, the Harness default applies when it is absent or empty, and a Task may still request any value. See [`worker.yaml`](../architecture/storage.md#workeryaml).

Example `worker.yaml`:

```yaml
hub: https://hub.example.invalid
slots: 2
executors:
  - kind: claude
    path: /usr/local/bin/claude
    models: [claude-sonnet-5-5, claude-opus-5-5]
  - kind: codex
    models: [gpt-5-codex]
```

Replace the placeholder Hub URL with the Worker's real Hub. The example then matches the required `worker.yaml` shape and is ready for `myrlet check config` once the named executables exist.

Each kind appears at most once. The `process` kind is for tests, demos, and custom bridges; it captures no Activity and has no session.

## What a Harness does inside a Task

Once the Worker launches the Harness, it talks to Myrlet only through the execution-local `myrlet` CLI on the Worker's control socket. It never receives Hub credentials and never contacts the Hub directly.

Run `myrlet context <task-id>` once at the start, then use the same Task ID for reporting. The mandatory bootstrap, the three scoped Prompts, Progress and Result reporting, Deliverables, and continuity rules are covered in [Worker Harness Execution](worker-harness-execution.md); exact contracts are owned by [Harness integration](../architecture/harness-integration.md).

## Point the Worker at native Session storage (optional)

By default Myrlet launches each Task in a fresh native Session and describes work only from the Harness's stdout. It does not read the Harness's Session files. You can declare that Harness's Session root in `worker.yaml` so the Worker is configured to locate a Task's Session and confirm it is readable:

```yaml
hub: https://hub.example.invalid
slots: 1
executors:
  - kind: pi
    sessionDir: /srv/pi/agent/sessions
  - kind: codex
    sessionDir: /srv/codex-home/sessions
  - kind: claude
    sessionDir: /srv/claude-config/projects
```

The directory must be absolute and readable by the Worker's OS user, and must point at the root your installed Harness already writes. Verified roots for the versions Myrlet tested (Pi `1.6.0`, Claude Code `2.1.340`, Codex CLI `0.174.0`):

| Harness | `sessionDir` root | File the Worker locates |
| --- | --- | --- |
| Pi | `<PI_CODING_AGENT_DIR>/sessions` (default `~/.pi/agent/sessions`) | `<cwd>/<timestamp>_<sessionId>.jsonl` |
| Claude Code | `<CLAUDE_CONFIG_DIR>/projects` (default `~/.claude/projects`) | `<cwd>/<sessionId>.jsonl` |
| Codex | `<CODEX_HOME>/sessions` (default `~/.codex/sessions`) | `YYYY/MM/DD/rollout-<timestamp>-<threadId>.jsonl` |

`sessionDir` is a **read locator, not a storage override**: Myrlet never sets `HOME`, `PI_CODING_AGENT_DIR`, `CLAUDE_CONFIG_DIR`, `CODEX_HOME`, or a Harness flag, and never writes, renames, moves, or deletes a Session file. Install and configure each Harness with its own supported settings, then tell the Worker where that Harness already persists Sessions.

**This release accepts and validates `sessionDir` and ships a resolver, but no Task runtime path calls it yet.** A Task therefore records no Session location or diagnostic. The resolver matches the native Session ID the Worker observes from stdout against the verified file name under the configured root and opens the file once to confirm read access, without reading any record. It is bounded and never follows a symlink; an incomplete search never claims a unique match. It never reads, parses, reports, or uploads Session contents, never adds a Session item to Activity, and never changes Task status. Omitting `sessionDir` leaves behavior unchanged, and a missing or unreadable directory never affects execution.

For a containerized Worker, mount the same directory the Harness writes. A read-only mount is enough when the Harness writes it independently:

```yaml
# docker compose, Worker service
volumes:
  - /srv/pi/agent:/srv/pi/agent:ro
```

The mount must be readable by the Worker's UID, which must also be the identity that runs the Harness when both share the tree. Exposing a Harness's whole configuration directory also exposes its credentials to the Worker user; prefer mounting only the Session root where the Harness allows it, and see [Security](security.md) for the shared-UID boundary. The operator owns Session persistence, retention, and backups.

Limits: only the three supported Harness kinds and only the current Task's own Session; location and read-access verification only, with a fixed directory-entry budget and no symlink following.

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
3. Run `myrlet check config`.
4. Make one real invocation through the Harness.
5. Report what was verified and anything that remains unavailable.

Do not modify Myrlet source code or treat a Harness installation as part of Worker Core.
```

## Verification checklist

- The command found by the Worker runtime is the intended executable.
- `worker.yaml` names the supported `kind` and, when needed, the executable `path`.
- `myrlet check config` succeeds without exposing credentials.
- The chosen Harness produces one real response from the Worker environment.
- Restarting the Worker preserves the executable and configuration where they are expected to persist.

Authentication, installation methods, package sources, model providers, and credential storage are deployment choices. This guide intentionally does not prescribe them.
