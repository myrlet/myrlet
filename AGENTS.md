# Repository Agent Instructions

Myrlet is a self-hosted, single-Hub Task Broker. `docs/architecture/` is the normative
contract for `0.1.0`: never implement an Explicit Non-Goal, and never change an accepted
contract without an approved Architecture Change Issue.

## Loading requirements

`AGENTS.md` is the only unconditional repository instruction. Load the rest only when the task
needs it:

- Read the owning section in the [concept ownership index](docs/architecture/README.md#concept-ownership-index)
  for the behavior you change, then that one section or document. Do not load the whole
  architecture tree, and do not read a complete document when one section is sufficient.
- For architecture, security, protocol, persistence, or lifecycle changes, also read the
  applicable [Core Invariants](docs/architecture/README.md#core-invariants) and
  [Explicit Non-Goals](docs/architecture/README.md#explicit-non-goals-cut-from-baseline) sections.
- Read [CONTRIBUTING.md](CONTRIBUTING.md) for engineering conventions, review, or delivery.
- Read the applicable [docs/contributing/design.md](docs/contributing/design.md) sections for graphical-interface work.
- Read [docs/README.md](docs/README.md) only for documentation governance or site changes.
- Read [docs/contributing/verification.md](docs/contributing/verification.md) for the checks
  your change requires.

`docs/guides/` is public user documentation, not a constraint on implementation.

## Boundaries

- Repository instructions here are separate from product runtime instructions seeded into a
  Hub (`crates/protocol/src/context/prompt.rs`). Do not merge the two audiences.
- Change a rule only in its owning document and link to it elsewhere.
- Prefer deletion, existing mechanisms, and the smallest state/schema that satisfies the
  architecture; add no table, state, route, frame, env var, trait, or config without the
  owning section allowing it.
- Keep production modules cohesive and small, and split by responsibility rather than by
  wrapper layers.
- Work in an isolated branch/worktree. Never force-push shared history or enable auto-merge.

## Verify

Run the applicable checks in
[docs/contributing/verification.md](docs/contributing/verification.md#local-checks) and report
only what actually ran. Documentation changes also run the site build and tests there.
