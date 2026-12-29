# Development Verification

This document owns the local check sequence, the test-suite map, and the cross-process acceptance scenarios. Engineering conventions and review policy live in [CONTRIBUTING.md](../../CONTRIBUTING.md); the architecture contract lives in [docs/architecture/](../architecture/README.md).

## Local checks

Run these commands from the repository root with Node.js 22, stable Rust, cargo-nextest and Python 3. The Hub embeds the Web build at compile time, and the cross-process tests launch the compiled `hub`, `worker`, and `myrlet` binaries. The Worker package also builds `myrlet-shim`; keep it alongside `worker` when staging the four binaries.

```bash
cargo fmt --all -- --check
npm --prefix apps/web ci
npm --prefix apps/web run typecheck
npm --prefix apps/web test
npm --prefix apps/web run build
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo build --workspace --bins
cargo nextest run --workspace --all-targets --locked
cargo test --doc --workspace --locked
python3 .github/scripts/test_classify_changes.py
```

For Web layout changes, run `npm --prefix apps/web run test:geometry` separately when [its browser prerequisites](web-tests.md#geometry-check) are available. This is not part of Vitest or the CI workflow. CI uses `npm run build` (including `tsc -b`), not the standalone `typecheck` script.

CI uses Clippy for type and borrow checking. Report only checks that actually ran on the commit being reviewed; never claim a skipped check passed. The Rust and Web workflow is [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml); for pushes to `main`, it skips changes confined to its ignored paths.

### CI change routing

The single CI workflow owns PR validation, Docker image builds, and the rolling Edge binary release. The Rust job remains present on every pull request to preserve its required status-check context. The Docs job runs independently on every PR, including code-only changes. The Docker gate remains present on every PR and verifies that change detection and any required image build completed successfully.

| Changed paths | Checks |
| --- | --- |
| apps/web/** | Build and typecheck the Web UI, run Vitest, build the required platform binaries, and build/smoke-test all three Docker targets. |
| apps/web/src/test/fixtures/protocol/** | Web checks plus the full Rust workspace sequence; the shared fixtures are asserted by crates/protocol/tests/web_contract.rs. |
| Rust source, Cargo/toolchain configuration | Build the embedded Web bundle once (without rerunning Vitest), run the full Rust format/Clippy/build/test sequence, build platform binaries, and build Docker images from those binaries. |
| Dockerfile, .dockerignore, or docker/** | Build and smoke-test Docker images. Skip separate release-binary jobs and use the Dockerfile source-build path, compiling once per architecture. |
| skills/myrlet/references/cli.md or docs/architecture/storage.md | Docs job plus focused Rust documentation-contract tests; no Web bundle, Docker, or release build. |
| Documentation, site, other Skills, brand assets, Markdown files, or the Pages workflow only | Docs job; Rust, Web, binary, and Docker build jobs are skipped. The Docker gate accepts the skip only when the classifier explicitly selected no image checks. |
| CI workflow, classifier scripts, or an unclassified path | Full validation and build pipeline. |

The classifier compares PR head to merge base and push revisions directly. Missing revisions, failed or empty diffs, and unknown paths fail closed to full checks. Version-tag events explicitly build Linux AMD64/ARM64 binaries for Docker and publish the two-architecture OCI manifests; they do not publish the rolling Edge release.

The Hub embeds apps/web/dist at compile time. The Web bundle is therefore built once whenever shipped binaries change, then uploaded as an artifact and reused by Rust validation and every platform binary job. Web tests run only when Web paths change.

For Rust changes, CI runs Clippy, builds the sibling hub, worker, and myrlet executables required by cross-process tests, then runs `cargo nextest run --workspace --all-targets --locked` and `cargo test --doc --workspace --locked`. Nextest schedules tests from separate integration-test binaries together; Cargo retains the separate rustdoc test pass because nextest does not execute doctests. Real-Harness tests remain #[ignore] and require explicit opt-in with provider credentials.

Each required platform's release binaries are compiled once. Linux binaries are built inside the same Debian Bookworm Rust environment used by the Docker source builder, preserving glibc compatibility with the Bookworm runtime images. The Linux artifacts are consumed directly by Docker builds and the same platform artifacts are consumed by the Edge release job; macOS ARM64 is built on a native macOS runner. On a binary-changing main push or a manual workflow dispatch, that macOS job also runs the native `metrics::macos::tests` smoke tests (including `the_host_reports_cpu_memory_and_disk`) so Mach and sysctl paths are exercised without adding a macOS lane to every pull request. One native Buildx builder per architecture builds the three image targets sequentially, reusing its local cache. Dockerfile/runtime-only changes retain the ordinary source-build path, so local docker build behavior remains unchanged.

For image-affecting PRs, all three targets (hub, worker, and myrlet) are built for linux/amd64 without publishing, then the Docker runtime smoke tests verify the CLI, Hub health and shutdown, Worker configuration validation, and All-in-One Hub startup plus local Worker pairing/approval and clean shutdown.

On Main, superseded Web, Rust, platform-binary, and Docker build jobs are cancelled when a newer commit arrives. Image-manifest merging and Edge publication use non-cancelling serialized concurrency so an in-progress publish is not interrupted. When shipped binary inputs change, Main builds native Linux AMD64, Linux ARM64, and macOS ARM64 binaries; the Linux artifacts are reused by the two-architecture OCI build and all three platform artifacts are published as the rolling Edge release. Docker-only changes rebuild and publish OCI images without rebuilding or republishing Edge binaries. Version tags continue to publish native AMD64 + ARM64 OCI manifests without moving the rolling Edge release.

## Documentation checks

The public documentation site is built from `docs/guides/` only. From the repository root:

```bash
node site/build-docs.mjs
node --test site/tests/*.test.mjs
```

The builder enforces the publication allowlist, rejects broken guide links and anchors in either language, requires matching paired guide slugs (declared English-only agent guides are linked, not duplicated), navigation groups, Technical Reference sources and exact language-switch pairs for genuine translations, and regenerates `site/docs/`, `site/docs/zh/`, each locale's `search-index.json`, `site/llms.txt`, `site/sitemap.xml`, and `site/robots.txt` from the Guides alone. The governance tests also check repository-internal Markdown links. The `Docs` job in [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) runs the same build and tests on every pull request, including code-only changes, so removing a file referenced by documentation cannot silently pass. The [Pages workflow](../../.github/workflows/pages.yml) builds on matching `main` pushes or manual `workflow_dispatch`. Only `refs/heads/main` can stage, upload and deploy the Pages artifact; Pages does not gate PRs.

If the classifier selects `doc_contract` without the full Rust job (CLI reference or storage contract changes), also run:

```bash
cargo test -p myrlet --test cli
cargo test -p protocol storage_names_the_protocol_progress_and_result_bounds
```

## Test-suite map

Start with the suite that crosses the boundary you changed. The [local build steps](#local-checks) prepare the Web assets and executables used by the tests.

| What you need to verify | Where to look |
| --- | --- |
| Shared Rust and Web projections | `cargo test -p protocol --test web_contract` and `src/test/protocolContract.test.ts` in the Web suite check the [same wire fixtures](../../apps/web/src/test/fixtures/protocol/). `cargo test -p protocol --test command_contract` checks write requests, receipts and control replies. |
| The CLI submits a Task, a Worker claims it, and the Worker opens Rounds and reports per-Round Progress, the Task Result, and settlement | [Cross-process scenarios](../../apps/hub/tests/e2e_resilience/), including [the process fixture](../../apps/hub/tests/e2e_resilience/e2e_process.rs) |
| Hub HTTP/WSS authorization, connection fencing, Activity, ordered lifecycle reports, or SSE invalidation | [Hub API tests](../../apps/hub/tests/api/) |
| A Worker reconnects, recovers after a restart, or retries an unacknowledged lifecycle report | [Worker runtime tests](../../apps/worker/tests/runtime/) |
| An adapter interprets Harness output or a local Task record and Round progress survive recovery | [Worker harness adapters](../../crates/worker/src/harness/), [Activity tail](../../crates/worker/src/activity/), and [Worker integration tests](../../crates/worker/tests/) |
| A state transition, Round boundary, or ownership check commits atomically | [Store tests](../../crates/store/tests/) |
| Native Harness interaction, fresh native Session launch, or recovery against the installed Pi, Claude Code, or Codex | [Real-Harness acceptance](#real-harness-acceptance) (opt-in) |

The cross-process suite uses disposable data roots and loopback ports. To run it after building the workspace binaries:

```bash
cargo test -p hub --test e2e_resilience
```

The Process fixture exercises claim and reporting without an LLM. The default `cargo test --workspace --all-targets` run includes the cross-process E2E suite.

Real-Harness tests are `#[ignore]`: they require installed Harnesses, credentials and a model budget. Run the [opt-in procedure](#real-harness-acceptance) only in an authorized isolated environment with [Harness setup](../guides/harness-setup.md).

A real-Harness result must be from the exact PR head being reviewed; evidence from a pre-rebase or earlier commit does not verify the current head.

### Real-Harness acceptance

[`real_harness`](../../apps/hub/tests/e2e_resilience/real_harness/) drives the installed Harnesses through real `hub`, `worker`, and `myrlet` processes: native bidirectional execution, CLI in-flight `append` (native Steer), request-ID dedupe, Worker and Hub restarts, a superseded connection, Cancel races, background children, and Web login plus read-only Task observation. Every test is `#[ignore]` because it spends model tokens, and it runs only for the kinds named in `MYRLET_REAL_HARNESS`. A named kind whose executable is not on `PATH` fails as a verification blocker. Build the workspace and the Web UI first:

```bash
cargo build --workspace --bins
MYRLET_REAL_HARNESS=pi,claude,codex cargo test -p hub --test e2e_resilience \
    real_harness -- --ignored --nocapture --test-threads=1
```

The Worker inherits the caller's environment. Export disposable native stores before running so the suite never writes to your own Harness state, for example `CODEX_HOME` (a `0700` copy holding only the needed `config.toml`), `CLAUDE_CONFIG_DIR`, and `PI_CODING_AGENT_SESSION_DIR`. The suite removes variables that would attach a launched Harness to a parent Claude Code session. Evidence lines start with `[evidence]`. `MYRLET_REAL_KEEP=1` keeps each disposable directory. With `MYRLET_REAL_HOLD=1`, the Web scenario writes `web.json` (`0600`) with the Hub URL and token and waits for a `release` file, so a browser can inspect the read-only Task detail projection.

Round-boundary acceptance needs real Idle evidence, not elapsed time. A passing real-Harness run observes at least one Task with a Round that settles while the execution stays live, a subsequent authorized `append` that actually opens the next Round with the correlated request ID, and a Close that drains with status `closing` before a confirmed Finish releases the claim. Assert the Round Result of each settled Round and that `rounds.usage` is `null` rather than zero when the Harness reports no usage. Do not treat a missing optional observation as a failure of the Round.

## Cross-process acceptance scenarios

Use these scenarios to review observable behavior across process boundaries when a supported scenario is not fully covered by an automated suite. They describe the implemented contract; the linked architecture documents are authoritative.

### A blocked review Task

A build has been cancelled and its dependent review Task is still `held`. The Owner can inspect the blocking build ID, see its `cancelled` status, and discover which other Tasks depend on it. Replacing that dependency with build C makes the review eligible when C reaches `finished`. If C already finished but no suitable Slot is available, the review appears `queued`. An `idle`-condition dependency instead becomes eligible when its prerequisite settles a durable Round with reason `idle`, without waiting for Finish. The Owner can inspect the hard requirements and edit them explicitly. See [Task submission and readiness](../architecture/task-model.md#submission-and-readiness).

### Two Harnesses finishing on one machine

The prompt for execution A supplies `done` with A’s Task ID. A calls it and receives a local acknowledgment while its process is still alive. The Hub can have its Result before the Worker observes process-group end and reports Finish. After Slot reuse, replay A’s command and verify that B’s Result and lifecycle remain untouched. Compare the [local command boundary](../architecture/platform.md#execution-local-cli-commands) with the [Worker’s wakeup and claim](../architecture/worker-protocol.md#wakeup-and-claim).

### One Task across several Rounds

A manual Task settles its first Round and becomes `idle` while the claim and Slot stay attached. A further authorized `append` with `--after-round 1` starts Round 2 in the same native Session; the revised Progress lives under `rounds/2/` and the settled Round 1 Result is unchanged. A repeated `append` carrying a stale `--after-round` returns `RoundMismatch` and applies nothing, and a rejected idle input returns the Task to `idle` with no new Round. Close then moves the Task to `closing`, settles the open Round with reason `Closed`, and releases the claim only after a confirmed Finish.

### Offline `myrlet context` reads

This scenario checks that the first-claim Context survives a Hub outage and a Worker restart. It remains a manual acceptance scenario: individual local-read and recovery paths are covered by tests, but no single automated test exercises this complete sequence.

1. Configure a Hub Prompt, a Space Prompt, and a Worker Prompt, each with a distinct marker string, then claim a Task in that Space with that Worker.
2. Run `myrlet context <task-id>` and capture the complete Markdown output.
3. Disconnect the Hub.
4. Run `myrlet context <task-id>` again. It must return the same `# Hub`, `# Space`, `# Worker`, and `# Task` sections, including all three marker strings.
5. Restart the Worker while the Hub is still unreachable.
6. Run `myrlet context <task-id>` for the same Task ID again and compare the captured prompts and Task definition with step 2. Check execution facts against the current local Round (`progressFile` is `null` with no open Round). Expect byte-identical output only when runtime facts also match.

The capture, reply, and budget rules are owned by [Scoped Prompts and Context — Claim snapshot](../architecture/context.md#claim-snapshot) and [Context](../architecture/context.md#context); the restart boundary by [Worker protocol — Restart recovery](../architecture/worker-protocol.md#restart-recovery).

### Claim races, lost acknowledgements, and recovery

| Scenario | Expected observation |
| --- | --- |
| Worker A stays silent. The Hub wakes B, then both claim. | Before either claim the Task is `queued` with no claim. After the race exactly one claim exists. A lost claim acknowledgment recovers the winning assignment. |
| Sync A times out, local content changes to B, and the Worker reconnects. | After the monotonic `observedAtMs` stamp advances and B is confirmed, delayed A cannot overwrite B. If A committed but its acknowledgment was lost, restart also converges to B. Exercise both cases independently for Progress and Result. |
| A managed Worker holds the instance lock but the socket is unavailable during `myrlet progress <task-id>`. | Direct writes cannot bypass the lock. Do not assume a local receipt or that a new intent was persisted. On restart verify that an already durable pending report replays with its original stamp; a later valid file gets a newer stamp. An old Round file must not affect the current Round. |
| A stored Hub Result exists when the Worker restarts. | Incomplete recovery and read errors preserve it. After recovery, test an empty file and a confirmed deletion separately. Each clears the Hub Task Result, and repeating the sync leaves it absent. |
| A lifecycle report is lost after the Worker persisted it but before the Hub acknowledged it. | The Worker resends the ordered report with the same `seq`; the Hub answers a duplicate receipt without re-applying the event, and a stale or gapped `seq` is rejected rather than applied to the wrong Round. |

### Boundaries these scenarios pin down

- The atomic pickup exchange covers competing Workers, concurrent cancellation, and a crash between claim and Harness launch.
- Local Worker signaling and its acknowledgment boundary: a duplicate `done` for an old Task leaves a newer Task on the same Slot untouched.
- Digest inputs are the exact Markdown bytes; the Hub enforces Task ownership and the monotonic `observedAtMs` stamp at its write boundary.
- Verify Harness identity selection with both Worker tiers: a `worker`-tier Harness can read within its grants or claim, but cannot cancel Tasks. An `owner`-tier Harness may cancel via the CLI. Neither can rotate credentials as a Worker. An API owner can coordinate without becoming a Worker; `readonly` can observe globally but not write.

Pre-release formats can change directly, with no shims.
