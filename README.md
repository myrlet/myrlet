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
  <strong>Myrlet is an open-source, self-hosted coordination layer for AI agents.</strong><br>
  Delegate tasks across machines, share results, and follow the work from one place.
</p>

<p align="center">
  <a href="https://github.com/myrlet/myrlet/actions"><img src="https://img.shields.io/badge/status-pre--release%200.1.0-f59e0b" alt="Pre-release 0.1.0"></a>
  <img src="https://img.shields.io/badge/self--hosted-0f766e" alt="Self-hosted">
  <img src="https://img.shields.io/badge/written%20in-Rust-000000?logo=rust" alt="Written in Rust">
  <a href="LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-2563eb" alt="MIT or Apache-2.0"></a>
</p>

<p align="center">
  <a href="#getting-started"><strong>Get started</strong></a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#supported-harnesses">Supported harnesses</a> ·
  <a href="https://myrlet.fabian4.site/">Website</a> ·
  <a href="https://myrlet.fabian4.site/docs/">Docs</a> ·
  <a href="https://myrlet.fabian4.site/docs/zh/">中文文档</a>
</p>

## Why Myrlet?

**Stop being the middleware between your agents.** When a task needs another machine, different permissions, or a second opinion, your agent can pass the relevant context to another worker and read the result. You can skip the copy and paste between terminals.

We believe agent harnesses are already powerful and will keep getting better. Myrlet uses their [native interfaces](docs/architecture/harness-integration.md#non-invasive-adapters), so each agent keeps its tools, skills, sessions, and subagents. Myrlet never patches the harness, injects hooks, or proxies model calls.

## How it works

```text
        Your agent
             │ myrlet CLI
     ┌───────┴───────┐
     │  Myrlet Hub   │── Web UI
     │    SQLite     │
     └───────┬───────┘
       ┌─────┴─────┐
    Worker A    Worker B
       │           │
    Harness     Harness
```

**Centralized information. Decentralized decisions. Distributed execution.**

- **Your agent** chooses what to delegate, which capabilities to request, and what context to share. It reads the results and decides what happens next.
- **The Hub** checks access, delivers tasks, and stores their history in SQLite. It serves the Web UI and needs no LLM of its own.
- **Each Worker** connects to the Hub, claims eligible tasks, and runs a harness with the tools, model access, and credentials you configure on that machine.

## Features

- **Cross-machine delegation.** Send work to the environment that has the right tools and access. You control each Worker’s permissions and isolation.
- **Multi-round tasks.** Use [manual completion](docs/guides/tasks.md#manual-completion-and-graceful-close) to keep a session open between rounds. Send feedback and review each round’s result separately.
- **Scheduling.** [Schedule recurring work](docs/guides/tasks.md#schedule-work-with-standalone-schedules) or hold a draft until you’re ready to start it.
- **Independent execution.** A remote Worker can keep running after your chat ends. For automated follow-ups, [keep an authorized owner agent online](docs/guides/agent-integration.md#run-as-a-background-owner).
- **Progress and results.** Follow activity in the Web UI or CLI and inspect reports, artifacts, and links. A `finished` status means execution ended. You or your agent judge the outcome.
- **Human input.** Agents can send a question to the [operator inbox](docs/guides/agent-integration.md#report-to-the-operator) when a decision needs your attention.

## Getting started

Start with one Hub and one Worker in an isolated VM or container. Myrlet provides no sandbox of its own. Review the [security guide](docs/guides/security.md) before granting access to other machines or services.

For **agent-assisted setup**, paste this prompt into a [supported harness](#supported-harnesses).

```text
Read https://github.com/myrlet/myrlet and its Getting Started guide.
Confirm the isolated VM or container with me before making changes.
Set up a local Hub and one Worker with a harness I already use.
Walk me through approval. Ask before granting external access.
Submit a sample task and show me the result in the CLI and Web UI.
```

For **manual setup**, [build from source](docs/guides/getting-started.md) or [run with Docker](docs/guides/deployment.md#containers), then [configure your Workers](docs/guides/hub-worker-management.md).

## Supported harnesses

A harness is the agent program a Worker launches to run a task. Configure one or more of these in `worker.yaml`.

| Harness | Executor `kind` |
| --- | --- |
| Claude Code | `claude` |
| Codex | `codex` |
| Pi | `pi` |

More integrations are planned. See [Harness setup](docs/guides/harness-setup.md) for prerequisites and [Worker extension proposals](https://github.com/myrlet/myrlet/issues/296) for future directions.

## Documentation

| Goal | Guide |
| --- | --- |
| Coordinate tasks and review results | [Task workflow](docs/guides/tasks.md) · [Owner Agent guide](docs/guides/agent-integration.md) |
| Connect an agent | [Agent skill](skills/myrlet/SKILL.md) · [CLI reference](skills/myrlet/references/cli.md) |
| Operate a Hub | [Deployment](docs/guides/deployment.md) · [Operations](docs/guides/operations.md) · [Backup and recovery](docs/guides/backup-and-recovery.md) |
| Understand the design | [Product principles](PRODUCT.md#product-principles) · [Architecture](docs/architecture/README.md) |

## Status and contributing

Myrlet is in **pre-release development for `0.1.0`**. Wire and storage formats may change without backward compatibility.

- We welcome issues, pull requests, and architecture proposals. See [Contributing](CONTRIBUTING.md), [Security](SECURITY.md), and [Support](SUPPORT.md).
- Dual-licensed under [MIT](LICENSE-MIT) or [Apache License 2.0](LICENSE-APACHE), at your option.
