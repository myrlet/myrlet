//! Global flags, help, usage errors, and the CLI reference check.

use crate::support::*;

#[tokio::test]
async fn json_flag_anywhere_and_usage_errors() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (before, _) = ok(&["--json", "tasks", "list"], &url).await;
    let before: Value = serde_json::from_str(&before).unwrap();
    assert_eq!(before["totalTasks"], 1);
    assert_eq!(before["eventCursor"], 41);
    let (after, _) = ok(&["tasks", "list", "--json"], &url).await;
    let after: Value = serde_json::from_str(&after).unwrap();
    assert_eq!(after["tasks"][0]["id"], "task_01");
    let (code, out, _) = run(&["tasks", "list"], Some(url.as_str()), None).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(out.is_empty());
    let (code, _, err) = run(&["bogus"], Some(url.as_str()), Some("admin-token")).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("unknown command"), "{err}");
    // Execution-local commands do not need the Admin token, only `MYRLET_HOME`.
    let (code, _, err) = run(&["done", "task_01"], Some(url.as_str()), None).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("MYRLET_HOME"), "{err}");

    let (code, help, _) = run(&["--help"], None, None).await;
    assert_eq!(code, ExitCode::SUCCESS);
    for flag in [
        "--source-task-id",
        "--tag",
        "--preferred-worker-id",
        "--preferred-role",
        "--preferred-model",
        "--timeout-seconds",
    ] {
        assert!(help.contains(flag), "HELP omits {flag}: {help}");
    }
}

/// Global flags are recognized only where a flag name is expected, so a flag value that
/// looks global stays a value and never changes the command that runs.
#[tokio::test]
async fn global_flags_parse_only_in_flag_position() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    // `--reason` owns the next token, even when it looks like the global help flag.
    let (out, _) = ok(&["tasks", "cancel", "task_01", "--reason", "--help"], &url).await;
    assert!(out.starts_with("Task: task_01"), "{out}");
    assert!(!out.contains("USAGE:"), "{out}");
    let requests = hub.all();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/v1/tasks/task_01/cancel");
    assert_eq!(requests[0].body["reason"], "--help");

    // The same holds for a value that looks like `--json`: the output stays human-readable.
    let (out, _) = ok(&["tasks", "cancel", "task_01", "--reason", "--json"], &url).await;
    assert!(out.starts_with("Task: task_01"), "{out}");
    assert!(serde_json::from_str::<Value>(&out).is_err(), "{out}");
    let requests = hub.all();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].body["reason"], "--json");

    // In flag position the globals still work before the group and before the subcommand.
    for args in [
        vec!["tasks", "--json", "list"],
        vec!["tasks", "list", "--json"],
    ] {
        let (out, _) = ok(&args, &url).await;
        let list: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(list["tasks"][0]["id"], "task_01", "{args:?}");
    }
    assert_eq!(hub.all().len(), 4, "global flags never reach the Hub");

    // Help in flag position still prints the reference, even without a command's arguments.
    for args in [
        vec!["--help"],
        vec!["-h"],
        vec!["tasks", "--help"],
        vec!["tasks", "show", "--help"],
        vec!["tasks", "show", "task_01", "--help"],
    ] {
        let (out, _) = ok(&args, &url).await;
        assert!(out.contains("USAGE:"), "{args:?}: {out}");
    }
    assert_eq!(hub.all().len(), 4, "help never reaches the Hub");

    // An unknown flag name is still a usage error, never a value.
    let (code, _, err) = ok_err(&["tasks", "list", "--nope"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--nope requires a value"), "{err}");
    let (code, _, err) = ok_err(&["tasks", "list", "--nope", "value"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("unexpected argument \"--nope\""), "{err}");
    assert_eq!(hub.all().len(), 4, "unknown flags never reach the Hub");
}

#[tokio::test]
async fn repeated_single_value_flags_are_usage_errors() {
    for args in [
        vec!["tasks", "list", "--limit", "1", "--limit", "2"],
        vec![
            "tasks", "submit", "--title", "one", "--title", "two", "--prompt", "P",
        ],
    ] {
        let (code, _, err) = run(&args, Some("http://127.0.0.1:1"), Some("admin-token")).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
        assert!(err.contains("may only be given once"), "{args:?}: {err}");
    }
}

/// Every `<group> <command>` pair in `myrlet --help` must appear in the documented CLI
/// reference, and every documented command must exist in `--help`.
#[tokio::test]
async fn help_and_cli_reference_agree() {
    let (help, _) = ok(&["--help"], "http://127.0.0.1:1").await;
    let help_commands = help_commands(&help);
    assert!(!help_commands.is_empty(), "{help}");

    let reference = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../skills/myrlet/references/cli.md"),
    )
    .unwrap();
    let documented = reference_commands(&reference);
    assert!(!documented.is_empty(), "{reference}");

    for command in &help_commands {
        assert!(
            documented.contains(command),
            "`{command}` is in --help but missing from cli.md"
        );
    }
    for command in &documented {
        assert!(
            help_commands.contains(command),
            "`{command}` is in cli.md but missing from --help"
        );
    }
}

/// The `<group> <command>` pair a command line names, ignoring option and placeholder
/// tokens such as `[--json]` and `<id>`.
fn command_pair(line: &str) -> Option<String> {
    let mut tokens = line.split_whitespace().filter(|token| {
        !token.starts_with('-') && !token.starts_with('[') && !token.starts_with('<')
    });
    let group = tokens.next()?;
    match tokens.next() {
        Some(subcommand) if subcommand.chars().all(|c| c.is_ascii_lowercase()) => {
            Some(format!("{group} {subcommand}"))
        }
        _ => Some(group.to_string()),
    }
}

/// The `<group> <command>` prefix of each entry in the `--help` usage block.
///
/// Entries are indented by exactly two spaces; continuation lines and description-only
/// lines are indented further, and credential/env lines start with `MYRLET_`.
fn help_commands(help: &str) -> std::collections::BTreeSet<String> {
    help.lines()
        .filter_map(|line| {
            let line = line.strip_prefix("  ")?;
            if line.starts_with(' ') || line.starts_with("MYRLET_") {
                return None;
            }
            command_pair(line)
        })
        .collect()
}

/// The `<group> <command>` pairs documented in the `cli.md` command table.
///
/// Each row's Command cell may contain two alternatives separated by `/` (for example
/// `workers rotate <id>` / `workers revoke <id>`); both are documented commands.
fn reference_commands(reference: &str) -> std::collections::BTreeSet<String> {
    let mut commands = std::collections::BTreeSet::new();
    for row in reference
        .lines()
        .filter(|line| line.starts_with("| `myrlet "))
    {
        let cell = row.split('|').nth(1).unwrap_or_default().replace('`', "");
        for alternative in cell.split('/') {
            let alternative = alternative.trim();
            let alternative = alternative.strip_prefix("myrlet ").unwrap_or(alternative);
            if let Some(command) = command_pair(alternative) {
                commands.insert(command);
            }
        }
    }
    commands
}
