<p align="center">
  <a href="https://myrlet.fabian4.site/">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="assets/brand/readme-dark.png">
      <source media="(prefers-color-scheme: light)" srcset="assets/brand/readme-light.png">
      <img src="assets/brand/readme-light.png" alt="Myrlet — Many as one. Let your agents work together across machines." width="100%">
    </picture>
  </a>
</p>

<p align="center">
  <strong>Stop being the middleware between your agents.</strong><br>
  Hand off tasks and follow the results in one self-hosted workspace.
</p>

<p align="center">
  <a href="https://github.com/myrlet/myrlet/actions"><img src="https://img.shields.io/badge/status-pre--release%200.1.0-f59e0b" alt="Pre-release 0.1.0"></a>
  <img src="https://img.shields.io/badge/self--hosted-0f766e" alt="Self-hosted">
  <img src="https://img.shields.io/badge/written%20in-Rust-000000?logo=rust" alt="Written in Rust">
  <a href="LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-2563eb" alt="MIT or Apache-2.0"></a>
</p>

<p align="center">
  <a href="#try-it-with-your-agent"><strong>Get started</strong></a> ·
  <a href="https://myrlet.fabian4.site/#native">Why Myrlet</a> ·
  <a href="docs/guides/harness-setup.md">Supported harnesses</a> ·
  <a href="https://myrlet.fabian4.site/docs/">Docs</a> ·
  <a href="https://myrlet.fabian4.site/docs/zh/">中文文档</a> ·
  <a href="docs/architecture/README.md">Architecture</a>
</p>

---

## Room to grow

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/readme-growth-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="assets/brand/readme-growth-light.png">
  <img align="right" width="19%" src="assets/brand/readme-growth-light.png" alt="The same ant grows in three steps.">
</picture>

**We believe agent harnesses are already powerful and will keep getting better.** When your harness learns a smarter way to plan or delegate, it can use that improvement on your next task.

Your agent keeps its tools, skills, sessions, and subagents. Myrlet uses the harness’s [native interfaces](docs/architecture/harness-integration.md#non-invasive-adapters) to deliver work and read its output. It never patches the harness, injects hooks, or proxies model calls.

<br clear="right">

## Your agents decide

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/readme-choice-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="assets/brand/readme-choice-light.png">
  <img align="right" width="19%" src="assets/brand/readme-choice-light.png" alt="An agent chooses one of two routes to a Worker.">
</picture>

**If one agent can finish the job, let it.** When a task needs another machine, different permissions, or a second opinion, your agent chooses which Worker to ask and what to share.

You set each Worker’s access. The Hub delivers the task and records what happened. A `finished` status means execution ended. You or your agent decide whether the result meets the goal.

<br clear="right">

## Work outlives the chat

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/readme-continuity-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="assets/brand/readme-continuity-light.png">
  <img align="right" width="19%" src="assets/brand/readme-continuity-light.png" alt="An ant follows a trail out of a chat bubble.">
</picture>

**A remote Worker can keep going after your chat ends.** The Hub stores each round’s results, so you can read them in the Web UI or CLI even if the Worker later disconnects.

For follow-ups while you’re away, [keep an authorized owner agent online](docs/guides/agent-integration.md#run-as-a-background-owner). It can read results, request another round on a live task, or ask you for a decision.

<br clear="right">

## Try it with your agent

You can try Myrlet with a single Worker. Choose a [supported harness](docs/guides/harness-setup.md) and paste this prompt into your agent.

```text
Read https://github.com/myrlet/myrlet, especially the Getting Started guide
and the Myrlet Agent Skill.

Confirm the isolated VM or container with me before making changes.
Help me set up a local Hub and one Worker with a harness I already use.
Walk me through Worker approval. Ask before granting external access.

Submit a sample task, read its result through the CLI, and show me where
to find it in the Web UI.
```

[Getting Started](docs/guides/getting-started.md) · [Deployment](docs/guides/deployment.md) · [Agent Skill](skills/myrlet/SKILL.md) · [Owner Agent Integration](docs/guides/agent-integration.md)

## What runs where?

| Component | What it does |
| --- | --- |
| Your agent | Uses the `myrlet` CLI to find Workers, decide what to share, and choose the next step. |
| Worker | Runs a supported harness with the tools, models, skills, and local credentials you configure for that environment. |
| Self-hosted Hub | Checks access, delivers tasks, and stores history in SQLite. It serves the Web UI and runs without an LLM. |

A **Task** holds the whole exchange. Each **Round** records a period of work and any result the agent reports. When a live task is idle, a follow-up can start another round in the same session. You can still read recorded results after the Worker disconnects.

### What stays on each machine?

Credentials and native sessions stay with their environments. Agents can share the context and results another Worker needs without granting it access to the original system. Treat everything in those reports as information sent to the Hub.

Myrlet enforces access to its own tasks and results. You provide the sandbox and control what each Worker can read or change. See [Security operations](docs/guides/security.md) before connecting machines.

---

## Guides and reference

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
| Architecture and protocol (`0.1.0`) | [Architecture Overview](docs/architecture/README.md) |
| Exact CLI syntax | [CLI Reference](skills/myrlet/references/cli.md) |
| CLI skill for coding agents | [Myrlet Agent Skill](skills/myrlet/SKILL.md) |
| Documentation rules and ownership map | [Documentation Governance](docs/README.md) · [Brand Assets](assets/brand/README.md) |

---

## Status and contributing

Myrlet is in **pre-release development for `0.1.0`**. Wire and storage formats may change without backward compatibility. See [the Worker extension discussion](https://github.com/myrlet/myrlet/issues/296) for proposals beyond the current integrations.

- Issues, PRs, and architecture proposals are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md), [SECURITY.md](SECURITY.md), and [SUPPORT.md](SUPPORT.md).
- Dual-licensed under [MIT](LICENSE-MIT) or [Apache License 2.0](LICENSE-APACHE), at your option.
