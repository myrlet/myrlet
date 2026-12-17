# Contributing to Myrlet

## Naming Convention

Use one format for Issues, PRs, and squash commits:

```text
type(scope): description
```

- **Types**: `feat`, `fix`, `refactor`, `docs`, `test`, `chore`, `perf`, `security`
- **Scopes**: `hub`, `worker`, `protocol`, `client`, `cli`, `app`, `security`, `architecture`, `ci`, `repo`
- English, lowercase imperative summary, <= 72 chars, no trailing period, no milestone prefixes (`Phase 1:`).

## Classifying GitHub issues

Set the native GitHub **Type** when creating or triaging an issue:

- **Bug**: Existing behavior is broken or differs from the documented contract.
- **Feature**: Add or expand supported behavior.
- **Task**: Documentation, maintenance, investigation, or verification work that is neither a bug nor a feature.

Use one type. Do not add `bug`, `enhancement`, or other labels solely to duplicate it. Keep labels that convey independent information, such as `architecture`, affected area, or priority. If your account or tool cannot set the native Type, leave it for a maintainer to set instead of using a duplicate label. These are GitHub issue types, not the title prefixes above.

## Issue-to-merge workflow

1. **Issue:** State the intended outcome and observable acceptance criteria. Separate checks required before merge from non-blocking checks that need a deployed or installed environment. Record human Maintainer approval in the Architecture Change issue before implementing a change to an accepted contract. If the approved scope changes, update the implementation issue and link the decision.
2. **PR:** Say which criteria the PR covers and what is still missing. Use `Closes #123` only when the PR delivers the complete approved implementation and meets the pre-merge criteria; otherwise use `Refs #123` or `Part of #123` and leave the implementation issue open. Use `None` for a standalone change with no linked issue.
3. **Review and merge:** State whether the PR is ready or blocked. Resolve P0/P1 findings before merging. Put worthwhile deferred P2 findings in [#241](https://github.com/myrlet/myrlet/issues/241), with the source and a reason for deferring; link a separate issue only when it needs independent scope or ownership. Confirm independent approval, applicable checks, and any required Maintainer approval on the current PR head before merging.
4. **Closeout:** Once the approved implementation merges, close its issue if no implementation or blocking acceptance criteria remain. Link any agreed non-blocking real-environment checks in [#349](https://github.com/myrlet/myrlet/issues/349) before closing; include the source, environment, and observable pass criteria, then record the tested revision and result when run. Merge or publication is not proof that those checks passed. Do not move unfinished implementation or blockers to #349.

## Anti-Overengineering Rules (Read Before Coding)

**Code is a liability, not an asset.** Retain the smallest amount of code, state, and schema that satisfies [docs/architecture/README.md](docs/architecture/README.md) and its invariants.

Before adding any new table, state, HTTP route, WSS frame, trait, config option, cache, lock, or retry/recovery path, answer all five questions:

1. Is it listed under **Explicit Non-Goals** in `docs/architecture/README.md`? *(If yes, stop immediately.)*
2. Can an existing table, state, or field represent it without adding a new mechanism?
3. Does a concrete, supported runtime path require it—not a hypothetical topology or test-only scenario?
4. Does a new abstraction or config knob have **at least two** real callers today? *(If not, inline it.)*
5. Can narrowing a responsibility boundary eliminate the need for coordination machinery altogether?

## Module Cohesion & Decoupling

Keep the codebase easy to read and change without adding unnecessary abstraction layers:

- **No monolithic god-files**: Aim to keep production `.rs` files around **<= 300–400 LOC**; files exceeding **~500 LOC** should be decomposed along clear responsibility boundaries into cohesive submodules.
- **Clean decoupling**: Separate pure domain/validation rules, SQLite persistence, transport framing (HTTP/SSE/WSS), and process/UI wiring into distinct modules with clear boundaries.
- **Keep tests out of production bloat**: Small unit tests may live beside the module; large test suites belong in `tests/` or a dedicated `tests.rs` submodule.
- **Cohesion, not ceremony**: Split to clarify ownership and decouple concerns—never create empty wrapper traits or 1-line pass-through layers.

### Pre-Release Policy (No Compatibility Shims)

Myrlet `0.1.0` is pre-release and carries **no backward-compatibility obligation** for unreleased wire DTOs, SQLite schemas, config keys, or on-disk layouts:

- Change canonical formats in place and delete the obsolete path.
- Never add migration shims, dual-read paths, compatibility aliases, or `#[allow(dead_code)]` escapes.
- Never silently rewrite or delete operator-owned files.

## Branching, PR Size, and Review Standards

- Work in an isolated branch/worktree; never force-push shared history or enable auto-merge.
- Keep each PR focused on one cohesive outcome (prefer **<= 500–800 net new LOC** for routine PRs; split milestones by crate/module).
- Any change to accepted contracts in `docs/architecture/` requires an **Architecture Change** Issue and human Maintainer approval before implementation.

### PR Review Rules

Review for **correctness, boundary discipline, clean decoupling, and net simplicity**—not defensive perfection:

| Severity | Meaning | Disposition |
| --- | --- | --- |
| **P0** | Critical security, data-integrity, or availability bug with a credible trigger | Blocking |
| **P1** | Material correctness/invariant violation, **clear over-engineering** (unapproved states/tables/routes/non-goals, unused abstractions, test-only RBAC/scaffolding), or **severe monolithic coupling** (unrelated concerns stuffed into one oversized file) | Blocking |
| **P2** | Concrete maintainability issue, missed modular split, or supported edge case | Fix or track if worthwhile |
| **P3** | Minor suggestion | Optional, no Issue needed |

- **Reviewers MUST NOT** demand speculative traits/abstractions, defensive guards for excluded topologies, or arbitrary splitting of already small cohesive files.
- **Reviewers SHOULD** actively ask both: *"Can this mechanism be deleted or simplified?"* and *"Are distinct responsibilities cleanly decoupled into focused modules?"*
- Authors cannot self-approve; if agents share one GitHub account, state the independent reviewer transparently and require human Maintainer approval for architecture, security, and protocol changes.

## Local Verification

Run and report only checks that actually executed on the PR head SHA (never claim a skipped check passed). The authoritative check sequence, including the Web build and documentation checks, lives in [Development verification](docs/contributing/verification.md#local-checks). For docs-only changes, report the applicable documentation checks without filling out a Rust checklist; follow the verification guide for exceptions.

## Documentation Rules

Documentation ownership, the publication boundary (only `docs/guides/` is published), and the
maintenance rules live in [docs/README.md](docs/README.md). Change a rule in its owning document
and link to it elsewhere; run the documentation checks in
[Development verification](docs/contributing/verification.md#documentation-checks).
