# Product

## Purpose

Myrlet is a self-hosted, single-Hub Task Broker connecting developers, operators, and Owner Agents to heterogeneous machines and Harnesses. It makes cross-host work durable, authorized, claimable, and observable without turning the Hub into an Agent planner, workflow engine, or execution sandbox.

The normative product and technical boundaries live in the [architecture contract](docs/architecture/README.md). This brief states product positioning and scope; it does not restate the contract.

## Target users and primary workflow

Myrlet is CLI-first: day-to-day Task coordination flows through an Owner Agent calling the headless `myrlet` CLI, while the built-in Web UI serves as a fleet monitor and administration console.

- **Owner Agents (your coding Harness)** hold the user's stateful conversation, multi-turn planning, pauses to rethink, and cross-day context (typically in a local Claude Code, Codex, or Pi session, or—in a later iteration—an optional client-boundary Owner Harness for mobile or hosts without a local Harness). They call `myrlet` to inspect Tasks and Workers, submit work, send in-flight `append` messages to active Tasks when minor course corrections are needed, diagnose why a Task is waiting, and explicitly decide dependency changes, cancellation, or follow-up/retry Tasks (`sourceTaskId`).
- **Execution Harnesses** run one autonomous, fresh native Session per claimed Task in an isolated Worker directory, write Progress and a Markdown Result (plus explicit Artifacts and Links), and call `myrlet done` when their work finishes. The Worker observes execution end and owns communication with the Hub.
- **Human operators** use the Web UI as a read-only Task and fleet monitor plus administration surface — observing Tasks, dependencies, Activity, and Deliverables, managing Workers, pairing, capabilities, and scoped Prompts, and administering credentials and trust policy. Task submission and live Harness interaction stay out of the Web UI.

## Product principles

An agent should be able to discover each supported operation, see who acts on it, and inspect the facts that explain its outcome. When work is blocked, expose the reason and the actions available to the caller. Decisions to relax requirements, change dependencies, or retry work belong to the Agent.

1. **Preserve authority and truth**: Task coordination state (`held`, `queued`, `dispatched`, `finished`, `cancelled`), Claim state, and Harness-authored Progress and Result stay distinct. Never display `finished` as success or `cancelled` as system failure.
2. **Make uncertainty visible**: Offline Workers, missing Progress, and stale reports are shown explicitly—never fabricated as zeros, running states, or outcomes.
3. **Calm, dense UI**: The Web UI follows the [UI Design System](DESIGN.md#web-ui-design-system): restrained surfaces, explicit state, accessible-without-color status labels, and no decorative animation.
4. **Keep the release focused**: Use the read-only Board, List, and Task Inspector to observe work and Deliverables, and use per-scope Prompt management and Worker management to configure the fleet. Task coordination and in-flight `myrlet append` steering belong to the CLI; graph editing, saved view managers, workflow builders, and browser-based Task or live-Harness controls are outside this scope.

## Scope

Release `0.1.0` covers the Task lifecycle, logical Spaces with scoped Markdown Prompts, three permission tiers, Worker enrollment and trust, Harness execution and Activity capture, the HTTP/SSE Hub API, three binaries, prebuilt container images, and the embedded Web UI. The [architecture contract](docs/architecture/README.md) owns the exact boundaries and lists the Explicit Non-Goals.

## Portable Task results

An Owner who delegates a review can read the Harness's Markdown findings from Task detail even after the producing Worker disconnects. The Worker publishes the latest Result content, compares it by content hash, and clears the Hub copy after confirming an empty or deleted file. Result, Progress, and end of handling remain independent observations; the Owner decides what the work means.
