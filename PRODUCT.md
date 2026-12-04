# Product

## Purpose

Myrlet is a self-hosted, single-Hub Task Broker connecting developers, operators, and Owner Agents to heterogeneous machines and Harnesses. It makes cross-host work durable, authorized, claimable, and observable without turning the Hub into an Agent planner, workflow engine, or execution sandbox.

The normative product and technical boundaries live in the [architecture contract](docs/architecture/README.md). This brief states product positioning and scope; it does not restate the contract.

## Target users and primary workflow

- **Owner Agents** inspect Tasks and Workers, submit work, diagnose why a Task is waiting, and explicitly decide dependency changes, cancellation, or business retries.
- **Execution Harnesses** receive the Task and Claim identity, write Progress and a Markdown Result, and call `myrlet done` when their work finishes. The Worker observes execution end and owns communication with the Hub.
- **Human operators** use the Web UI to observe Tasks and results, manage Workers and credentials, and administer the Hub.

## Product principles

An agent should be able to discover each supported operation, see who acts on it, and inspect the facts that explain its outcome. When work is blocked, expose the reason and the actions available to the caller. Decisions to relax requirements, change dependencies, or retry work belong to the Agent.

1. **Preserve authority and truth**: Task coordination state (`held`, `queued`, `dispatched`, `finished`, `cancelled`), Claim state, and Harness-authored Progress and Result stay distinct. Never display `finished` as success or `cancelled` as system failure.
2. **Make uncertainty visible**: Offline Workers, missing Progress, and stale reports are shown explicitly—never fabricated as zeros, running states, or outcomes.
3. **Calm, dense UI**: The Web UI follows the [UI Design System](docs/design/ui-system.md): restrained surfaces, explicit state, accessible-without-color status labels, and no decorative animation.
4. **Keep V1 focused**: Use the read-only Board and List, Task Inspector, and Worker management to observe work. Graph editing, saved view managers, and workflow builders are outside this scope.

## Scope

V1 (`0.1.0`) covers the Task lifecycle, logical Workspaces, Hub-managed prompt and skill context, three permission tiers, Worker enrollment and trust, Harness execution and Activity capture, the HTTP/SSE Hub API, three binaries, prebuilt container images, and the embedded Web UI. The [architecture contract](docs/architecture/README.md) owns the exact boundaries and lists the Explicit V1 Non-Goals.

## Portable Task results

An Owner who delegates a review can read the Harness's Markdown findings from Task detail even after the producing Worker disconnects. The Worker publishes the latest Result content, compares it by content hash, and clears the Hub copy after confirming an empty or deleted file. Result, Progress, and end of handling remain independent observations; the Owner decides what the work means.

A future attachment feature could let an operator download a generated chart or PDF. That proposal would add safe inline previews, downloads, and authorization for both Markdown and files. Artifact storage, verification, retention, and preview limits remain outside this contract.
