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
  Self-hosted coordination for AI agents. Each agent keeps its own tools, skills, and subagents.
</p>

<p align="center">
  <a href="https://github.com/myrlet/myrlet/actions"><img src="https://img.shields.io/badge/status-pre--release%200.1.0-f59e0b" alt="Pre-release 0.1.0"></a>
  <img src="https://img.shields.io/badge/self--hosted-0f766e" alt="Self-hosted">
  <img src="https://img.shields.io/badge/written%20in-Rust-000000?logo=rust" alt="Written in Rust">
  <a href="LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-2563eb" alt="MIT or Apache-2.0"></a>
</p>

<p align="center">
  <a href="#try-it-with-your-agent"><strong>Get started</strong></a> ·
  <a href="https://myrlet.fabian4.site/#workflow">See an example</a> ·
  <a href="docs/guides/harness-setup.md">Supported harnesses</a> ·
  <a href="https://myrlet.fabian4.site/docs/">Docs</a> ·
  <a href="https://myrlet.fabian4.site/docs/zh/">中文文档</a> ·
  <a href="docs/architecture/README.md">Architecture</a>
</p>

---

## Let each harness do what it does best

**We believe agent harnesses are already powerful and will only get better.** Say your harness gets better at splitting a bug fix between subagents. The next time you send it a task through Myrlet, it can use that improvement without waiting for us to rebuild it.

Your harness decides how to plan the work, call tools, and run subagents. Myrlet uses its [native interfaces](docs/architecture/harness-integration.md#non-invasive-adapters) to deliver tasks and reads its structured output to show you what happened. Myrlet never patches the harness, injects hooks, or proxies model calls.

If one agent can finish the job, let it. Reach for Myrlet when the next step needs another machine, a different set of permissions, or an independent review.

## Stop being the middleware between your agents

You ask one agent to fix a bug and another to review the patch. The reviewer spots an edge case. Now you’re copying feedback between terminals, waiting for a fix, and asking for another review.

With Myrlet, you can ask your usual agent to handle the handoffs.

> Fix the missing headers in our CSV export. Ask an independent reviewer to check the patch, address any findings, and send me the pull request and test results. Leave the merge to me.

| Where | What happens |
| --- | --- |
| Your laptop | Your agent sends the failing test to a Worker on Linux. |
| Linux workstation | The developer agent asks a subagent to reproduce the bug, then patches the exporter and opens a pull request. |
| Read-only VM | A reviewer spots a missed case. An empty table still produces a CSV file with no headers. |
| Back on Linux | Your agent relays the finding. The developer switches to the table schema, adds a regression test, and updates the same pull request. |

Open the Web UI to read the review, inspect the test log, and follow the link to the pull request. Each agent keeps its own tools and permissions. You choose which machines and accounts it can use.

## Try It With Your Agent

Start with one Worker in an isolated VM or container. Choose a [supported harness](docs/guides/harness-setup.md) and paste this prompt into your agent.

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

## How It Works

- **Your agent coordinates.** It uses the `myrlet` CLI to discover available Workers, delegate tasks, read results, and decide what to do next.
- **Workers run your tools.** Put a Worker on a workstation, in a homelab, or on a cloud VM. A Worker runs a supported harness with the tools, model access, and permissions you give it.
- **The Hub keeps the history.** One self-hosted Hub stores tasks and results in SQLite and serves the Web UI. The Hub runs without an LLM.

A follow-up can start a new **Round** in the same live **Task**. A developer can revise a patch several times while you keep the original request, each round’s result, and the latest report together. See the [review and fix workflow](docs/guides/tasks.md#owner-driven-reviewfix-example).

### What happens when you step away?

A Worker can keep running an assigned task after your chat ends. The Hub retains the results it receives, even if the Worker later disconnects. To keep making decisions and sending follow-ups while you’re away, [run an authorized owner agent in the background](docs/guides/agent-integration.md#run-as-a-background-owner) on a machine that stays online.

### What access do agents get?

You control each Worker’s environment. For example, give a reviewer read-only repository access and let a separate developer push to a feature branch. Myrlet enforces access to its own tasks and results. You provide the isolation, credentials, and external tools. Read the [security guide](docs/guides/security.md) before connecting machines.

For the protocol and runtime boundaries, see the [architecture contract](docs/architecture/README.md). The [Worker extension discussion](https://github.com/myrlet/myrlet/issues/296) covers proposed ways to integrate additional Worker implementations.

---

## Reference Map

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
