# CI and verification

The [Rust and Web workflow](../../.github/workflows/ci.yml) runs on pull requests and pushes to `main` that change files outside its ignored paths. A change confined to documentation, the static site, skills, assets, root Markdown, or the Pages workflow skips this workflow. The [Pages workflow](../../.github/workflows/pages.yml) builds the public site on pull requests that change its inputs.

## Check the application locally

Run these commands from the repository root with Node.js 22 and stable Rust. The Hub embeds the Web build at compile time, and the cross-process tests launch the compiled `hub`, `worker`, and `myrlet` binaries.

```bash
cargo fmt --all -- --check
npm --prefix apps/web ci
npm --prefix apps/web run typecheck
npm --prefix apps/web test
npm --prefix apps/web run build
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo build --workspace --bins
cargo test --workspace --all-targets
```

CI uses Clippy for type and borrow checking. The repository also asks contributors to run the standalone `cargo check` locally. See [E2E testing](e2e.md) to locate a specific suite.

## Check the public guides

Run `node site/build-docs.mjs` from the repository root. Open `site/docs/index.html` and check the changed guide, its navigation links, and the corresponding entry in `site/llms.txt`. Commit the Markdown source. The builder recreates the generated files.
