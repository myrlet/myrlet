# Worker Harness Execution

**Audience:** the Harness process that executes a claimed Task. The Owner Agent that submits, observes, pauses, and coordinates Tasks has a separate guide: [Owner Agent Guide](agent-integration.md).

By the end of this guide you will have bootstrapped from the captured Context, understood the three scoped Prompts, kept continuity through explicit relationships and Rounds, and reported per-Round Progress, the Task Result, registered Artifacts and Links, and completion. It is guidance, not a contract. The instructions that govern a particular Task arrive in its captured Prompts and startup prompt; exact semantics live in [Harness integration](../architecture/harness-integration.md), [Scoped Prompts and Context](../architecture/context.md), and the other authoritative references at the end. Do not fetch this site at runtime to discover mandatory behavior.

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
- `# Task` — the Task ID, title, Space, claiming Worker, relationships, tags, timeout, the original prompt and captured inputs, and a final `## Execution facts` block with the Worker-owned Task directory and the Rounds directory, the Result path and, only while a Round is open, its Progress path.

It reads the local snapshot, works while the Hub is unreachable, and never paginates. Do not substitute your own memory of the conversation or this website for the bootstrap. The exact reply bounds are owned by [Scoped Prompts and Context — Context](../architecture/context.md#context).

## The three scoped Prompts

| Scope | Source | Responsibility |
| --- | --- | --- |
| Hub | `prompt:hub` | Fleet-wide execution instructions set by Admin; the shared baseline for every claim. |
| Space | `prompt:space:<space-id>` | Conventions and context for Tasks in this Space. |
| Worker | `prompt:worker:<worker-id>` | Execution facts and constraints that apply to this Worker. |

Each scope holds at most one Markdown Prompt. The first committed claim snapshots all three with the Task definition; editing a Prompt later changes only future claims. Named Prompts stored outside these scopes are never delivered automatically or shown in Context as an extra scope; their text can be part of the submitted Task prompt, including via a Role. Follow the composition you received rather than assuming a precedence. The Prompt model is owned by [Scoped Prompts and Context — Scoped Prompts](../architecture/context.md#scoped-prompts), and startup composition by [Harness integration — Startup prompt](../architecture/harness-integration.md#startup-prompt).

## Task continuity and Rounds

Every Harness-backed Task starts a fresh native Session in its own per-Task directory; Myrlet `0.1.0` does not restore another Task's native Session. Continuity inside one Task is by Round; continuity between Tasks is explicit and Owner-driven:

- A Task stays live across Rounds. The Worker, not you, owns Round boundaries: a Round opens on actual execution and settles when the serialized execution becomes idle, and a new Round opens only when further accepted input actually runs after a real idle boundary.
- Steered input that runs without an intervening idle stays in the same Round. A Round is a deliverable checkpoint: the Worker settles it after the native foreground turn completes and no explicitly tracked child agent (for example Claude Code Agent/Subagent work or Codex managed child threads) remains active. Ordinary background shell commands, servers, tests, tail/watch monitors and generic notifications do not keep the same Round open; still wait for and use results you need before ending your turn, because settlement fixes the Round boundary, even if the independent Result report arrives later and late work is not attributed to it. A later real foreground turn belongs to a new Round; a notification alone does not create one. Do not try to create, number, or close Rounds yourself, and do not assume a new prompt always means a new Round.
- The Owner chooses `parentTaskId`, `sourceTaskId`, and sibling `dependencies` when submitting a separate follow-up or retry.
- Record concrete file paths, branch and commit coordinates, and conclusions in the Task-wide `result.md`.
- Register reusable patches or generated files with `myrlet attach`, so follow-up work can use them without re-exploring.

See [Task model — Business retry](../architecture/task-model.md#business-retry) and [Deliverables](../architecture/deliverables.md).

### If you are not a native Harness

The common Worker contract ends at the Round. A Worker without a Harness, Session, Turn, tool calls, or token telemetry still executes Tasks and reports Rounds: it observes its own actual work boundaries, captures its real final output for the Round Result, and reports ordered lifecycle events through the execution-independent `worker-sdk`. The SDK's reporter sends lifecycle reports with `post_lifecycle` (replacing the former finish call), and clients can read `rounds`/`round`, while `activity` is Task-global with no Round filter and callers filter client-side by each item's optional `roundNumber`. A lifecycle report is one monotonic `seq` starting at 1; the Hub keeps the latest accepted sequence and digest, and returns `LifecycleReceipt { taskId, seq, duplicate }` so an exact retry is idempotent and a stale, gapped, or conflicting report is refused. Native Turn grouping is optional observation; when a Turn boundary is unavailable, leave it absent rather than inventing one, and do not infer Round completion from a single native Turn end. The [Worker protocol](../architecture/worker-protocol.md) and [Harness integration](../architecture/harness-integration.md) own the exact contract.

## Report Progress

If Context says `Current Round: none` (`progressFile: null`), wait for a Round to open and read Context again. Otherwise write a complete snapshot at the reported `rounds/<number>/progress.json` path. For example:

```json
{"progress":[{"index":1,"title":"Run checks","status":"running","estimateMin":5}]}
```

Then sync it:

```bash
myrlet progress '<task-id>'
```

- The Worker resolves the current Round locally from its own serialized state; you supply no path, Round number, or body. A delayed write to an old Round directory cannot corrupt a newer Round.
- Send the full snapshot for that Round each time; each write replaces the previous report for the same Round.
- Step indices are Round-local. Step statuses are observations. Progress never changes Task status and is never a success or failure verdict.
- For additional instructions inside the same Round, read the existing `progress.json`, retain stable indices and completed steps with their actual timestamps, revise unfinished steps as needed, and append steps only for new work. Do not carry one Round's steps into another Round.
- `estimateMin` is a duration estimate, not a deadline; do not derive deadlines from it. Progress is optional; there is no mandatory telemetry.
- A local receipt does not prove Hub storage. `hubConfirmed` is true only for a confirmed write, and an absent report is only an observation. Unreported Progress stays unknown on the Hub rather than zero.

The file shape is owned by [Harness integration — Progress and Result files](../architecture/harness-integration.md#progress-and-result-files).

## Report the Task Result and completion

Write `result.md` with the Task-wide Markdown report, then reconcile it:

```bash
myrlet result '<task-id>'
myrlet result '<task-id>' --check
myrlet result '<task-id>' --status
```

`result` syncs the latest value; `--check` asks for advisory Markdown feedback; `--status` compares the local and Hub copies. `result.md` is one Task-wide value maintained by append or replace across Rounds; it is never reset per Round and is not a concatenation of Round Results. When the work is finished, run:

```bash
myrlet done '<task-id>'
myrlet done '<task-id>' --close
```

`done` reports that the Harness finished its current work and requests Result reconciliation. With `--close`, the Worker first reconciles the Result and then requests graceful Close for this Worker's locally claimed Task: the current Round drains normally, the active turn is never force-killed, an already closing or terminal Task is idempotent, and an `auto` Task treats it as harmless. Finish is reported only when the Worker observes execution end or a definite no-launch outcome; a missing `done` does not fabricate a Finish or block one. Do not report Round settlement yourself: the Worker derives each settled Round and its immutable Round Result from the actual serialized execution, capturing the real final complete output at the settlement boundary rather than a moving tail sampled later. A Round Result may be absent when there is no complete output; never invent one. A start that conclusively fails to launch produces no Round.

For a `manual` completion Task the same Harness stays available after settlement; it requires no hold tool, shell wait loop or artificial Progress step. End the current turn normally.

## Register Artifacts and Links

Artifacts and Links are explicit: a file becomes an Artifact only after `attach`, and a URL becomes a Link only after `link`.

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

- The Worker does not inject a Hub credential. Use its local socket for managed reporting; [Pull execution](agent-integration.md#pull-worker-execution-without-a-daemon-cli-and-mcp) is a separate workflow.
- Myrlet does not sandbox execution. Work within the Worker's intended environment and the captured Prompts.
- Do not create control input for yourself. Live control can come from Admin, an `owner` or a Worker with `collaborate` on this Space.
- This website is supplementary. Do not treat it as Prompt storage or a runtime dependency.
- Do not make incidental changes to Myrlet source or Hub state, and never edit another Task's directory or another Round's directory. Source changes that the assigned Task explicitly requires are allowed; keep them scoped to that Task and its captured Prompts.

## Authoritative references

- [Harness integration](../architecture/harness-integration.md)
- [Scoped Prompts and Context](../architecture/context.md)
- [Task model](../architecture/task-model.md)
- [Deliverables](../architecture/deliverables.md)
- [Worker protocol](../architecture/worker-protocol.md)
- [CLI reference](../../skills/myrlet/references/cli.md)
- [Myrlet Agent Skill](../../skills/myrlet/SKILL.md)
