# Harness Setup

**Optional operational guidance, not part of the Worker Core contract.**

By the end of this checklist, the Worker can launch the Harness you choose, `worker check-config` passes, and one real invocation has produced a response. Myrlet does not install, configure, update, or authenticate a Harness; you and your Agent decide which executable to use and how it is obtained.

The adapter contract and launch behavior are owned by [Harness integration](../architecture/harness-integration.md); the `worker.yaml` field shape by [`worker.yaml`](../architecture/storage.md#workeryaml).

## What the Worker needs

1. A Harness executable that the Worker can launch: Claude Code (`claude`), Codex (`codex`), or Pi (`pi`).
2. The executable reachable through the Worker process's `PATH`, or an absolute `path` in `worker.yaml`.
3. A usable model or service configuration for that Harness.
4. An `executors` entry with the matching `kind` in `worker.yaml`.
5. A successful `worker check-config`.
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

Replace the placeholder Hub URL with the Worker's real Hub. The example then matches the required `worker.yaml` shape and is ready for `worker check-config` once the named executables exist.

Each kind appears at most once. The `process` kind is for tests, demos, and custom bridges; it captures no Activity and has no session.

## Install a Harness as the Worker user

The published Worker image includes Node.js 22 with `npm` and puts `~/.local/bin` from the Worker home on `PATH`; it does not include a Harness. Install an npm-distributed Harness as UID `10001`, the image's user, into the persistent home so it survives container recreation. With a stopped Worker, run a one-off container over the same home:

```bash
docker run --rm --entrypoint sh \
  -v /var/lib/myrlet-worker:/var/lib/myrlet \
  ghcr.io/myrlet/worker:edge \
  -c 'npm install -g --prefix "$HOME/.local" --ignore-scripts @earendil-works/pi-coding-agent@1.4.0'
```

With a running Compose Worker, run the same command inside it:

```bash
docker compose exec worker sh -c \
  'npm install -g --prefix "$HOME/.local" --ignore-scripts @earendil-works/pi-coding-agent@1.4.0'
```

The command writes `~/.local/bin/pi` and the package under `~/.local/lib/node_modules/`. Because the image already has `~/.local/bin` on `PATH`, the Executor needs only `- kind: pi` under `executors`; an absolute `path: /var/lib/myrlet/.local/bin/pi` also works. Pi keeps its configuration, authentication, and Sessions in `~/.pi/agent/` by its own default; do not set `PI_CODING_AGENT_DIR` in the default deployment. Configure the model provider and authenticate as the operator. The installation, configuration, and Sessions persist in the home volume; repeat the install command to upgrade.

Install as the Worker user, never as root, so the files stay owned by the same identity that launches the Harness. Claude Code and Codex can be installed the same way when you use their npm distributions. Other tools can be placed in `~/.local/bin` by an operator-managed method; their configuration then persists under the same home without a tool-specific mount.

## What a Harness does inside a Task

Once the Worker launches the Harness, it talks to Myrlet only through the execution-local `myrlet` CLI on the Worker's control socket. It never receives Hub credentials and never contacts the Hub directly.

Run `myrlet context <task-id>` once at the start, then use the same Task ID for reporting. The mandatory bootstrap, the three scoped Prompts, Progress and Result reporting, Deliverables, and continuity rules are covered in [Worker Harness Execution](worker-harness-execution.md); exact contracts are owned by [Harness integration](../architecture/harness-integration.md).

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
