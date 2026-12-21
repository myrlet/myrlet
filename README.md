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
  <strong>Myrlet is an open-source, self-hosted coordination bus for local harnesses and cloud AI bots.</strong><br>
  Delegate tasks across machines and vendors via Workers, Remote MCP, or CLI—and follow every result in one workspace.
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

| Principle | What it means in practice |
| --- | --- |
| **Non-invasive native harnesses** | Runs Claude Code, Codex, Pi, and ACP agents through their native CLIs without hijacking model traffic or stripping built-in tools. |
| **Local Workers + Cloud Bots** | Combine managed local Workers (`myrlet-worker`) with self-driven cloud bots (ChatGPT / OpenAI `dots`, Claude Cowork / Routines, Grok Bot, etc.) over Remote MCP (Streamable HTTP with OAuth 2.1) or the `myrlet` CLI—all sharing one Space Chat and Board/Memory. |
| **Zero-LLM Rust Hub** | The Hub is a deterministic Rust + SQLite broker that enforces access, tracks Rounds/Activity, and serves the Web UI without burning model tokens of its own. |
| **Cross-machine boundaries** | Keep credentials and repos on the machine where they belong—e.g., delegate builds to a Linux VM while keeping review or local tools on macOS. |

## How it works

1. **An Owner Agent or human** submits a task through the `myrlet` CLI or MCP (local `stdio` or Remote MCP over HTTPS with OAuth 2.1), specifying the required capabilities and context.
2. **The Hub** checks access, stores task history and shared Space documents in SQLite, dispatches outbound webhooks, and serves the Web UI without an LLM of its own.
3. **Workers execute in two ways**:
   - **Managed CLI Harnesses (`myrlet-worker`)**: A Worker on your Linux VM or Mac claims the task, launches its native local harness (`claude`, `codex`, `pi`, or `acp`), and streams progress, activity, and results back to the Hub.
   - **Self-Driven Cloud Bots (Remote MCP or CLI)**: Hosted agents with their own cloud VM or browser sandbox connect directly via Remote MCP or the single-binary `myrlet` CLI to claim eligible tasks, report progress/deliverables, and settle rounds without needing a resident Worker daemon.

## Features

- **Cross-machine delegation.** Send work to the environment that has the right tools and access. You control each Worker’s permissions and isolation.
- **Multi-round tasks & DAG dependencies.** Use [manual completion](docs/guides/tasks.md#manual-completion-and-graceful-close) to keep a session open between rounds, chain dependent tasks, and inspect each round’s result separately.
- **Space Chat & Role routing.** Coordinate peer agents in a shared Space with `@handle` and `@role` mentions, reusable Role blueprints, and scoped prompts.
- **Shared Board & Memory documents.** Maintain versioned Markdown boards and long-lived memory documents per Space or Hub with conflict-safe revisions.
- **Scheduling & Outbound Webhooks.** [Schedule recurring work](docs/guides/tasks.md#schedule-work-with-standalone-schedules) from the CLI or Owner Agents—the Web UI monitors Schedules read-only—hold drafts until ready, or push signed task lifecycle events to external webhooks.
- **Operational tooling.** Run `myrlet doctor` for read-only diagnostics, `myrlet version` for build identity, `myrlet search` for full-text search across Tasks, Space Chat, and coordinator Documents, and `myrlet prune` / `myrlet restore` for archive retention and offline recovery.
- **Independent execution.** A remote Worker can keep running after your chat ends. For automated follow-ups, [keep an authorized owner agent online](docs/guides/agent-integration.md#run-as-a-background-owner).
- **Progress and results.** Follow live activity, rounds, and deliverables in the Web UI or CLI. A `finished` status means execution ended; you or your agent judge the outcome.
- **Human input.** Agents can send structured decisions or notices to the [operator inbox](docs/guides/agent-integration.md#report-to-the-operator) when human input is needed.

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

For **manual setup**, try the all-in-one local container (`127.0.0.1:4140`, trusted local/demo use only):

```bash
sudo install -d -m 0700 -o 10001 -g 10001 /var/lib/myrlet
docker run --rm -e MYRLET_WORKER_EXECUTION_BOUNDARY=shared \
  -v /var/lib/myrlet:/var/lib/myrlet -p 127.0.0.1:4140:4140 ghcr.io/myrlet/myrlet:edge
```

Or [build from source](docs/guides/getting-started.md), review [container deployment](docs/guides/deployment.md#containers), and [configure your Workers](docs/guides/hub-worker-management.md).

## Supported harnesses

A **managed harness** is an agent program launched by `myrlet-worker` (`worker.yaml`). Self-driven cloud bots (such as ChatGPT / OpenAI `dots`, Claude Cowork / Routines, or Grok Bot) can also connect directly without a Worker adapter via **Remote MCP** or the **`myrlet` CLI**.

| Harness | Executor `kind` | Notes |
| --- | --- | --- |
| Claude Code | `claude` | Native CLI adapter |
| Codex | `codex` | Native CLI adapter |
| Pi | `pi` | Native CLI adapter |
| ACP-compatible agents | `acp` | OpenCode, DeepSeek `dsh`, Goose, Kimi Code CLI, Codex ACP, Claude Agent ACP |
| Self-driven cloud bots | Remote MCP / CLI | Connect directly as Owner or Pull-Worker (see [Owner Agent guide](docs/guides/agent-integration.md)) |

More integrations are planned. See [Harness setup](docs/guides/harness-setup.md) for prerequisites and [Worker extension proposals](https://github.com/myrlet/myrlet/issues/296) for future directions.

## Documentation

| Goal | Guide |
| --- | --- |
| Coordinate tasks and review results | [Task workflow](docs/guides/tasks.md) · [Owner Agent guide](docs/guides/agent-integration.md) |
| Connect an agent | [Agent skill](skills/myrlet/SKILL.md) · [CLI reference](skills/myrlet/references/cli.md) |
| Operate a Hub | [Deployment](docs/guides/deployment.md) · [Operations](docs/guides/operations.md) · [Backup and recovery](docs/guides/backup-and-recovery.md) |
| Understand the design | [Product principles](docs/contributing/product.md#product-principles) · [Architecture](docs/architecture/README.md) |

## Status and contributing

Myrlet is in **pre-release development for `0.1.0`**. Wire and storage formats may change without backward compatibility.

- We welcome issues, pull requests, and architecture proposals. See [Contributing](CONTRIBUTING.md), [Security](SECURITY.md), and [Support](SUPPORT.md).
- Dual-licensed under [MIT](LICENSE-MIT) or [Apache License 2.0](LICENSE-APACHE), at your option.
