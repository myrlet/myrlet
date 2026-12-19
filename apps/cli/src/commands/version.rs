//! Read-only package and build-revision reporting.

use std::io::{self, Write};

use serde::Serialize;

use super::render;
use crate::CliError;

const PACKAGE_VERSION: &str = env!("CARGO_PKG_VERSION");
const GIT_REVISION: Option<&str> = option_env!("MYRLET_GIT_REVISION");

#[derive(Serialize)]
struct VersionInfo<'a> {
    version: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<&'a str>,
}

pub(super) fn execute<W: Write>(json: bool, stdout: &mut W) -> Result<(), CliError> {
    render_version(stdout, json, PACKAGE_VERSION, GIT_REVISION)
}

fn render_version<W: Write>(
    stdout: &mut W,
    json: bool,
    version: &str,
    revision: Option<&str>,
) -> Result<(), CliError> {
    let info = VersionInfo { version, revision };
    render(stdout, &info, json, |out| {
        write_human(out, version, revision)
    })
}

fn write_human<W: Write>(out: &mut W, version: &str, revision: Option<&str>) -> io::Result<()> {
    if let Some(revision) = revision {
        writeln!(out, "myrlet {version} (revision {revision})")
    } else {
        writeln!(out, "myrlet {version}")
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn human_output_includes_revision_only_when_available() {
        let mut with_revision = Vec::new();
        render_version(&mut with_revision, false, "0.1.0", Some("abc123")).unwrap();
        assert_eq!(
            String::from_utf8(with_revision).unwrap(),
            "myrlet 0.1.0 (revision abc123)\n"
        );

        let mut without_revision = Vec::new();
        render_version(&mut without_revision, false, "0.1.0", None).unwrap();
        assert_eq!(
            String::from_utf8(without_revision).unwrap(),
            "myrlet 0.1.0\n"
        );
    }

    #[test]
    fn json_output_includes_revision_only_when_available() {
        let mut with_revision = Vec::new();
        render_version(&mut with_revision, true, "0.1.0", Some("abc123")).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&with_revision).unwrap();
        assert_eq!(value, json!({"version": "0.1.0", "revision": "abc123"}));

        let mut without_revision = Vec::new();
        render_version(&mut without_revision, true, "0.1.0", None).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&without_revision).unwrap();
        assert_eq!(value, json!({"version": "0.1.0"}));
    }
}
