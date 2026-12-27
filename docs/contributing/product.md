# Product

## Purpose

Myrlet is a self-hosted, agent-native coordination layer for continuous work. It connects heterogeneous Workers across models, Harnesses, machines, execution environments and access boundaries, so users do not have to carry Context and results between agents by hand.

**Centralized information. Decentralized decisions. Distributed execution.**

Myrlet is not another Agent or a universal workflow engine. The [architecture contract](../architecture/README.md) owns the implemented technical boundaries; this brief owns product positioning and scope.

## Target users and primary workflow

Myrlet is designed for people who already use agents and have differentiated execution environments: developers, operators, maintainers and small teams. A useful fleet is often a small number of distinct Worker identities, not thousands of interchangeable compute nodes. Concurrency within a Worker uses Slots. The value comes from differences in capability, access, environment, model and execution lifetime.

- **Explore.** Users work in their preferred Claude Code, Codex, Pi or other Owner Agent. For work that fits one Harness, its native execution and subagent capabilities may be the best option.
- **Establish.** The Owner learns the user's mature routines, discovers Workers, and uses the headless `myrlet` CLI and documented API to configure and coordinate work, under the appropriate authorization. Guides, Skills and Prompts should let an Agent assist with installation and configuration rather than requiring users to learn an additional operational interface.
- **Operate.** Authorized Owners delegate Tasks, inspect results, choose follow-up actions and carry necessary Context between Workers. An interactive Owner serves the user's conversation; a background Owner uses the same operations and may watch for changes while the user is absent. These are usage patterns, not separate principal types or a Hub-hosted Agent runtime.
- **Observe and intervene.** As established work runs independently, the Web UI becomes the daily human-facing surface: understand what ran, what remains active, what was delivered and what requires attention. The Web UI follows an **Observe + Light Actions** boundary ([Web Surface Boundary](../architecture/platform.md#web-surface-boundary-observe-light-actions))—focused on situational awareness and low-ceremony human actions (such as operator administration, read markers, and one-shot decision responses), while leaving Task creation, dependency orchestration, and heavy authoring to the CLI and Owner Agents.

This is a CLI-first, not UI-only or UI-optional, product. Agents primarily operate it; humans primarily observe it.

## Product principles

1. **Trust Harness evolution.** We believe Harnesses are already powerful and will become more powerful. Keep integration thin and non-invasive; use native execution and passive observation rather than taking over tools, Sessions, subagents, planning or the Agent loop. Benefit from better Harnesses instead of duplicating them.
2. **Owner-driven coordination.** The Owner decides whether to delegate one Task or many, whom to use, what Context, Rounds, and outputs to exchange, and whether to retry, continue, or ask a human. Expose capabilities and facts clearly; faithfully apply the documented selection semantics without semantic routing, model optimization or business judgment in the Hub.
3. **Transparent information with explicit authority.** Make authorized information discoverable and portable through CLI/API and UI. Preserve the distinction between observations, Task state, and conclusions. Context quality and selection are the Owner's responsibility; the Hub enforces information and operation permissions. External environment isolation, credentials and least-privilege access are operator responsibilities. Profile information and prompts are not authorization boundaries.
4. **Truth over presentation.** Do not fabricate progress, outcomes, capability parity or successful actions. A finished Task is not necessarily successful; missing data and offline Workers do not prove failure or termination.
5. **Vendor independence.** Owners can use different models and Harnesses as capabilities, availability, preferences and subscription allowances change. Work is not tied to one vendor's native Session. Myrlet connects independent environments without becoming a model gateway.
6. **Continuous work with human awareness.** Mature recurring work should require less human coordination over time. Owners decide what to handle autonomously and what to escalate within user instructions and actual permissions. Humans should be able to inspect the facts and decisions that are available without returning to every native Session. The [Design](design.md) rules govern how the UI communicates them.
7. **Minimal core.** Provide useful, composable operations; do not build an orchestration language, a generic compute scheduler, a new Agent framework, or an intelligent Hub. Prefer one real Task over artificial decomposition when the native Harness can handle the work.

## Scope

The `0.1.0` contract covers the Task and Round lifecycle, logical Spaces and scoped Prompts, four fixed permission tiers, Worker enrollment and trust, official Harness execution and Activity capture, the HTTP/SSE Hub API, CLI and embedded Web UI. **Task is the unit of work; Round is the unit of interaction; Idle separates Rounds.** One Task keeps its identity, claim, and live native execution across repeated rounds, so an Owner can run Review/Fix or multi-agent discussion passes without creating a Task per pass or adding cyclic dependency edges. A Round is a durable child record with its own Progress and an independently reported, optional Round Result; the Task keeps one actively maintained Markdown Task Result. Drafts require manual release. Standalone Schedules create new Tasks at a specified time or interval. Workers can report to a persistent operator Inbox. Existing manual-completion control allows supported live Harnesses to accept further authorized input as a new Round without restoring a native Session. The [architecture contract](../architecture/README.md) owns the exact current behavior and Explicit Non-Goals.

Future Worker implementations build on the internal `worker-sdk`, which stays execution-independent: it owns verified transport, credentials, claim and reporting, and leaves execution and Round boundaries to the Worker. Public, third-party Worker implementations and Executor kinds remain discussion in [#296](https://github.com/myrlet/myrlet/issues/296). They are product directions, not shipped features or implementation authorization. The proposal must not override the current architecture.

## Portable Task results

Owners can read a Task's persisted Task Result and its per-Round Results independently of the producing Worker and decide what to pass to another Task or another Round. This enables cross-Worker collaboration without shared native Sessions or manual copy-paste. The [Task model](../architecture/task-model.md) and [authorization contract](../architecture/authorization.md#task-read-visibility) define what is stored and who may read it; relationships alone do not grant full Task, Round, or Result access.
