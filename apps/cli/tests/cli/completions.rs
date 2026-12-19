//! `myrlet completions <shell>` script generation and usage errors.

use std::os::fd::OwnedFd;
use std::process::{Command, Stdio};

use crate::support::*;

#[tokio::test]
async fn completions_writes_a_script_for_each_supported_shell() {
    for (shell, marker) in [
        ("bash", "_myrlet()"),
        ("zsh", "#compdef myrlet"),
        ("fish", "complete -c myrlet"),
    ] {
        let (code, out, err) = run(&["completions", shell], None, None).await;
        assert_eq!(code, ExitCode::SUCCESS, "{shell}: {err}");
        assert!(err.is_empty(), "{shell}: {err}");
        assert!(
            out.contains(marker),
            "{shell} script omits {marker:?}: {out}"
        );
        assert!(out.contains("doctor"), "{shell} script omits doctor");
        assert!(
            out.contains("completions"),
            "{shell} script omits completions"
        );
    }
}

#[tokio::test]
async fn completions_requires_a_supported_shell_and_rejects_json() {
    for args in [
        vec!["completions"],
        vec!["completions", "elvish"],
        vec!["completions", "bash", "zsh"],
    ] {
        let (code, out, err) = run(&args, None, None).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
        assert!(out.is_empty(), "{args:?}: {out}");
        assert!(err.contains("error:"), "{args:?}: {err}");
    }

    for args in [
        vec!["--json", "completions", "bash"],
        vec!["completions", "bash", "--json"],
    ] {
        let (code, out, err) = run(&args, None, None).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
        assert!(out.is_empty(), "{args:?}: {out}");
        let value: Value = serde_json::from_str(err.trim()).expect("stderr is valid JSON");
        assert_eq!(value["error"]["code"], "UsageError", "{args:?}");
        assert!(
            value["error"]["message"]
                .as_str()
                .unwrap()
                .contains("--json"),
            "{args:?}: {value}"
        );
    }
}

/// A closed stdout pipe must end the command cleanly instead of panicking.
#[test]
fn completions_ignores_a_closed_stdout_pipe() {
    let (reader, writer) = std::os::unix::net::UnixStream::pair().unwrap();
    drop(reader);
    let stdout: Stdio = OwnedFd::from(writer).into();
    let output = Command::new(env!("CARGO_BIN_EXE_myrlet"))
        .args(["completions", "bash"])
        .stdout(stdout)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
