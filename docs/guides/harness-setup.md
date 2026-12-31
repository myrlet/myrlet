# How do I connect Claude Code or Codex to a Myrlet Worker?

Install and authenticate `claude` or `codex` for the Worker account, then add the matching executor to `worker.yaml` using the Worker’s `PATH` or an absolute executable path. Run `myrlet check config` and verify that a real invocation returns a response.

**Optional operational guidance, not part of the Worker Core contract.** Myrlet does not install, configure, update, or authenticate a Harness; you and your Agent decide which executable to use and how it is obtained.

The adapter contract and launch behavior are owned by [Harness integration](../architecture/harness-integration.md); the `worker.yaml` field shape by [`worker.yaml`](../architecture/storage.md#workeryaml).

## Which CLI must the Worker be able to launch?

1. A Harness executable that the Worker can launch: Claude Code (`claude`), Codex (`codex`), Pi (`pi`), or an ACP-compatible agent (for example `dsh --profile acp` or `opencode acp`).
2. The executable reachable through the Worker process's `PATH`, or an absolute `path` in `worker.yaml`.
3. A usable model or service configuration for that Harness.
4. An `executors` entry with the matching `kind` in `worker.yaml`.
5. A successful `myrlet check config` (it also verifies every configured Executor executable exists, is a regular file, and is executable).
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

Each non-ACP kind appears at most once; `acp` may appear multiple times with unique `name` aliases. The `process` kind is for tests, demos, and custom bridges; it captures no Activity and has no session.

### ACP agents

`kind: acp` runs any Agent Client Protocol agent over stdio JSON-RPC 2.0. Give its executable as `path` and its invocation arguments as `args`; an omitted `path` resolves `acp` from `PATH`. A Worker may configure several named `kind: acp` instances in one `worker.yaml`: give each a unique lowercase `name` (`[a-z0-9][a-z0-9-]*`, at most 32 chars). A single unnamed entry remains valid and keeps the legacy behavior.

The Myrlet ACP client never drives an interactive approval prompt: by design it cancels every agent-initiated `session/request_permission` (and declines filesystem and terminal requests) because there is no interactive user. Configure each harness for unattended, non-interactive execution before using it with Myrlet.

**Security warning:** the non-interactive settings below deliberately remove or weaken the Harness's own approval prompts: `DSH_PERMISSION_MODE=danger-full-access`, `GOOSE_MODE=auto`, Kimi `yolo`, and Claude's permission bypass all allow unattended tool execution. `IS_SANDBOX=1` only lets the Claude CLI use its non-interactive bypass when running as root; it does **not** create a sandbox. This does not relax Myrlet's unrestricted launch model: run the Worker under a dedicated non-root OS account inside an isolated container or VM, and keep credentials out of the Task environment.

`worker.yaml` has no environment map and rejects unknown keys. The Worker inherits its own environment into launched Harnesses. Prefer a small executable wrapper as `path` that exports the required bypass variable for only that Harness and `exec`s the real binary, rather than setting it globally in the Worker service environment. The examples below show minimal Executor configurations; adjust installed paths to your environment and keep your own `hub` and other Worker settings.

Mount DeepSeek Harness (`dsh --profile acp`) and OpenCode (`opencode acp`) on one Worker:

```yaml
hub: https://hub.example.invalid
slots: 2
executors:
  - kind: acp
    name: dsh
    path: /usr/local/bin/dsh
    args: ["--profile", "acp"]
    models: [deepseek-chat]
  - kind: acp
    name: opencode
    path: /usr/local/bin/opencode
    args: ["acp"]
    models: [anthropic/claude-sonnet-4]
```

A Task selects among same-kind ACP instances with the soft `preferredExecutorName` (exact `name`) or an exact `preferredModel` match against an instance's advisory `models` list; otherwise declaration order applies. A Task's `preferredModel` is always passed unchanged to the selected agent through `session/set_model`; omit it to use the agent default.

Each entry below is a minimal single-ACP configuration; add a unique `name` to mount several ACP agents on one Worker.

#### OpenCode (`opencode acp`)

```yaml
hub: https://hub.example.invalid
slots: 2
executors:
  - kind: acp
    path: /usr/local/bin/opencode
    args: ["acp"]
```

The verified OpenCode setup needs no extra permission environment variable from Myrlet; configure OpenCode's own permissions if your installation asks for approval.

#### DeepSeek official dsh (`dsh --profile acp`)

```yaml
hub: https://hub.example.invalid
slots: 2
executors:
  - kind: acp
    path: /usr/local/bin/dsh
    args: ["--profile", "acp"]
```

Set `DSH_PERMISSION_MODE=danger-full-access` in the Worker service environment.

#### Goose (`goose acp`)

```yaml
hub: https://hub.example.invalid
slots: 2
executors:
  - kind: acp
    path: /usr/local/bin/goose
    args: ["acp"]
```

Set `GOOSE_MODE=auto` in the Worker service environment.

#### Kimi Code CLI (`kimi acp`)

```yaml
hub: https://hub.example.invalid
slots: 2
executors:
  - kind: acp
    path: /usr/local/bin/kimi
    args: ["acp"]
```

Set `default_permission_mode = "yolo"` in Kimi Code CLI's own configuration, not in `worker.yaml`.

#### Codex ACP (`@agentclientprotocol/codex-acp`)

```yaml
hub: https://hub.example.invalid
slots: 2
executors:
  - kind: acp
    path: /usr/local/bin/codex-acp
```

Install and use `@agentclientprotocol/codex-acp`; `@zed-industries/codex-acp` is deprecated. The verified setup needs no extra permission environment variable from Myrlet; configure Codex's own non-interactive permissions if its configuration prompts.

#### Claude Agent ACP (`@agentclientprotocol/claude-agent-acp`)

```yaml
hub: https://hub.example.invalid
slots: 2
executors:
  - kind: acp
    path: /usr/local/bin/claude-agent-acp
```

Install and use `@agentclientprotocol/claude-agent-acp`; `@zed-industries/claude-code-acp` is deprecated. When running as root, also set `IS_SANDBOX=1` in the Worker service environment so the Claude CLI permits non-interactive execution.

ACP supports idle `append`, `pause` through `session/cancel`, and `manual` completion. A running `append` returns `unsupported` because ACP has no Steer operation. See [Harness integration](../architecture/harness-integration.md#interactive-execution) for the full lifecycle.

## What a Harness does inside a Task

A managed Harness normally reports through the execution-local `myrlet` CLI and the Worker socket. No credential is injected. Ordinary Hub commands issued via the CLI use the launching Worker’s bound credential and actual tier; see [CLI paths](../architecture/platform.md#execution-local-cli-commands).

Run `myrlet context <task-id>` once at the start, then use the same Task ID for reporting. The mandatory bootstrap, the three scoped Prompts, per-Round Progress, the Task-wide Result, Artifacts and Links, and continuity rules are covered in [Worker Harness Execution](worker-harness-execution.md); exact contracts are owned by [Harness integration](../architecture/harness-integration.md).

A Task stays live across Rounds, so a Harness should treat each new authorized input after an idle boundary as the next Round in the same native Session. It should keep one Task-wide `result.md` across Rounds and write Progress under the current Round directory (`rounds/<number>/progress.json`). It does not number Rounds, settle them, or Finish itself; the Worker derives those boundaries from the actual serialized execution.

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
- A Task with `completionPolicy: manual` leaves the Harness usable after a settled Round (`idle`), and a further authorized `append` runs another Round in the same native Session.
- Restarting the Worker preserves the executable and configuration where they are expected to persist. A restarted Worker cannot restore a lost native control channel; a Task it cannot prove reachable reports `controlAvailable: false`.

Authentication, installation methods, package sources, model providers, and credential storage are deployment choices. This guide intentionally does not prescribe them.
