# Harness setup guidance

**Optional guidance, not part of the Worker Core contract.** Myrlet does not install, configure, update, or authenticate a Harness. The user and their Agent decide which executable to use and how it is obtained.

Use this checklist when you want a Harness to be available to a Worker.

## What the Worker needs

1. A Harness executable that the Worker can launch.
2. The executable reachable through the Worker process's `PATH`, or an absolute `path` in `worker.yaml`.
3. A usable model or service configuration for that Harness.
4. An `executors` entry with the matching `kind` in `worker.yaml` (see [Configuration](../architecture/configuration.md#workeryaml)).
5. A successful `worker check-config`.
6. One real invocation from the Worker environment that returns the Harness's own output.

Only configure the Harness types you intend to use. A Worker can expose any nonempty subset of the supported Executor kinds.

## Suggested setup prompt

Send the following to an Agent on the Worker machine, adapting the goal to the user's environment:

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
- The chosen Harness can produce one real response from the Worker environment.
- Restarting the Worker preserves the executable and configuration where they are expected to persist.

Authentication, installation methods, package sources, model providers, and credential storage are deployment choices. This guide intentionally does not prescribe them.
