<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/myrlet-mark-inverse.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/brand/myrlet-mark.svg">
    <img src="assets/brand/myrlet-mark.svg" alt="Myrlet, the ant-inspired collaboration mark" width="168">
  </picture>
</p>

<h1 align="center">Myrlet</h1>

<p align="center">
  <strong>Your coding agents shouldn't stop at one machine.</strong><br>
  A self-hosted Rust task broker that lets Claude Code, Codex, and Pi delegate work across your fleet.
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

Coding agents already know when to split a task, ask another model for a second opinion, or run a suite on a different OS. What they lack is a clean way to send work to another machine with the right tools and permissions, then get the result back.

Myrlet gives them that layer: one self-hosted Hub in Rust, outbound WSS workers on the machines you already own, a headless CLI (`myrlet`) built for your local coding agent to drive, and a built-in Web UI for fleet monitoring and administration.

```text
Codex on your Mac ──▶ Myrlet Hub (SQLite + Web UI) ◀── Claude Code (read-only Linux container)
                                                   ◀── Codex (Xcode Mac)
                                                   ◀── Pi (GPU / test runner)
```

## What It Unlocks

### Cross-machine second opinions
Codex finishes an auth refactor on your laptop and submits a review task naming the repo, base and head commits, and the question to investigate. A Linux worker running Claude Code inside a read-only container claims it, inspects the diff in its own session, and writes a Markdown report. Codex reads the findings from the Hub and decides what to revise.

### Right environment, right permissions
Give a Mac worker the `xcode` capability, a Linux box `docker`, and a review worker read-only mounts with tightly scoped credentials (provisioned via your existing secrets manager, such as Infisical). Tasks declare required capabilities; the OS or container enforces isolation; Myrlet enforces who can submit, read, approve, and administer.

### Structured delegation, zero babysitting
Submit a single task or import an atomic bundle of up to 100 tasks with dependencies and up to 5 levels of task trees. Tasks waiting on prerequisites stay `held` and name what blocks them. Ready tasks enter `queued`, get claimed once by an eligible worker, and stream live progress, tool calls, token usage, and Markdown results back to the Hub, where they stay readable even if the worker goes offline.

## Built to Stay Out of the Way

Most orchestration tools try to become a workflow engine, an LLM proxy, or a custom agent framework. Myrlet deliberately stays small:

- **Your harnesses stay untouched.** Works natively with `claude` (Claude Code), `codex`, and `pi` (plus a plain `process` executor) through a minimal three-method adapter (`submit`, `cancel`, and `control` for live CLI control: append, same-Task Pause/Resume, and status). Zero forks, zero injected plugins or MCP servers, and zero LLM proxying. Every harness keeps its own config, credentials, skills, and sessions.
- **Observability from native output.** Workers parse each harness's own structured stdout into an ordered activity timeline, run record (model, session ID, duration, token usage), and summary, alongside optional JSON progress snapshots and Markdown results. No extra LLM calls required.
- **Honest distributed state.** Six states only: `draft`, `held`, `queued`, `dispatched`, `finished`, `cancelled`. A `draft` captures work without authorizing execution and is released only by an explicit manual trigger. Myrlet never fabricates success or failure verdicts, never silently retries a task, and never pretends a disconnected worker stopped running. Every handoff is recorded locally before launch so replays cannot double-submit.
- **Three clear trust tiers.** Operators hold `admin` for worker approval, capability lists, and the built-in Web UI. Paired machines default to `worker` (scoped to tasks they claim) and can be promoted to `owner` (coordinate task trees they own and inspect worker state) without gaining admin access. See [Authorization](docs/architecture/authorization.md).
- **Minimal operational footprint.** Three Rust binaries (`hub`, `worker`, `myrlet`), one local SQLite file, outbound WSS with mandatory TLS verification, and published GHCR images (`ghcr.io/myrlet/{hub,worker,myrlet}`; the [`Dockerfile`](Dockerfile) builds them from the same sources). No external database or message queue.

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
