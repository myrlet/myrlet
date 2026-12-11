# Worker Harness Execution

**Audience:** the Harness process that executes a claimed Task. The Owner Agent that submits, observes, steers, and coordinates Tasks has a separate guide: [Owner Agent Guide](agent-integration.md).

By the end of this guide you will have bootstrapped from the captured Context, understood the three scoped Prompts, kept continuity through explicit relationships and Deliverables, and reported Progress, Result, Artifacts, Links, and completion. It is guidance, not a contract. The instructions that govern a particular Task arrive in its captured Prompts and startup prompt; exact semantics live in [Harness integration](../architecture/harness-integration.md), [Scoped Prompts and Context](../architecture/context.md), and the other authoritative references at the end. Do not fetch this site at runtime to discover mandatory behavior.

## Not the Owner Agent

- The **Owner Agent** holds the user's conversation and decisions. It submits Tasks, watches execution, appends guidance, cancels, and decides what a result means. See the [Owner Agent Guide](agent-integration.md).
- The **Worker Harness** is launched by a Worker to execute one claimed Task in a fresh native Session and a private per-Task directory. It reports through the execution-local `myrlet` CLI and never talks to the Hub directly.
- The Harness is not a second planner and does not own other Tasks. If the Task needs to change direction or scope, report that honestly instead of silently expanding it.

## Bootstrap with `myrlet context <task-id>`

Run this once at the start, using the Task ID from the startup prompt:

```bash
myrlet context '<task-id>'
```

The reply is the complete claim-captured input in one call:

- `# Hub` — the Hub Prompt, or the one line naming the scope when it is unset.
- `# Space` — the Space Prompt, or its absence line.
- `# Worker` — the Worker Prompt, or its absence line.
- `# Task` — the Task ID, title, Space, claiming Worker, relationships, tags, timeout, the original prompt and captured inputs, and a final `## Execution facts` block with the per-Task directory and the absolute Progress and Result paths.

It reads the local snapshot, works while the Hub is unreachable, and never paginates. Do not substitute your own memory of the conversation or this website for the bootstrap. The exact reply bounds are owned by [Scoped Prompts and Context — Context](../architecture/context.md#context).

## The three scoped Prompts

| Scope | Source | Responsibility |
| --- | --- | --- |
| Hub | `prompt:hub` | Fleet-wide execution instructions set by Admin; the shared baseline for every claim. |
| Space | `prompt:space:<space-id>` | Conventions and context for Tasks in this Space. |
| Worker | `prompt:worker:<worker-id>` | Execution facts and constraints that apply to this Worker. |

Each scope holds at most one Markdown Prompt. The first committed claim snapshots all three with the Task definition; editing a Prompt later changes only future claims. Follow the composition you received rather than assuming a precedence. The Prompt model is owned by [Scoped Prompts and Context — Scoped Prompts](../architecture/context.md#scoped-prompts), and startup composition by [Harness integration — Startup prompt](../architecture/harness-integration.md#startup-prompt).

## Task continuity and explicit relationships

Every Harness-backed Task starts a fresh native Session in its own per-Task directory; Myrlet `0.1.0` does not restore another Task's native Session. Continuity is explicit and Owner-driven:

- The Owner chooses `parentTaskId`, `sourceTaskId`, and sibling `dependsOn` references when submitting a follow-up or retry.
- The Harness records concrete file paths, branch and commit coordinates, and conclusions in `result.md`.
- Reusable patches or generated files are registered with `myrlet attach`, so a follow-up Task can use them without re-exploring.

See [Task model — Business retry](../architecture/task-model.md#business-retry) and [Deliverables](../architecture/deliverables.md).

## Report Progress

Write `progress.json` as one complete JSON object and sync it:

```bash
myrlet progress '<task-id>'
```

- Send a full snapshot each time; each write replaces the previous report.
- Step statuses are observations. Progress never changes Task status and is never a success or failure verdict.
- For additional instructions, read existing `progress.json`, retain stable indices and completed steps with their actual timestamps, revise unfinished steps as needed, and append steps only for new work. Keep one complete Task-level snapshot, not separate Progress per message or turn.
- `estimateMin` is a duration estimate, not a deadline; do not derive deadlines from it.
- A local receipt does not prove Hub storage. `hubConfirmed` is true only for a confirmed write, and an absent report is only an observation.

The file shape is owned by [Harness integration — Progress and Result files](../architecture/harness-integration.md#progress-and-result-files).

## Report Result and completion

Write `result.md` with the latest Markdown report, then reconcile it:

```bash
myrlet result '<task-id>'
myrlet result '<task-id>' --check
myrlet result '<task-id>' --status
```

`result` syncs the latest value; `--check` asks for advisory Markdown feedback; `--status` compares the local and Hub copies. When the work is finished, run:

```bash
myrlet done '<task-id>'
```

`done` reports that the Harness finished its current work and requests Result reconciliation; it is not a Close command. Finish is reported only when the Worker observes execution end; a missing `done` does not fabricate a Finish or block one. Result keeps its latest-value hash/stamp semantics and has no history.

Planned manual completion ([#284](https://github.com/myrlet/myrlet/issues/284)) keeps the same Harness available after settlement; it requires no hold tool, shell wait loop or artificial Progress step. End the current turn normally. This behavior is not yet available in current binaries.

## Register Artifacts and Links

Deliverables are explicit: a file becomes an Artifact only after `attach`, and a URL becomes a Link only after `link`.

```bash
myrlet attach '<task-id>' ./dist/report.pdf
myrlet link '<task-id>' https://example.com/report --title 'Report'
myrlet detach '<task-id>' '<artifact-id>'
myrlet unlink '<task-id>' '<link-id>'
```

- Paths for `attach` are relative to the Harness working directory.
- The Worker validates and stages the file, then uploads it; the Hub verifies exact length and SHA-256 before the Artifact is downloadable.
- `deliverableOutcome` is `confirmed`, `pending` (retryable, including while disconnected), or `rejected` (permanently refused, local intent discarded). `hubConfirmed` is true only for `confirmed`.
- Artifacts persist with the Task independently of raw-log archive retention. The Hub never fetches, proxies, or caches a Link.

The full model and HTTP behavior are owned by [Deliverables](../architecture/deliverables.md) and [Hub API](../architecture/hub-api.md). Raw stdout archiving is owned by [Harness integration — Raw Task archive](../architecture/harness-integration.md#raw-task-archive).

## Boundaries

- The Harness receives no Hub credential; all reporting goes through the Worker control socket.
- Myrlet does not sandbox execution. Work within the Worker's intended environment and the captured Prompts.
- This website is supplementary. Do not treat it as Prompt storage or a runtime dependency.
- Do not make incidental changes to Myrlet source or Hub state, and never edit another Task's directory. Source changes that the assigned Task explicitly requires are allowed; keep them scoped to that Task and its captured Prompts.

## Authoritative references

- [Harness integration](../architecture/harness-integration.md)
- [Scoped Prompts and Context](../architecture/context.md)
- [Task model](../architecture/task-model.md)
- [Deliverables](../architecture/deliverables.md)
- [Worker protocol](../architecture/worker-protocol.md)
- [CLI reference](../../skills/myrlet/references/cli.md)
- [Myrlet Agent Skill](../../skills/myrlet/SKILL.md)
