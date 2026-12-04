# Myrlet documentation

## Set up and use Myrlet

| Goal | Guide |
| --- | --- |
| Build from source, pair a Worker, and submit a first Task | [Developer quickstart](guides/getting-started.md) |
| Run the services, configure TLS, or restore a backup | [Deployment](guides/deployment.md) |
| Give a Worker a working Claude Code, Codex, or Pi executable | [Harness setup](guides/harness-setup.md) |
| Submit Tasks and follow their results from an external agent | [Owner Agent integration](guides/agent-integration.md) |

The public documentation site builds its pages and `llms.txt` guide entries from `docs/guides/`. Links from a guide to other repository documents open on GitHub.

## Understand the design

- [Product brief](../PRODUCT.md) describes who Myrlet serves and what V1 covers.
- [Architecture contract](architecture/README.md) names the owning specification for each concept, including Tasks, Workspaces, authorization, storage, and Hub-managed context.
- [Design documents](design/README.md) cover the UI system, workflow scenarios, and design rationale.

## Contribute and verify a change

- [Contributing](../CONTRIBUTING.md) covers development conventions and the pull request workflow.
- [CI and verification](contributing/ci.md) lists the local checks and explains when workflows run.
- [End-to-end testing](contributing/e2e.md) maps runtime behaviors to the suites that exercise them.

## Repository resources

- [Myrlet agent skill](../skills/myrlet/SKILL.md) and [CLI reference](../skills/myrlet/references/cli.md)
- [Design skill](../skills/myrlet-design/SKILL.md), [brand assets](../assets/brand/README.md), and [status faces](../assets/brand/expressions/README.md)
