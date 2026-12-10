# Repository Agent Instructions

Myrlet is a self-hosted, single-Hub Task Broker. `docs/architecture/` is the normative
contract for `0.1.0`: never implement an Explicit Non-Goal, and never change an accepted
contract without an approved Architecture Change Issue.

## Read what your change touches

1. This file.
2. The owning section in the [concept ownership index](docs/architecture/README.md#concept-ownership-index)
   for the behavior you change, then the one document it links. Do not preload the tree.
3. [CONTRIBUTING.md](CONTRIBUTING.md) for engineering conventions and review policy.
4. [DESIGN.md](DESIGN.md) only for graphical-interface work.
5. [docs/README.md](docs/README.md) only when changing documentation or the site.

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
