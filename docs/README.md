# Myrlet Documentation Governance

This file is the entry point for the repository's documentation and the permanent governance contract for it. It defines the two documentation responsibilities, the publication boundary, concept ownership, and the rules every change follows.

## Two responsibilities

Myrlet documentation has exactly two responsibilities:

| Responsibility | Location | Audience | Purpose |
| --- | --- | --- | --- |
| **Guides** | `docs/guides/` | Users and operators | Help someone understand and accomplish a real task with Myrlet. |
| **Internal constraints** | Everywhere else under `docs/`, plus `PRODUCT.md`, `DESIGN.md`, `CONTRIBUTING.md`, `SECURITY.md`, `SUPPORT.md`, `AGENTS.md`, and Agent-facing assets under `skills/` | Maintainers, contributors, and Agents | Constrain product, architecture, design, engineering, and verification decisions. |

The governed set is every Markdown document under `docs/`, those root files, and the Agent Skills under `skills/`. Everything outside that set is not documentation governed by this file.

`docs/guides/` is the **only** directory published to the documentation website. Internal documentation is never a second user-documentation system and is never published.

## Publication boundary

- Only Markdown under `docs/guides/` generates website pages. The builder rejects any configured section outside that directory.
- Publication is bilingual with English as the default: `docs/guides/` renders under `docs/` regardless of browser locale, and its Simplified Chinese counterparts under `docs/guides/zh/` render under `docs/zh/` with matching paired per-guide slugs and a Chinese start page. Locale discovery is explicit in `site/docs-config.json`; the English recursive scan excludes the `zh` tree, and the build fails when the locales do not publish the same paired guide slugs. A declared English-only agent guide is linked from the other locale's navigation and marked `英文` instead of being duplicated or given a language switch.
- `site/llms.txt` contains public Guide entries only. Internal documents are not listed in website navigation or `llms.txt`. Set `siteOrigin` in `site/docs-config.json` to the published docs origin so its links are absolute; without it the builder falls back to relative links.
- A guide may link to an internal document; the site renders that link to the document's GitHub source instead of publishing it. Internal architecture and other internal documents stay canonical in English.
- Guide-to-guide links and anchors must resolve at build time in every locale. Removed guides disappear from the generated output on the next build.
- The builder remains a zero-dependency static-site script. Do not add a documentation framework or generator.

## Authority and ownership

Authority follows the owning domain: this governance file owns documentation rules; `docs/architecture/` owns the normative architecture contract, followed by wire DTOs, source code and tests, then historical Issues, PRs, and Git history as context only. [DESIGN.md](../DESIGN.md) owns design principles and applicable UI specifications, subject to the architecture contract; implementation and historical context do not override accepted design rules.

| Document | Owns |
| --- | --- |
| [Architecture contract](architecture/README.md) | Core boundary, identities, invariants, non-goals, and the concept ownership index for every technical rule. |
| [Task model](architecture/task-model.md) | Task fields, lifecycle, dependencies, submission and readiness, edits, bundles, retry, coordination-only parents. |
| [Deliverables](architecture/deliverables.md) | One Task-owned Deliverable: Summary, Result, Hub-managed Artifacts, external Links, upload protocol, authorization, and retention. |
| [Spaces](architecture/spaces.md) | Logical Space catalog and Task `spaceId` reference. |
| [Scoped Prompts and Context](architecture/context.md) | The Hub/Space/Worker Markdown Prompts, the first-claim snapshot and budget, and the one-call local Context read. |
| [Authorization, Worker trust, and security](architecture/authorization.md) | Principals and tiers, Admin Local Root and remote credential lifecycle, Device Authorization, Web authentication, Task ownership and read visibility, Worker trust, capabilities, transport/filesystem safety, and the explicit no-sandbox boundary. |
| [Worker protocol](architecture/worker-protocol.md) | Worker enrollment, WSS frames, current connection, wakeup and claim, handoff, restart recovery, control socket, shutdown. |
| [Harness integration](architecture/harness-integration.md) | Adapter contract, launch mode, startup prompt, Progress/Result files, Activity capture, convergence. |
| [Hub API](architecture/hub-api.md) | HTTP/SSE routes, DTOs, errors, SSE mechanics, Snapshot, ingress bounds. |
| [Storage, configuration, and runtime state](architecture/storage.md) | `MYRLET_HOME` layout, locks, SQLite tables, Worker Task records, YAML configuration, environment variables, and all fixed bounds. |
| [Platform](architecture/platform.md) | Cargo crates, binaries and images, client surfaces, embedded Web UI, execution-local command surface. |
| [CLI reference](../skills/myrlet/references/cli.md) | Exact `myrlet` command syntax, flags, credentials, output and exit behavior. |
| [Design](../DESIGN.md) | Cross-surface design principles, design practice, review criteria, and concrete Web UI visual, interaction, accessibility, responsive, motion, token, and layout rules. |
| [Development verification](contributing/verification.md) | Local check sequence, test-suite map, and cross-process acceptance scenarios. |
| [Product brief](../PRODUCT.md) | Product positioning, target users, principles, and scope. |
| [Contributing](../CONTRIBUTING.md) | Engineering conventions, review policy, pre-release policy, and PR workflow. |
| [Agent instructions](../AGENTS.md) | Repository rules for coding Agents. |
| [Agent Skills](../skills/) | Agent-facing operating instructions and the Skill-local CLI reference; other topics link to their owning documents. |
| [Security policy](../SECURITY.md) | Private vulnerability reporting and supported-version policy. |

When a rule changes, change it in its owning document and link to it elsewhere. Do not copy the rule into a second document.

An Agent Skill intended for standalone installation keeps every operational reference inside its own directory. Links to other owning documents use absolute repository URLs or are clearly optional background, so a copied Skill and its Hub-managed, claim-captured files remain usable offline.

## Guides

Guides are organized around user journeys, not architecture chapters. Operator and Owner guides are complete in English and Simplified Chinese; the English source at `docs/guides/<name>.md` remains the default page, and `docs/guides/zh/<name>.md` is its language-switch counterpart. The agent-facing Worker Harness Execution guide is English-only: Chinese navigation links to the English original and marks it `英文`, and the page has no language switch.

| Area | Journey | Guide |
| --- | --- | --- |
| User & Operator | Understand Myrlet and run a first local Task | [Getting started](guides/getting-started.md) |
| User & Operator | Deploy Hub and Workers, including containers and TLS | [Deployment](guides/deployment.md) |
| User & Operator | Manage Workers, tiers, capabilities, Spaces, and Prompts | [Hub and Worker management](guides/hub-worker-management.md) |
| User & Operator | Make a Harness executable available to a Worker | [Harness setup](guides/harness-setup.md) |
| User & Operator | Submit, inspect, edit, cancel, and retry Tasks | [Task workflow](guides/tasks.md) |
| User & Operator | Monitor, troubleshoot, drain, and shut down | [Operations](guides/operations.md) |
| User & Operator | Back up, restore, upgrade, and roll back | [Backup and recovery](guides/backup-and-recovery.md) |
| User & Operator | Apply operational security controls | [Security operations](guides/security.md) |
| Agent | Submit, observe, steer, and coordinate Tasks as an external Owner Agent | [Owner Agent guide](guides/agent-integration.md) |
| Agent | Execute one claimed Task as the Worker Harness (English only) | [Worker Harness execution](guides/worker-harness-execution.md) |

The website navigation groups these journeys as **User & Operator Guides** and **Agent Guides**, and adds a **Technical Reference** group of links to the authoritative architecture, CLI, API, protocol, and data-model sources. Technical Reference is navigation only: those internal documents are not published as site pages, and the Doc Site never becomes Prompt storage or a runtime dependency.

A guide contains only what a user needs for its task: purpose, prerequisites, practical instructions, executable examples, expected outcomes, verification, relevant troubleshooting, and links to related guides or internal constraints. A guide may state an operational consequence, but normative schemas, permission matrices, DTOs, and complete configuration tables stay in their owning internal document.

## Maintenance rules

1. **One fact, one owner, one place.** Do not maintain duplicate field tables, protocol definitions, configuration schemas, permission matrices, or command references.
2. **Link, do not copy.** When another document needs a fact, link to its authoritative section. Preserve stable anchors where practical, and update every affected link when a document is merged, moved, or removed.
3. **Change the owning document first.** A product or architectural change updates its owning internal document in the same PR that implements or accepts it. If the change alters an accepted architecture contract, follow the Architecture Change Issue process in [CONTRIBUTING.md](../CONTRIBUTING.md).
4. **No meaningless documentation edits.** A PR that changes neither product behavior nor an architectural constraint does not need a documentation change. A PR that does must evaluate the affected guides and internal documents.
5. **Accepted decisions over proposals.** Internal documents record accepted behavior and constraints. Historical discussion, superseded alternatives, and unresolved explorations do not belong in them; keep those in the Issue or PR that owns the decision.
6. **Delete rather than preserve.** Remove a document that no longer has an owner, duplicates another document, or records only obsolete history. Do not keep redirect stubs or archived copies inside the documentation tree. A version label is allowed only where the statement depends on a specific shipped release; it never labels the current contract.
7. **Verify before claiming.** Run the documentation checks in [Development verification](contributing/verification.md#documentation-checks). A guide command, configuration example, or feature claim must match the current implementation.
8. **Agents follow the same rules.** An Agent changing documentation must identify the owning document, avoid duplicating content, update links, and run the same checks. Agents must not invent product behavior or silently resolve conflicting sources; record an unresolved conflict for a human decision.
