# Documentation

Index of maintained documentation in Myrlet. Each durable fact has one authoritative home.

## Product and Architecture

- [Product brief](../PRODUCT.md) — product purpose, users, and V1 scope.
- [Architecture contract](architecture/README.md) — **normative V1 source of truth**:
  - [Task model](architecture/task-model.md)
  - [Authorization and Worker trust](architecture/authorization.md)
  - [Security](architecture/security.md)
  - [Worker protocol and execution](architecture/worker-protocol.md)
  - [Harness integration](architecture/harness-integration.md)
  - [Hub API](architecture/hub-api.md)
  - [Storage](architecture/storage.md)
  - [Configuration](architecture/configuration.md)
  - [Platform](architecture/platform.md)
- [UI Design System](design/ui-system.md) — visual tokens, shared controls, accessibility, and V1 App layout.

Markdown under `docs/guides/` is published to the documentation site. Repository references outside this directory link to GitHub.

## Develop and Operate

- [Developer quickstart](guides/getting-started.md) — build, start local Hub and Worker, and submit a Task.
- [Contributing](../CONTRIBUTING.md) — naming, simplicity policy, pre-release rules, review, and verification.
- [Owner Agent integration](guides/agent-integration.md) — recommended workflow for external Owner Agents.
- [CI and verification](contributing/ci.md) — GitHub Actions workflow and local checks.
- [E2E testing](contributing/e2e.md) — Hub, Worker, and Integration verification boundaries.
- [Deployment](guides/deployment.md) — native binaries, TLS, containers, and backup/rollback.
- [Harness setup guidance](guides/harness-setup.md) — optional checklist for making a Harness executable available to a Worker.

## Brand & Agent Skills

- [Brand assets](../assets/brand/README.md) · [Status Face System](../assets/brand/expressions/README.md)
- [Myrlet Task Skill](../skills/myrlet/SKILL.md) · [Design Skill](../skills/myrlet-design/SKILL.md)
