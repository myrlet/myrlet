//! Global flags, help, usage errors, and the CLI reference check.

use std::collections::{BTreeMap, BTreeSet};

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

    // An unknown flag name is a usage error in flag position, and it never consumes the
    // token that follows it.
    let (code, _, err) = ok_err(&["tasks", "list", "--nope"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(
        err.contains("unknown flag \"--nope\" for tasks list"),
        "{err}"
    );
    let (code, _, err) = ok_err(&["tasks", "list", "--nope", "value"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(
        err.contains("unknown flag \"--nope\" for tasks list"),
        "{err}"
    );
    assert_eq!(hub.all().len(), 4, "unknown flags never reach the Hub");
}

#[tokio::test]
async fn unknown_flags_and_commands_suggest_the_closest_name() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (code, _, err) = ok_err(&["tasks", "list", "--stat", "queued"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(
        err.contains("unknown flag \"--stat\" for tasks list"),
        "{err}"
    );
    assert!(err.contains("hint: did you mean \"--status\"?"), "{err}");
    assert!(
        err.contains("run `myrlet tasks list --help` for the accepted flags"),
        "{err}"
    );

    let (code, _, err) = ok_err(&["task", "list"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("unknown command \"task\""), "{err}");
    assert!(err.contains("hint: did you mean \"tasks\"?"), "{err}");

    assert!(hub.all().is_empty(), "usage errors never reach the Hub");
}

#[tokio::test]
async fn json_usage_errors_are_single_json_objects() {
    let (code, _, err) = run(&["--json", "bogus"], None, None).await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    let error: Value = serde_json::from_str(err.trim()).expect("stderr is valid JSON");
    assert_eq!(error["error"]["code"], "UsageError");
    assert_eq!(error["error"]["exitCode"], 2);
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("unknown command"), "{message}");

    // `--json` counts only where a flag name is expected. After an unknown command it is
    // never reached, so the failure stays human-readable.
    let (code, _, err) = run(&["bogus", "--json"], None, None).await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.starts_with("error: "), "{err}");
    assert!(serde_json::from_str::<Value>(err.trim()).is_err(), "{err}");

    // A value flag owns the next token, so a `--json` used as a value never switches the
    // error format even when a later token fails the parse.
    let (code, _, err) = run(
        &[
            "tasks", "cancel", "task_01", "--reason", "--json", "--bogus",
        ],
        Some("http://127.0.0.1:1"),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.starts_with("error: "), "{err}");
}

#[tokio::test]
async fn route_identifiers_are_validated_with_the_right_kind_of_error() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    // A Task ID that is not one path segment is a runtime argument error, not a bad URL.
    let (code, _, err) = ok_err(&["tasks", "show", "a/b"], &url).await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("invalid argument"), "{err}");
    assert!(!err.contains("Hub URL"), "{err}");

    // Non-canonical Worker IDs fail as a usage error before any network call.
    let (code, _, err) = ok_err(&["workers", "show", "foo"], &url).await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("wkr_"), "{err}");
    assert!(err.contains("Crockford Base32"), "{err}");

    assert!(hub.all().is_empty(), "validation never reaches the Hub");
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

/// Every option in `myrlet --help` must also appear in the documented synopsis for that
/// command, and every documented option must appear in `--help`. Command-name agreement
/// alone would miss a flag that is documented but unsupported, or supported but hidden.
#[tokio::test]
async fn help_and_cli_reference_agree_on_options() {
    let (help, _) = ok(&["--help"], "http://127.0.0.1:1").await;
    let help_commands = help_command_options(&help);
    let reference = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../skills/myrlet/references/cli.md"),
    )
    .unwrap();
    let documented = reference_command_options(&reference);

    let mut problems = Vec::new();
    for (command, help_options) in &help_commands {
        let Some(reference_options) = documented.get(command) else {
            problems.push(format!("`{command}` is in --help but not in cli.md"));
            continue;
        };
        for option in help_options.all.difference(&reference_options.all) {
            problems.push(format!(
                "`{command}` option {option} is in --help but missing from cli.md"
            ));
        }
        for option in reference_options.all.difference(&help_options.all) {
            problems.push(format!(
                "`{command}` option {option} is in cli.md but missing from --help"
            ));
        }
        for option in help_options
            .required
            .difference(&reference_options.required)
        {
            problems.push(format!(
                "`{command}` option {option} is required in --help but optional in cli.md"
            ));
        }
        for option in reference_options
            .required
            .difference(&help_options.required)
        {
            problems.push(format!(
                "`{command}` option {option} is required in cli.md but optional in --help"
            ));
        }
    }
    for command in documented.keys() {
        if !help_commands.contains_key(command) {
            problems.push(format!("`{command}` is in cli.md but not in --help"));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// Option names and requiredness for one command.
#[derive(Default)]
struct CommandOptions {
    all: BTreeSet<String>,
    required: BTreeSet<String>,
}

impl CommandOptions {
    fn extend(&mut self, text: &str) {
        self.all.extend(option_names(text));
        self.required.extend(required_option_names(text));
    }
}

/// The `<group> <command>` prefix of each entry in the `--help` usage block.
///
/// Entries are indented by exactly two spaces; option continuation lines are indented
/// further but stay left of the description column. Description prose starts at column
/// 40 and is ignored so its wording cannot masquerade as an option.
fn help_command_options(help: &str) -> BTreeMap<String, CommandOptions> {
    let mut commands = BTreeMap::new();
    let mut current: Option<String> = None;
    for line in help.lines() {
        let indent = line.len() - line.trim_start_matches(' ').len();
        let trimmed = line.trim_start();
        if indent == 0 {
            current = None;
            continue;
        }
        if indent == 2 {
            if trimmed.starts_with("MYRLET_") {
                current = None;
                continue;
            }
            // The usage portion ends before the description column.
            let usage = trimmed.split("  ").next().unwrap_or(trimmed);
            let Some(command) = command_pair(usage) else {
                current = None;
                continue;
            };
            commands
                .entry(command.clone())
                .or_insert_with(CommandOptions::default)
                .extend(usage);
            current = Some(command);
        } else if let Some(command) = &current {
            if indent < 40 {
                commands
                    .entry(command.clone())
                    .or_insert_with(CommandOptions::default)
                    .extend(trimmed);
            }
        }
    }
    commands
}

/// The `<group> <command>` prefix and options for each documented command row.
///
/// A row's Command cell may contain two alternatives separated by ` / `; both are
/// documented commands, and escaped pipes inside a value list are not cell separators.
fn reference_command_options(reference: &str) -> BTreeMap<String, CommandOptions> {
    let mut commands = BTreeMap::new();
    for row in reference
        .lines()
        .filter(|line| line.starts_with("| `myrlet "))
    {
        let cells = unescaped_table_cells(row);
        let Some(cell) = cells.get(1) else {
            continue;
        };
        let cell = cell.trim().replace('`', "");
        for alternative in cell.split(" / ") {
            let alternative = alternative.trim();
            let alternative = alternative.strip_prefix("myrlet ").unwrap_or(alternative);
            let Some(command) = command_pair(alternative) else {
                continue;
            };
            commands
                .entry(command)
                .or_insert_with(CommandOptions::default)
                .extend(alternative);
        }
    }
    for options in commands.values_mut() {
        options.all.remove("--json");
        options.required.remove("--json");
    }
    commands
}

/// Split a Markdown table row on pipes that are not escaped as `\|`.
fn unescaped_table_cells(row: &str) -> Vec<&str> {
    let bytes = row.as_bytes();
    let mut cells = Vec::new();
    let mut start = 0;
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'|' && (index == 0 || bytes[index - 1] != b'\\') {
            cells.push(&row[start..index]);
            start = index + 1;
        }
    }
    cells.push(&row[start..]);
    cells
}

/// Extract every `--flag` token from a usage or option fragment.
fn option_names(text: &str) -> BTreeSet<String> {
    let mut options = BTreeSet::new();
    for_each_flag(text, |name, _| {
        options.insert(name.to_string());
    });
    options
}

/// Extract the `--flag` tokens that are not wrapped in `[...]`, so a flag documented as
/// required in one source and optional in the other is reported.
fn required_option_names(text: &str) -> BTreeSet<String> {
    let mut required = BTreeSet::new();
    for_each_flag(text, |name, optional| {
        if !optional {
            required.insert(name.to_string());
        }
    });
    required
}

/// Scan `--flag` tokens and classify each as optional when the nearest non-space
/// character before it is `[`.
fn for_each_flag(text: &str, mut visit: impl FnMut(&str, bool)) {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index + 2 <= bytes.len() {
        if bytes[index] == b'-' && bytes[index + 1] == b'-' {
            let start = index;
            let mut end = index + 2;
            while end < bytes.len()
                && (bytes[end].is_ascii_lowercase()
                    || bytes[end].is_ascii_digit()
                    || bytes[end] == b'-')
            {
                end += 1;
            }
            let name = text[start..end].trim_end_matches('-');
            if name.len() > 2 {
                let mut before = start;
                while before > 0 && bytes[before - 1].is_ascii_whitespace() {
                    before -= 1;
                }
                visit(name, before > 0 && bytes[before - 1] == b'[');
            }
            index = end.max(index + 2);
        } else {
            index += 1;
        }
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
