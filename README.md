<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/myrlet-mark-inverse.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/brand/myrlet-mark.svg">
    <img src="assets/brand/myrlet-mark.svg" alt="Myrlet" width="168">
  </picture>
</p>

<h1 align="center">Myrlet</h1>

<p align="center">
  <strong>Your machines. Your agents. Your workflows.</strong><br>
  A self-hosted, agent-native Task Broker that connects your existing agents across models, machines, and access boundaries.
</p>

<p align="center">
  <a href="https://github.com/myrlet/myrlet/actions"><img src="https://img.shields.io/badge/status-pre--release%200.1.0-f59e0b" alt="Pre-release 0.1.0"></a>
  <img src="https://img.shields.io/badge/written%20in-Rust-000000?logo=rust" alt="Written in Rust">
  <img src="https://img.shields.io/badge/storage-single%20SQLite-0f766e" alt="Single SQLite">
  <a href="LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-2563eb" alt="MIT or Apache-2.0"></a>
</p>

<p align="center">
  <a href="#the-idea">The Idea</a> ·
  <a href="#what-it-unlocks">What It Unlocks</a> ·
  <a href="#built-to-stay-out-of-the-way">Design</a> ·
  <a href="#try-it-with-your-agent">Try With Your Agent</a> ·
  <a href="docs/architecture/README.md">Architecture</a> ·
  <a href="skills/myrlet/SKILL.md">Agent Skill</a>
</p>

---

## The Idea

We believe Harnesses are already powerful, and they will only become more powerful. You should not have to give up your preferred Harness, model, machine, tools, or subscription to make them work together.

What is still fragmented is the work between them: copying a design into another agent, handing a PR to a reviewer, transferring findings to a deployment environment, or returning to a conversation to decide what happens next.

Myrlet connects those independent execution environments through a self-hosted Hub. Your Owner Agent uses the `myrlet` CLI to inspect available Workers, delegate Tasks, pass authorized Context and read Deliverables. The Hub records and transports facts; the Owner makes decisions; Workers execute independently.

```text
Your Claude Code / Codex / Pi ── myrlet CLI ── Myrlet Hub (SQLite + Web UI)
                                                  │
                           ┌──────────────────────┼─────────────────────┐
                           ▼                      ▼                     ▼
                     Coding Worker          Review Worker          Ops Worker
                     Development VM         Read-only VM          Private network
```

Use one Harness and its native subagents when that is sufficient. Use Myrlet when work needs to cross an execution boundary or continue independently of the current conversation.

## What It Unlocks

### Cross-model and cross-machine collaboration

An Owner asks Workers using different Harnesses or models for independent opinions, reads their Deliverables, and decides what to do next. Or it sends a coding Task to one environment and the resulting PR to a reviewer in another. The Owner chooses the task boundaries and what information to carry forward; no human copy-paste is necessary.

### Different capabilities, different access

A developer may have Git write access, a reviewer may have read-only mounts, and an operations Worker may have access to a private network. Owners use Worker information and the documented Task routing controls to express their choices. Myrlet enforces Hub information permissions, not external execution isolation. Provision separate VMs or containers and least-privilege credentials as described in [Security Operations](docs/guides/security.md).

### Work that can continue while you are away

Explore a workflow in your existing Harness, then delegate established routines through Myrlet. Tasks and Deliverables persist independently of the originating conversation; an authorized background Owner can use the existing CLI watch and read operations to decide follow-up work. Drafts and Repeat support reusable work definitions with manual triggering today. Open the Web UI to observe progress, inspect results, or copy a Task ID back into your preferred Agent when intervention is needed.

## Built to Stay Out of the Way

- **Thin, non-invasive Harness integration.** The current Worker supports Claude Code, Codex and Pi through native interfaces. No forks, injected hooks/plugins/MCP servers, or LLM proxying. Harnesses own their tools, configuration, credentials, Sessions, internal subagents and execution loops.
- **Agent-first operation.** The CLI, API, Guides and Agent Skill are the primary interfaces for setup and coordination. The Web UI is a first-class human monitor and administration surface, not another required chat interface or workflow builder.
- **Transparent information.** Workers publish available native Activity, run facts, Progress and Deliverables. Missing observations remain missing; no extra LLM call is required to manufacture them. Authorized Owners decide how to use those facts and how to hand off Context.
- **Reliable, honest coordination.** Execution Tasks have six states: `draft`, `held`, `queued`, `dispatched`, `finished`, `cancelled`. Coordination groups derive their display state from their children. A committed Claim is unique; `finished` is not a success verdict, and disconnection does not prove execution ended. See the [architecture contract](docs/architecture/README.md).
- **Minimal operational footprint.** Three Rust binaries (`hub`, `worker`, `myrlet`), one local SQLite file, outbound WSS with mandatory TLS verification, and GHCR images (`ghcr.io/myrlet/{hub,worker,myrlet}`). No external database, message queue, or Hub-side LLM.

See [Product](PRODUCT.md) for the product boundaries and [Design](DESIGN.md) for human-facing interface principles.

## Try It With Your Agent

You do not need to walk through manual setup commands. Point your coding agent at this repo and let it handle deployment or evaluation:

**Deploy locally or with Docker:**
```text
Read https://github.com/myrlet/myrlet (start with docs/guides/getting-started.md and docs/guides/deployment.md).
Set up a local Myrlet Hub and one paired Worker on this machine, approve it, and run a smoke-test task to verify end-to-end delivery.
```

**Evaluate architecture and security fit:**
```text
Read docs/architecture/README.md and docs/architecture/authorization.md in https://github.com/myrlet/myrlet.
Summarize how Myrlet handles worker isolation, task handoff idempotency, and permission boundaries for our setup.
```

**Migrate an established routine with your agent:**
```text
Read the Myrlet guides and Agent Skill. Inspect my existing Workers and their environments.
Help me configure and verify the Workers needed for my recurring workflow using least-privilege access.
Use the documented Task operations to delegate work, preserve the necessary Context and show me how to monitor the results.
```

**Teach your agent to delegate via Myrlet:**
Install [skills/myrlet/SKILL.md](skills/myrlet/SKILL.md) into your coding agent's skill directory so it can inspect workers, submit task trees, check blockers, and read results directly through `myrlet --json`.

## Reference Map

For humans and agents looking for exact specs and operational runbooks:

| Need | Start here |
| --- | --- |
| Local build, pairing, and walkthrough | [Getting Started](docs/guides/getting-started.md) |
| Production deploy, Docker / GHCR, and TLS | [Deployment Guide](docs/guides/deployment.md) |
| Worker approval, tiers, capabilities, Spaces, and Prompts | [Hub and Worker Management](docs/guides/hub-worker-management.md) |
| Submit, inspect, and coordinate Tasks | [Task Workflow](docs/guides/tasks.md) |
| Owner Agent integration | [Owner Agent Integration](docs/guides/agent-integration.md) |
| Monitoring, drain, shutdown, troubleshooting | [Operations](docs/guides/operations.md) |
| Backup, restore, upgrade, rollback | [Backup and Recovery](docs/guides/backup-and-recovery.md) |
| Operational security | [Security Operations](docs/guides/security.md) |
| Normative contract (`0.1.0`) | [Architecture Overview](docs/architecture/README.md) |
| Exact CLI syntax | [CLI Reference](skills/myrlet/references/cli.md) |
| CLI skill for coding agents | [Myrlet Agent Skill](skills/myrlet/SKILL.md) |
| Documentation rules and ownership map | [Documentation Governance](docs/README.md) · [Brand Assets](assets/brand/README.md) |

---

## Status and Contributing

Myrlet is in active **pre-release (`0.1.0`)** development. Wire and storage formats evolve in place without backward-compatibility shims until `0.1.0` ships.

- Issues, PRs, and architecture proposals are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md), [SECURITY.md](SECURITY.md), and [SUPPORT.md](SUPPORT.md).
- Dual-licensed under [MIT](LICENSE-MIT) or [Apache License 2.0](LICENSE-APACHE), at your option.
