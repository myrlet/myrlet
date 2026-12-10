# Repository Agent Instructions

- Read this file, `CONTRIBUTING.md`, `docs/README.md`, and `docs/architecture/README.md` before writing code.
- Before changing or reviewing a user-facing interface, read [DESIGN.md](DESIGN.md) and the applicable design-system rules (for Web UI, [docs/design/ui-system.md](docs/design/ui-system.md)). Preserve existing design decisions and report visual verification separately from automated checks.
- `docs/architecture/` is the **single normative contract** for Myrlet `0.1.0`. **Never** implement anything listed under Explicit Non-Goals, and **never** silently alter a contract without an approved Architecture Change Issue.
- Each concept has one owning section listed in `docs/architecture/README.md` (Concept ownership index); change the rule only there and link to it elsewhere.
- Documentation has two responsibilities: `docs/guides/` is the only public, website-published, task-oriented guide source; everything else is an internal constraint. Do not duplicate content between them. Follow [docs/README.md](docs/README.md) and run its documentation checks when changing docs.
- **Anti-overengineering guardrails**:
  - Do not add new SQLite tables, Task states, HTTP routes, WSS frames, env vars, or trait methods outside `docs/architecture/`.
  - Keep the generic Harness Adapter minimal: `submit`, `cancel`, and the single in-flight `append` control authorized by [Harness integration](docs/architecture/harness-integration.md#non-invasive-adapters). No pause/resume state machines, cross-Task native Session scanning/restore, speculative capability discovery, generic recovery, or extra orchestration.
  - Use `camelCase` consistently across all HTTP and WSS JSON DTOs; keep one canonical type per concept (no duplicate domain vs. wire structs).
  - Wrap single-writer Hub SQLite work behind one-permit `block_in_place` on multi-thread Tokio (no actor threads, connection pools, or 3-table polling Outbox).
  - Do not introduce abstractions, traits, or config knobs for a single current call site.
- **Modular file & decoupling discipline**:
  - Split code into cohesive, single-responsibility modules rather than dumping unrelated logic into one monolithic file (keep production `.rs` files generally **<= 300–400 LOC**; treat **> 500 LOC** as a strong split signal).
  - Separate concerns cleanly (e.g., transport/HTTP handlers vs. storage queries vs. pure validation/state rules; large tests in `tests/` or dedicated `tests.rs` modules). Split by clear domain cohesion—never by pointless wrapper layers.
- **Pre-release policy**: no backward-compatibility shims, migration scripts, dual-read paths, or `#[allow(dead_code)]` escapes.
- **Core invariants never weaken**: constant-time SHA-256 bearer verification (`Admin` / `Worker`), mandatory WSS TLS verification, POSIX `0600`/`0700` & symlink/traversal checks (including `worker.yaml` and lock files), single-instance locks, handoff idempotency (never double-submit; a Task is claimed at most once), the one in-memory current connection per Worker with its connection token required on every Worker HTTP write, monotonic `observedAtMs` stamps, single-writer precondition checks, Task ownership with per-Task authority, and honest uncertainty (6 Task states, no success/failure verdict; `uncertain` whenever process identity cannot be proven).
- Work in an isolated branch/worktree per focused PR (keep routine PRs concise; split large milestones by crate/module). Never force-push shared history or auto-merge.
- Run and report actual local checks before claiming completion. The authoritative sequence is in [docs/contributing/verification.md](docs/contributing/verification.md#local-checks); it includes formatting, workspace checks, Clippy, tests, and the Web build.
