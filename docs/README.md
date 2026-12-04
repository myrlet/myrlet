# Documentation

Index of maintained documentation in Myrlet. Each durable fact has one authoritative home.

## Publishing Boundary (Docs Site)

Directory placement is the publishing contract for the public docs site (`/docs/`, built by `site/build-docs.mjs` and deployed via `.github/workflows/pages.yml`). There is no per-file exclusion list.

| Directory | Audience & Publishing Rule |
| --- | --- |
| `docs/guides/` | **Public user & operator guides.** Every `.md` file here is published 1:1 to `/docs/` and `/llms.txt`. Internal CI, E2E, and maintainer runbooks do not belong here (place them under `docs/contributing/`). |
| `skills/myrlet/` | **Public Agent Skill & CLI reference.** Published to `/docs/` under Agent & CLI. |
| `docs/architecture/` | **Normative V1 engineering contract.** GitHub-only; not published to `/docs/`. |
| `docs/design/` | **Internal UI & workflow design specs.** GitHub-only; not published to `/docs/`. |
| `docs/contributing/` | **Internal contributor, CI, and testing runbooks.** GitHub-only; not published to `/docs/`. |

Authoring rules for published directories (`docs/guides/`, `skills/myrlet/`):
- Start each file with one `# H1` heading (used as the page and sidebar title) and a concise first paragraph (used for meta descriptions and `/llms.txt`).
- Use standard relative Markdown links: links between published files become local `/docs/` links; links to repository-only docs (`../architecture/...`) automatically resolve to GitHub.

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

## Use and Operate

- [Developer quickstart](guides/getting-started.md) — build, start local Hub and Worker, and submit a Task.
- [Deployment](guides/deployment.md) — native binaries, TLS, containers, and backup/rollback.
- [Owner Agent integration](guides/agent-integration.md) — recommended workflow for external Owner Agents.
- [Agent Skill](../skills/myrlet/SKILL.md) — installable instructions for coding Agents using the CLI.
- [CLI reference](../skills/myrlet/references/cli.md) — command syntax, credentials, and environment variables.

## Contribute and Verify

- [Contributing](../CONTRIBUTING.md) — naming, simplicity policy, pre-release rules, review, and verification.
- [Contributor runbooks](contributing/README.md) — CI, E2E, and maintainer verification boundaries.
- [CI and verification](contributing/ci.md) — GitHub Actions workflow and local checks.
- [E2E testing](contributing/e2e.md) — Hub, Worker, and Integration verification boundaries.

## Brand

- [Brand assets](../assets/brand/README.md) · [Status Face System](../assets/brand/expressions/README.md)
- [Design Skill](../skills/myrlet-design/SKILL.md)
