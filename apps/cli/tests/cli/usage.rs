//! Global flags, flat-command grammar, help coverage, and usage errors.
//!
//! clap renders help and syntax errors; assertions match only the stable parts (quoted
//! names, exit codes, JSON shape), never clap's exact wording or layout.

use std::collections::{BTreeMap, BTreeSet};

use crate::support::*;

/// Every one-word command documented by the CLI reference.
const COMMANDS: &[&str] = &[
    "mcp",
    "version",
    "doctor",
    "completions",
    "list",
    "show",
    "download",
    "backup",
    "prune",
    "restore",
    "export",
    "create",
    "update",
    "delete",
    "submit",
    "import",
    "check",
    "pair",
    "trigger",
    "cancel",
    "retry",
    "take",
    "tree",
    "activity",
    "rounds",
    "eligibility",
    "append",
    "answer",
    "chat",
    "owner",
    "pause",
    "close",
    "watch",
    "brief",
    "stats",
    "context",
    "progress",
    "result",
    "attach",
    "detach",
    "link",
    "unlink",
    "done",
    "claim",
    "finish",
    "fail",
    "settle",
    "login",
    "logout",
    "whoami",
    "enroll",
    "approve",
    "rotate",
    "revoke",
    "webhook",
];

#[tokio::test]
async fn version_flags_and_subcommand_report_the_same_build_identity() {
    let version = env!("CARGO_PKG_VERSION");
    let revision = option_env!("MYRLET_GIT_REVISION");
    let expected_human = revision.map_or_else(
        || format!("myrlet {version}\n"),
        |revision| format!("myrlet {version} (revision {revision})\n"),
    );

    for args in [&["--version"][..], &["-V"], &["version"]] {
        let (code, out, err) = run(args, None, None).await;
        assert_eq!(code, ExitCode::SUCCESS, "{args:?}: {err}");
        assert_eq!(out, expected_human, "{args:?}");
        assert!(err.is_empty(), "{args:?}: {err}");
    }

    let mut expected_json = json!({ "version": version });
    if let Some(revision) = revision {
        expected_json["revision"] = json!(revision);
    }
    for args in [
        &["version", "--json"][..],
        &["--json", "version"],
        &["--json", "--version"],
    ] {
        let (code, out, err) = run(args, None, None).await;
        assert_eq!(code, ExitCode::SUCCESS, "{args:?}: {err}");
        let value: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value, expected_json, "{args:?}");
        assert!(err.is_empty(), "{args:?}: {err}");
    }
}

#[tokio::test]
async fn json_flag_anywhere_and_usage_errors() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (before, _) = ok(&["--json", "list", "tasks"], &url).await;
    let before: Value = serde_json::from_str(&before).unwrap();
    assert_eq!(before["totalTasks"], 1);
    assert!(before.get("eventCursor").is_none());
    let (after, _) = ok(&["list", "tasks", "--json"], &url).await;
    let after: Value = serde_json::from_str(&after).unwrap();
    assert_eq!(after["tasks"][0]["id"], "R1DX502S605EFK24");
    // The global flag is also accepted between the command and its target.
    let (middle, _) = ok(&["list", "--json", "tasks"], &url).await;
    let middle: Value = serde_json::from_str(&middle).unwrap();
    assert_eq!(middle["tasks"][0]["id"], "R1DX502S605EFK24");

    // Execution-local commands need only `MYRLET_HOME`.
    let (code, _, err) = run(&["done", "R1DX502S605EFK24"], Some(url.as_str()), None).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("MYRLET_HOME"), "{err}");

    let (code, help, _) = run(&["--help"], None, None).await;
    assert_eq!(code, ExitCode::SUCCESS);
    for example in [
        "myrlet list tasks --status idle",
        "myrlet show prompt:hub",
        "myrlet update prompt:space:myrlet --file prompts/spaces/myrlet.md",
        "myrlet context <task-id>",
        "myrlet attach <task-id> report.pdf",
        "myrlet done <task-id>",
    ] {
        assert!(help.contains(example), "HELP omits {example:?}: {help}");
    }
    assert_eq!(help.matches("Onboarding:").count(), 1, "{help}");
    assert!(
        help.lines()
            .last()
            .is_some_and(|line| line.starts_with("Onboarding:") && line.contains("prompt:hub")),
        "{help}"
    );
    for args in [&["--json", "--help"][..], &["--help", "--json"]] {
        let (code, help, _) = run(args, None, None).await;
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(!help.contains("Onboarding:"), "{args:?}: {help}");
    }
}

/// No nested, grouped, or hyphenated command name is accepted.
#[tokio::test]
async fn nested_and_hyphenated_commands_are_usage_errors() {
    for args in [
        vec!["tasks", "list"],
        vec!["workers", "revoke", "0000000000000000"],
        vec!["spaces", "list"],
        vec!["prompts", "list"],
        vec!["skills", "list"],
        vec!["bindings", "show", "hub"],
        vec!["capabilities", "list"],
        vec!["policy", "show"],
        vec!["events", "watch"],
        vec!["auth", "login"],
        vec!["deliverable", "artifact", "add", "R1DX502S605EFK24", "x"],
        vec!["context", "show", "R1DX502S605EFK24"],
        vec!["context", "prompts", "read", "R1DX502S605EFK24"],
        vec!["progress", "sync", "R1DX502S605EFK24"],
        vec!["result", "check", "R1DX502S605EFK24"],
        vec!["set-prompt"],
    ] {
        let (code, out, err) = run(&args, None, Some("admin-token")).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
        assert!(out.is_empty(), "{args:?}: {out}");
    }
}

#[tokio::test]
async fn unknown_commands_and_flags_suggest_the_closest_name() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (code, _, err) = ok_err(&["lst", "tasks"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("'lst'"), "{err}");
    assert!(err.contains("'list'"), "{err}");

    let (code, _, err) = ok_err(&["list", "tasks", "--stat", "queued"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("'--stat'"), "{err}");
    assert!(err.contains("'--status'"), "{err}");

    // `--local` on a command that is not Hub-local Root is a usage error.
    for args in [
        vec!["list", "tasks", "--local"],
        vec!["show", "R1DX502S605EFK24", "--local"],
        vec!["submit", "--title", "T", "--prompt", "P", "--local"],
    ] {
        let (code, _, err) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
        assert!(err.contains("--local"), "{args:?}: {err}");
    }

    assert!(hub.all().is_empty(), "usage errors never reach the Hub");
}

/// Typed locators are validated, and a command that cannot act on a locator kind says so.
#[tokio::test]
async fn locator_and_command_target_errors_are_usage_errors() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    for (args, needle) in [
        (vec!["show", "worker:foo"], "Crockford Base32"),
        (vec!["show", "space:"], "Space ID"),
        (vec!["show", "prompt:space"], "Prompt ID"),
        (vec!["show", "prompt:worker"], "Prompt ID"),
        (vec!["show", "prompt:Review"], "Prompt ID"),
        (vec!["show", "prompt:-review"], "Prompt ID"),
        (vec!["show", "prompt:review:extra"], "Prompt ID"),
        (vec!["show", "prompt:space:"], "Prompt ID"),
        (vec!["show", "prompt:worker:foo"], "Prompt ID"),
        (vec!["create", "prompt:hub"], "update prompt:<id>"),
        (vec!["delete", "R1DX502S605EFK24"], "does not accept"),
        (vec!["approve", "R1DX502S605EFK24"], "does not accept"),
        (vec!["show", "capability:docker"], "does not accept"),
        (vec!["update", "capability:docker"], "does not accept"),
        (vec!["pause", "worker:0000000000000000"], "bare <task-id>"),
        (vec!["create", "webtoken"], "requires --local"),
        (vec!["create", "password"], "requires --local"),
        (vec!["rotate", "password"], "requires --local"),
        (
            vec![
                "create",
                "password",
                "--local",
                "--password",
                "leaked-on-argv",
            ],
            "'--password'",
        ),
        (vec!["revoke", "--all"], "requires --local"),
        (
            vec!["create", "space:ops", "--name", "Ops", "--title", "T"],
            "--title does not apply",
        ),
        (
            vec!["update", "space:ops", "--name", "Ops", "--file", "x.md"],
            "--file does not apply",
        ),
        (
            vec!["update", "R1DX502S605EFK24", "--auto-approve", "true"],
            "--auto-approve does not apply",
        ),
        (
            vec!["update", "worker:0000000000000000", "--title", "T"],
            "--title does not apply",
        ),
    ] {
        let (code, _, err) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
        assert!(err.contains(needle), "{args:?}: {err}");
        assert!(!err.contains("leaked-on-argv"), "{args:?}: {err}");
    }
    assert!(hub.all().is_empty(), "usage errors never reach the Hub");
}

#[tokio::test]
async fn route_identifiers_are_validated_with_the_right_kind_of_error() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    // Bare Task IDs and command words are canonical IDs validated at parse time.
    for args in [
        vec!["show", "a/b"],
        vec!["show", "task"],
        vec!["show", "schedule"],
        vec!["show", "message"],
        vec!["show", "7k3m9x2r5t8n4q6p"],
        vec!["show", "worker:foo"],
    ] {
        let (code, _, err) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
        assert!(err.contains("Crockford Base32"), "{args:?}: {err}");
    }

    assert!(hub.all().is_empty(), "validation never reaches the Hub");
}

#[tokio::test]
async fn typed_id_fields_are_validated_at_parse_time() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    for args in [
        vec!["list", "tasks", "--parent-task-id", "bad"],
        vec!["list", "tasks", "--space", "bad space"],
        vec!["list", "tasks", "--claimed-worker-id", "bad"],
        vec!["list", "tasks", "--owner-worker-id", "bad"],
        vec![
            "submit",
            "--title",
            "T",
            "--prompt",
            "P",
            "--parent-task-id",
            "bad",
        ],
        vec![
            "submit",
            "--title",
            "T",
            "--prompt",
            "P",
            "--source-task-id",
            "bad",
        ],
        vec![
            "submit",
            "--title",
            "T",
            "--prompt",
            "P",
            "--depends-on",
            "bad",
        ],
        vec![
            "submit",
            "--title",
            "T",
            "--prompt",
            "P",
            "--depends-on-idle",
            "bad",
        ],
        vec![
            "submit",
            "--title",
            "T",
            "--prompt",
            "P",
            "--space",
            "bad space",
        ],
        vec!["update", "R1DX502S605EFK24", "--space", "bad space"],
        vec!["update", "R1DX502S605EFK24", "--depends-on", "bad"],
        vec![
            "update",
            "space:ops",
            "--grant-worker",
            "bad",
            "--access",
            "read",
        ],
        vec!["update", "space:ops", "--revoke-worker", "bad"],
        vec!["create", "message", "--task-id", "bad", "--message", "hi"],
        vec!["create", "task", "--title", "T", "--space", "bad space"],
        vec!["enroll", "--suggested-worker-id", "bad"],
        vec![
            "pair",
            "--hub-url",
            "http://127.0.0.1:1",
            "--worker-id",
            "bad",
        ],
    ] {
        let (code, _, err) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
    }
    assert!(
        hub.all().is_empty(),
        "typed ID validation never reaches the Hub"
    );
}

#[tokio::test]
async fn repeated_single_value_flags_are_usage_errors() {
    for args in [
        vec!["list", "tasks", "--limit", "1", "--limit", "2"],
        vec![
            "submit", "--title", "one", "--title", "two", "--prompt", "P",
        ],
    ] {
        let (code, _, err) = run(&args, Some("http://127.0.0.1:1"), Some("admin-token")).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
        assert!(
            err.contains("cannot be used multiple times"),
            "{args:?}: {err}"
        );
    }
}

/// Global flags are recognized only where a flag name is expected, so a value that looks
/// global stays a value.
#[tokio::test]
async fn global_flags_parse_only_in_flag_position() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (out, _) = ok(&["cancel", "R1DX502S605EFK24", "--reason", "--help"], &url).await;
    assert!(out.starts_with("Task: R1DX502S605EFK24"), "{out}");
    assert!(!out.contains("Usage:"), "{out}");
    assert_eq!(hub.all().pop().unwrap().body["reason"], "--help");

    let (out, _) = ok(&["cancel", "R1DX502S605EFK24", "--reason", "--json"], &url).await;
    assert!(out.starts_with("Task: R1DX502S605EFK24"), "{out}");
    assert!(serde_json::from_str::<Value>(&out).is_err(), "{out}");
    assert_eq!(hub.all().pop().unwrap().body["reason"], "--json");

    // Help in any flag position prints a reference, even without a target. A bare
    // `--help` prints the command list; a known command prints its own usage.
    for args in [vec!["--help"], vec!["-h"]] {
        let (out, _) = ok(&args, &url).await;
        assert!(out.contains("Usage:"), "{args:?}: {out}");
    }
    for (args, needle) in [
        (vec!["show", "--help"], "myrlet show"),
        (vec!["list", "tasks", "--help"], "myrlet list tasks"),
        (vec!["chat", "post", "--help"], "idle Task"),
        (vec!["chat", "post", "--help"], "omit mentions"),
        (vec!["show", "R1DX502S605EFK24", "--help"], "myrlet show"),
    ] {
        let (out, _) = ok(&args, &url).await;
        assert!(out.contains(needle), "{args:?}: {out}");
    }
}

#[tokio::test]
async fn json_usage_errors_are_single_json_objects() {
    let (code, _, err) = run(&["--json", "bogus"], None, None).await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    let error: Value = serde_json::from_str(err.trim()).expect("stderr is valid JSON");
    assert_eq!(error["error"]["code"], "UsageError");
    assert_eq!(error["error"]["exitCode"], 2);
    assert!(error["error"]["message"]
        .as_str()
        .unwrap()
        .contains("'bogus'"));

    // A domain rule failure after a successful parse keeps the JSON format too.
    let (code, _, err) = run(&["create", "webtoken", "--json"], None, None).await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    let error: Value = serde_json::from_str(err.trim()).expect("stderr is valid JSON");
    assert_eq!(error["error"]["code"], "UsageError");

    // Without `--json` a usage error is one human line block, never a JSON object.
    let (code, _, err) = run(&["bogus"], None, None).await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.starts_with("error: "), "{err}");
    assert!(serde_json::from_str::<Value>(err.trim()).is_err(), "{err}");
}

/// `--help` lists every one-word command exactly once, and the list matches the reference.
#[tokio::test]
async fn help_lists_every_command_exactly_once() {
    let (help, _) = ok(&["--help"], "http://127.0.0.1:1").await;
    let counts = help_command_counts(&help);

    for command in COMMANDS {
        assert_eq!(
            counts.get(*command).copied(),
            Some(1),
            "`{command}` must appear exactly once in --help\n{help}"
        );
    }
    assert_eq!(
        counts.len(),
        COMMANDS.len(),
        "unexpected command entries in --help: {counts:?}"
    );

    let reference = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../skills/myrlet/references/cli.md"),
    )
    .unwrap();
    let documented = reference_commands(&reference);
    let mut expected: Vec<String> = COMMANDS.iter().map(|command| command.to_string()).collect();
    expected.sort();
    assert_eq!(
        documented, expected,
        "cli.md and --help disagree on the command set"
    );
}

/// Every flag documented for a command form appears in that form's own `--help`.
#[tokio::test]
async fn per_command_help_lists_every_documented_flag() {
    let reference = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../skills/myrlet/references/cli.md"),
    )
    .unwrap();
    let documented = documented_flags(&reference);
    let commands: BTreeSet<&str> = documented.keys().map(|path| path[0].as_str()).collect();
    assert_eq!(
        commands,
        COMMANDS.iter().copied().collect::<BTreeSet<_>>(),
        "cli.md documents a different command set"
    );

    for (path, flags) in &documented {
        let mut args: Vec<&str> = path.iter().map(String::as_str).collect();
        args.push("--help");
        let (code, out, err) = run(&args, None, None).await;
        assert_eq!(code, ExitCode::SUCCESS, "`{args:?}`: {err}");
        assert!(
            out.contains(&format!("myrlet {}", path[0])),
            "`{args:?}` omits its usage line: {out}"
        );
        assert!(
            out.contains("Credential:"),
            "`{args:?}` omits its credential: {out}"
        );
        for flag in flags {
            assert!(out.contains(flag), "`{args:?}` omits {flag}: {out}");
        }
    }
}

/// `-h` after a known command prints that command's usage; an unknown command with
/// `--help` is still a usage error.
#[tokio::test]
async fn short_help_and_unknown_command_help() {
    let (code, out, err) = run(&["submit", "-h"], None, None).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(out.contains("--timeout-seconds"), "{out}");

    let (code, out, err) = run(&["bogus", "--help"], None, None).await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(out.is_empty(), "{out}");
}

/// Every flag documented in a `| \`myrlet …\`` table row, grouped by the leading literal
/// words of the form (`list tasks`, `import worker`, `show`, …).
fn documented_flags(reference: &str) -> BTreeMap<Vec<String>, BTreeSet<String>> {
    let mut commands: BTreeMap<Vec<String>, BTreeSet<String>> = BTreeMap::new();
    for row in reference
        .lines()
        .filter(|line| line.starts_with("| `myrlet "))
    {
        let cells = unescaped_table_cells(row);
        let Some(cell) = cells.get(1) else {
            continue;
        };
        let cell = cell.replace('`', "");
        let Some(rest) = cell.trim().strip_prefix("myrlet ") else {
            continue;
        };
        let path: Vec<String> = rest
            .split_whitespace()
            .take_while(|word| {
                word.bytes()
                    .next()
                    .is_some_and(|byte| byte.is_ascii_lowercase())
                    && word
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte == b'-')
            })
            .map(str::to_string)
            .collect();
        if path.is_empty() {
            continue;
        }
        commands.entry(path).or_default().extend(flags_in(&cell));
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

/// Every `--flag` token in a usage fragment.
fn flags_in(text: &str) -> BTreeSet<String> {
    let bytes = text.as_bytes();
    let mut flags = BTreeSet::new();
    let mut index = 0;
    while index + 2 <= bytes.len() {
        if bytes[index] == b'-' && bytes[index + 1] == b'-' {
            let mut end = index + 2;
            while end < bytes.len()
                && (bytes[end].is_ascii_lowercase()
                    || bytes[end].is_ascii_digit()
                    || bytes[end] == b'-')
            {
                end += 1;
            }
            let flag = text[index..end].trim_end_matches('-');
            if flag.len() > 2 {
                flags.insert(flag.to_string());
            }
            index = end.max(index + 2);
        } else {
            index += 1;
        }
    }
    flags
}

/// Count command-definition lines: exactly two leading spaces followed by a known command.
fn help_command_counts(help: &str) -> BTreeMap<&str, usize> {
    let mut counts = BTreeMap::new();
    for line in help.lines() {
        if !line.starts_with("  ") || line.starts_with("   ") {
            continue;
        }
        let Some(first) = line.split_whitespace().next() else {
            continue;
        };
        if let Some(command) = COMMANDS.iter().copied().find(|command| *command == first) {
            *counts.entry(command).or_insert(0) += 1;
        }
    }
    counts
}

/// Every one-word command named by a `| \`myrlet …\`` table row in the CLI reference.
fn reference_commands(reference: &str) -> Vec<String> {
    let mut commands = Vec::new();
    for row in reference
        .lines()
        .filter(|line| line.starts_with("| `myrlet "))
    {
        let cell = row.split('|').nth(1).unwrap_or_default().replace('`', "");
        let Some(word) = cell
            .trim()
            .strip_prefix("myrlet ")
            .and_then(|rest| rest.split_whitespace().next().map(str::to_string))
        else {
            continue;
        };
        if COMMANDS.contains(&word.as_str()) && !commands.contains(&word) {
            commands.push(word);
        }
    }
    commands.sort();
    commands
}
