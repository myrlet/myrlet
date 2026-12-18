//! Worker execution-boundary guard: a Worker whose `MYRLET_HOME` also holds local Hub state
//! refuses to start unless the operator explicitly accepts that shared deployment
//! (`authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox`).
//!
//! The guard reads one Worker-only environment variable and inspects the canonical Hub-owned
//! paths under the Worker's own data root. It proves a Hub footprint, not that a Hub is
//! running, and it never inspects the network or the physical host.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;

use protocol::MyrletHome;

/// The only accepted value is `shared`; any other non-empty value is a configuration error.
const ENV_EXECUTION_BOUNDARY: &str = "MYRLET_WORKER_EXECUTION_BOUNDARY";
const SHARED: &str = "shared";

const SECURITY_ERROR: &str = "\
SECURITY ERROR: Co-located Hub detected.

The Worker shares a local Myrlet data root with the Hub.
Harness processes may access Hub administrative credentials
and Hub-managed data.

Running untrusted Harnesses in this deployment is not recommended.

Recommended deployment:
Run the Worker in an isolated VM or on a separate Host.

If you intentionally accept this risk, configure:

MYRLET_WORKER_EXECUTION_BOUNDARY=shared";

const SECURITY_WARNING: &str = "\
SECURITY WARNING: Co-located Hub detected; starting with MYRLET_WORKER_EXECUTION_BOUNDARY=shared.

The Worker and Hub share one Myrlet data root, so Harness processes may access Hub
administrative credentials and Hub-managed data. `shared` acknowledges this risk; it adds
no isolation. Run untrusted Harnesses in an isolated VM or on a separate Host.";

/// Whether the resolved data root carries any canonical Hub-owned state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HubFootprint {
    Absent,
    Present,
}

/// The resolved execution boundary of this Worker's data root.
///
/// `Shared` exists only when a Hub footprint is actually present *and* the operator supplied
/// `shared`; a standalone Worker is `Standalone` whether or not the variable is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boundary {
    Standalone,
    Shared,
}

/// Resolve the execution boundary of `home`: parse the operator's choice and inspect the
/// canonical Hub-owned paths. A footprint without the exact `shared` opt-in fails closed.
///
/// This never prints; the caller decides when the security warning is visible, so a
/// standalone Worker that happens to set `shared` is silent.
pub fn resolve(home: &MyrletHome) -> Result<Boundary, String> {
    let consent = parse(std::env::var_os(ENV_EXECUTION_BOUNDARY))?;
    decide(hub_footprint(home)?, consent)
}

/// Emit the co-location warning, at most once per process.
///
/// The session path re-applies the rule on every connection, so the warning must not repeat
/// on each reconnect; a process has one data root, making one warning enough.
pub fn warn_shared() {
    static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if WARNED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    // `tracing` defaults to error-only, so the warning goes to stderr directly to stay
    // visible under a supervisor that sets no `RUST_LOG` filter.
    eprintln!("{SECURITY_WARNING}");
}

/// Parse the configured boundary. An empty value is exactly like an unset one; any other
/// value than `shared` is a configuration error, never silent consent.
fn parse(configured: Option<OsString>) -> Result<bool, String> {
    match configured.as_deref() {
        None => Ok(false),
        Some(value) if value.is_empty() => Ok(false),
        Some(value) if value == OsStr::new(SHARED) => Ok(true),
        Some(value) => Err(format!(
            "invalid {ENV_EXECUTION_BOUNDARY} value {value:?}; only `shared` is accepted"
        )),
    }
}

/// Apply the startup rule to a parsed consent and an observed footprint. Only a present
/// footprint can make the boundary `Shared`, so an explicit `shared` value on a standalone
/// Worker changes nothing and warns about nothing.
fn decide(footprint: HubFootprint, consent: bool) -> Result<Boundary, String> {
    match (footprint, consent) {
        (HubFootprint::Absent, _) => Ok(Boundary::Standalone),
        (HubFootprint::Present, true) => Ok(Boundary::Shared),
        (HubFootprint::Present, false) => Err(SECURITY_ERROR.to_owned()),
    }
}

/// Look for the canonical Hub-owned paths under the Worker's own data root. A missing path is
/// absence; any other inspection error fails closed instead of being read as "no Hub".
fn hub_footprint(home: &MyrletHome) -> Result<HubFootprint, String> {
    let markers = [
        home.hub_database(),
        home.hub_config(),
        home.hub_lock(),
        home.hub_artifacts_dir(),
        home.hub_archives_dir(),
    ];
    for path in markers {
        match fs::symlink_metadata(&path) {
            Ok(_) => return Ok(HubFootprint::Present),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!(
                    "could not inspect {} for a local Hub footprint: {error}",
                    path.display()
                ))
            }
        }
    }
    Ok(HubFootprint::Absent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_home() -> (tempfile::TempDir, MyrletHome) {
        let directory = tempfile::tempdir().expect("temp dir");
        let home = MyrletHome::resolve(Some(directory.path())).expect("MYRLET_HOME");
        (directory, home)
    }

    fn seed(path: PathBuf) {
        fs::create_dir_all(path.parent().expect("marker parent")).expect("marker parent");
        fs::write(path, b"").expect("marker");
    }

    fn evaluate(configured: Option<&str>, footprint: HubFootprint) -> Result<Boundary, String> {
        decide(footprint, parse(configured.map(OsString::from))?)
    }

    #[test]
    fn a_standalone_home_starts_without_configuration() {
        let (_directory, home) = temp_home();
        assert_eq!(hub_footprint(&home).expect("scan"), HubFootprint::Absent);
        assert_eq!(
            evaluate(None, HubFootprint::Absent),
            Ok(Boundary::Standalone)
        );
    }

    #[test]
    fn a_standalone_home_with_explicit_shared_stays_standalone() {
        // `shared` is consent for a co-located root; without a footprint it is inert, so no
        // co-location warning may be emitted.
        assert_eq!(
            evaluate(Some("shared"), HubFootprint::Absent),
            Ok(Boundary::Standalone)
        );
    }

    #[test]
    fn a_shared_home_without_opt_in_is_refused() {
        let (_directory, home) = temp_home();
        seed(home.hub_database());
        assert_eq!(hub_footprint(&home).expect("scan"), HubFootprint::Present);
        assert_eq!(
            evaluate(None, HubFootprint::Present),
            Err(SECURITY_ERROR.to_owned())
        );
    }

    #[test]
    fn every_canonical_hub_marker_counts_as_a_footprint() {
        let markers: [fn(&MyrletHome) -> PathBuf; 5] = [
            MyrletHome::hub_database,
            MyrletHome::hub_config,
            MyrletHome::hub_lock,
            MyrletHome::hub_artifacts_dir,
            MyrletHome::hub_archives_dir,
        ];
        for marker in markers {
            let (_directory, home) = temp_home();
            seed(marker(&home));
            assert_eq!(
                hub_footprint(&home).expect("scan"),
                HubFootprint::Present,
                "{} is a Hub footprint",
                marker(&home).display()
            );
        }
    }

    #[test]
    fn an_explicit_shared_value_allows_a_shared_root() {
        assert_eq!(
            evaluate(Some("shared"), HubFootprint::Present),
            Ok(Boundary::Shared)
        );
    }

    #[test]
    fn an_empty_value_is_treated_as_unset() {
        assert_eq!(
            evaluate(Some(""), HubFootprint::Absent),
            Ok(Boundary::Standalone)
        );
        assert_eq!(
            evaluate(Some(""), HubFootprint::Present),
            Err(SECURITY_ERROR.to_owned())
        );
    }

    #[test]
    fn an_unsupported_value_is_refused_even_without_a_hub() {
        for value in ["isolated", "Shared", "shared ", "0", "true"] {
            for footprint in [HubFootprint::Absent, HubFootprint::Present] {
                let error = evaluate(Some(value), footprint).expect_err("must refuse");
                assert!(
                    error.contains(ENV_EXECUTION_BOUNDARY) && error.contains("only `shared`"),
                    "{value:?}: {error}"
                );
            }
        }
    }

    #[test]
    fn an_inspection_error_fails_closed_instead_of_meaning_absence() {
        let (_directory, home) = temp_home();
        // A plain file where the Hub directory belongs makes the lookups fail with
        // `ENOTDIR`, which must not be mistaken for "no Hub".
        fs::write(home.hub_database().parent().expect("hub dir"), b"").expect("blocking file");
        let error = hub_footprint(&home).expect_err("must fail closed");
        assert!(error.contains("could not inspect"), "{error}");
    }
}
