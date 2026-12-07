//! Opt-in acceptance against the REAL installed Harnesses (Pi, Claude Code, Codex) through
//! real `hub`, `worker` and `myrlet` processes. Every test is `#[ignore]` (it spends model
//! tokens and takes minutes) and additionally runs only for the Harness kinds named in
//! `MYRLET_REAL_HARNESS` (comma-separated `pi,claude,codex`). A requested kind whose
//! executable is not on `PATH` fails as a verification blocker instead of passing.
//!
//! ```text
//! cargo build --workspace --bins
//! MYRLET_REAL_HARNESS=pi,claude,codex cargo test -p myrlet-hub --test e2e_resilience \
//!     real_harness -- --ignored --nocapture --test-threads=1
//! ```
//!
//! The Worker inherits the caller's environment, so the caller chooses the Harness
//! configuration and native Session stores (for example disposable `CODEX_HOME`,
//! `CLAUDE_CONFIG_DIR` and `PI_CODING_AGENT_SESSION_DIR`). Variables that would link the
//! Harness to a parent Claude Code session are removed. Evidence (answers, timings, counts)
//! is printed to stderr with an `[evidence]` prefix.

mod env;
mod evidence;
mod interaction;
mod reliability;
mod session_reuse;
mod web;

pub(crate) use env::RealEnv;

/// The variable selecting which installed Harnesses the suite verifies.
const SELECT: &str = "MYRLET_REAL_HARNESS";

/// Whether this run verifies `kind`; panics as a verification blocker when it was requested
/// but its executable cannot be found.
pub(crate) fn requested(kind: &str) -> bool {
    let selected = std::env::var(SELECT).unwrap_or_default();
    if !selected.split(',').map(str::trim).any(|name| name == kind) {
        eprintln!("[skip] {kind}: not named in {SELECT}={selected:?}");
        return false;
    }
    let Some(path) = on_path(kind) else {
        panic!(
            "verification blocker: {SELECT} requests `{kind}` but no `{kind}` executable is on \
             PATH; install it or remove it from {SELECT}"
        );
    };
    let version = std::process::Command::new(&path)
        .arg("--version")
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .unwrap_or_default();
    eprintln!("[evidence] {kind}: {} ({version})", path.display());
    true
}

fn on_path(program: &str) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join(program))
            .find(|candidate| {
                std::fs::metadata(candidate)
                    .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            })
    })
}

/// One `#[ignore]`d test per Harness kind for an `async fn(&'static str)` scenario.
macro_rules! per_harness {
    ($scenario:ident) => {
        per_harness!($scenario: pi, claude, codex);
    };
    ($scenario:ident: $($kind:ident),+) => {
        mod $scenario {
            $(
                #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
                #[ignore = "spends model tokens on a real installed Harness; see real_harness"]
                async fn $kind() {
                    if crate::real_harness::requested(stringify!($kind)) {
                        super::$scenario(stringify!($kind)).await;
                    }
                }
            )+
        }
    };
}
pub(crate) use per_harness;
