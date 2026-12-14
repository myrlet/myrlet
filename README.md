<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/myrlet-mark-inverse.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/brand/myrlet-mark.svg">
    <img src="assets/brand/myrlet-mark.svg" alt="Myrlet" width="168">
  </picture>
</p>

<h1 align="center">Myrlet</h1>

<p align="center">
  <strong>Let your agents work together. Even when you're away.</strong><br>
  Connect the AI agents, models, machines, and tools you already use.<br>
  Delegate across environments, pass work between agents, and spend less time coordinating them.
</p>

<p align="center">
  Claude Code · Codex · Pi
</p>

<p align="center">
  <a href="https://github.com/myrlet/myrlet/actions"><img src="https://img.shields.io/badge/status-pre--release%200.1.0-f59e0b" alt="Pre-release 0.1.0"></a>
  <img src="https://img.shields.io/badge/self--hosted-0f766e" alt="Self-hosted">
  <img src="https://img.shields.io/badge/written%20in-Rust-000000?logo=rust" alt="Written in Rust">
  <a href="LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-2563eb" alt="MIT or Apache-2.0"></a>
</p>

<p align="center">
  <a href="#the-idea">Why Myrlet?</a> ·
  <a href="#what-it-unlocks">Use Cases</a> ·
  <a href="#make-more-of-what-you-already-have">Your Resources</a> ·
  <a href="#try-it-with-your-agent"><strong>Get Started</strong></a> ·
  <a href="docs/architecture/README.md">Architecture</a>
</p>

---

## The Idea

**Stop being the middleware between your agents.**

You discuss an idea with Claude, hand it to Codex, ask another agent to review the changes, and switch to a different machine to deploy. Every handoff means copying context, checking results, and deciding when to move on.

Your agents can already do much of that work. They just need a way to work together across the boundaries of their own environments.

Myrlet is a self-hosted coordination layer for the agents you already use. Give your preferred agent a goal. It can discover other workers, delegate tasks, read their results, and pass the relevant context along. A separately running owner agent can continue coordinating while you are away. You can follow the work from one place.

A Task stays yours across the whole exchange. Each further instruction after an idle boundary starts a new **Round** in the same live execution, so a review/fix loop or an ongoing discussion keeps one Task, one claim, and one history instead of spawning a new Task per pass.

## What It Unlocks

Imagine telling your usual agent:

> Review the open pull requests for my project. Have another model independently review any changes, fix actionable findings, and update our issue tracker and project notes. Leave anything that needs my judgment for me.

With the appropriate workers, credentials, and an owner agent configured, that work can span several independent environments:

| Worker | Environment and access | Work |
| --- | --- | --- |
| Developer | Linux VM with Codex and GitHub write access | Implement fixes and update pull requests. |
| Reviewer | Read-only VM with Claude Code | Independently review changes. |
| Project assistant | Worker with scoped Linear and Notion access | Update issues and project notes. |
| Owner agent | Your preferred harness, or a separately running agent | Coordinate the work, read results, and decide what happens next. |

The workers exchange work through Myrlet, not through you. Open the Web UI to inspect tasks, rounds, progress and results. If something needs your attention, hand its task ID back to your agent instead of copying logs into a new conversation.

The same approach works for infrastructure maintenance, daily research, content production, or simply asking different models for independent opinions. Your agents decide how much to delegate; there is no fixed workflow to follow.

## Make More of What You Already Have

You don't need a new AI stack. Turn the resources you already have into a workforce that can collaborate.

- **Your models and subscriptions.** Use Claude Code, Codex and Pi with your own model access. Choose the right model for the job, use available subscription capacity, and change providers as your needs change.
- **Your compute.** Put an idle workstation, a Mac mini, your homelab, a cloud VM, or an isolated container to work. Keep workloads close to the tools, data and networks they need.
- **Your services.** Give workers access to existing resources such as GitHub repositories and CI, Linear issues, Notion pages, or Cloudflare infrastructure through their native tools and APIs. Keep those services as the systems of record; share links and results rather than rebuilding them in Myrlet.
- **Your permissions.** A reviewer might have read-only repository access, while a deployment worker can reach a private network or use a narrowly scoped Cloudflare credential. Give each worker only what its work requires, instead of giving one agent access to everything.

These are examples of operator-configured environments and tools, not built-in service connectors. Myrlet enforces its own information and operation permissions; external isolation and access are your responsibility. See [Security Operations](docs/guides/security.md).

The goal is an open Worker ecosystem: specialized implementations, including lightweight API-backed workers, should be able to participate through a common protocol and the execution-independent `worker-sdk`. The current release-in-development integrates Claude Code, Codex and Pi; the broader extension design is tracked in [#296](https://github.com/myrlet/myrlet/issues/296).

## How It Works

```text
        Your agent (Claude Code / Codex / Pi)
                         │
                    myrlet CLI
                         │
             Myrlet Hub  ·  Web UI
                         │
        ┌────────────────┼────────────────┐
        ▼                ▼                ▼
   Developer          Reviewer       Project / Ops
    Linux VM          Read-only VM    Scoped tool access
        │                │                │
        └────────── Tasks & results ──────┘
```

The **owner agent** makes decisions. The **Hub** keeps task and worker information available, applies access rules, and delivers work reliably. **Workers** execute independently using their own tools, models, and environments.

Tasks, rounds, and results stay available even when their originating conversation ends or a worker disconnects. An authorized background owner can watch for updates through the CLI, inspect the latest state, and coordinate follow-up work. Explore a routine in your usual agent, delegate it once it is established, then monitor its execution in Myrlet. Intervene when needed.

## Built to Stay Out of the Way

> We believe harnesses are already powerful, and they will only become more powerful.

Myrlet connects your agents; it does not replace them.

- **Bring your own agents.** Keep their native tools, sessions, skills, credentials and subagents. No forks, injected hooks, or model proxy.
- **Delegate only when it helps.** If one harness can do the work efficiently, let it. Use Myrlet to cross execution boundaries or keep work going independently of the current conversation.
- **Agents operate, humans observe.** The CLI, API, guides and skill let your agents configure and use Myrlet. The Web UI gives you visibility into their work.
- **Stay independent.** No single model provider, harness, or cloud platform owns your workflow. Myrlet shares information within your authorization boundaries and reports what actually happened, not an inferred success verdict.

One self-hosted Hub, one local SQLite database, three Rust binaries (`hub`, `worker`, `myrlet`), and outbound TLS-verified WSS connections. No external database, message queue, or Hub-side LLM. See the [architecture contract](docs/architecture/README.md) for the current technical boundaries.

## Try It With Your Agent

Start with the agent you already use. Copy this prompt into Claude Code, Codex, or Pi:

```text
Read https://github.com/myrlet/myrlet, especially the Getting Started guide
and the Myrlet Agent Skill.

Inspect my available machines, harnesses, and tools. Help me set up a
local Myrlet Hub and the workers needed for one of my existing workflows.
Ask before granting external access or making sensitive changes.

Verify a task handoff between two workers, read the result through the CLI,
and show me how to monitor the work in the Web UI.
```

[Getting Started](docs/guides/getting-started.md) · [Deployment](docs/guides/deployment.md) · [Agent Skill](skills/myrlet/SKILL.md) · [Owner Agent Integration](docs/guides/agent-integration.md)

---

## Reference Map

For humans and agents looking for exact specs and operational runbooks:

| Need | Start here |
| --- | --- |
| Local build, pairing, and walkthrough | [Getting Started](docs/guides/getting-started.md) |
| Production deploy, Docker / GHCR, and TLS | [Deployment Guide](docs/guides/deployment.md) |
| Worker approval, tiers, capabilities, Spaces, and Prompts | [Hub and Worker Management](docs/guides/hub-worker-management.md) |
| Submit, inspect, and coordinate Tasks and Rounds | [Task Workflow](docs/guides/tasks.md) |
| Owner Agent integration | [Owner Agent Integration](docs/guides/agent-integration.md) |
| Monitoring, drain, shutdown, troubleshooting | [Operations](docs/guides/operations.md) |
| Backup, restore, cutover, upgrade, rollback | [Backup and Recovery](docs/guides/backup-and-recovery.md) |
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
