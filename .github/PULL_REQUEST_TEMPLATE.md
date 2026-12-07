## Summary
<!-- 1-3 concise sentences in one normal paragraph: what changed and why? Do not default to a list.
     If multiple items are truly necessary, keep each list item on a single line.
     Put longer explanation in its own paragraph, separated by a blank line; never hard-wrap a long paragraph inside a list item. -->

## Linked Issue
<!-- Closes #123 / Part of #123 / Refs #123 -->

## Simplicity, Modularity & Boundary Check
- [ ] Does not introduce anything in `docs/architecture/README.md` Explicit Non-Goals
- [ ] No new SQLite table, Task state, HTTP route, WSS frame, or config option outside `docs/architecture/` (or approved in an Architecture Change Issue)
- [ ] Concerns are cleanly decoupled into focused modules (no monolithic god-files > ~500 LOC, and no speculative wrapper abstractions)
- [ ] No compatibility shims, dual-read paths, or `#[allow(dead_code)]`
- [ ] Documentation evaluated per `docs/README.md`: Guides updated only for user-facing changes; internal constraints updated at their owning document; no duplicated content
- [ ] Net LOC (`git diff --shortstat`): <!-- paste output -->

## Verification
<!-- Report only commands that actually ran on this commit SHA -->
Report every command from [Development verification](../docs/contributing/verification.md#local-checks) that applies:
- `cargo fmt --all -- --check`:
- `npm --prefix apps/web run typecheck`, `npm --prefix apps/web test`, `npm --prefix apps/web run build`:
- `cargo check --workspace --all-targets`:
- `cargo clippy --workspace --all-targets -- -D warnings`:
- `cargo build --workspace --bins`:
- `cargo test --workspace --all-targets`:
- `node site/build-docs.mjs` and `node --test site/tests/*.test.mjs` (docs/site changes):
- Additional runtime/visual evidence (if applicable):
