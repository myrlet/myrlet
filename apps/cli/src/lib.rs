//! Myrlet CLI library: argument parsing, command execution, and exit codes.

use std::{io::Write, process::ExitCode};

pub mod args;
pub mod commands;
pub mod output;
/// A CLI failure, mapped to a stable process exit code.
#[derive(Debug)]
pub enum CliError {
    Usage(String),
    Runtime(String),
}

impl CliError {
    pub fn exit_code(&self) -> u8 {
        match self {
            CliError::Usage(_) => 2,
            CliError::Runtime(_) => 1,
        }
    }
}
const HELP: &str = "\
myrlet - Myrlet Hub CLI

USAGE: myrlet [--json] <group> <command> [options]

Credentials:
  MYRLET_ADMIN_TOKEN           Explicit Admin override; sent only to the configured Hub.
  MYRLET_HOME/credentials.json Stored per-device Admin credential; bound to the Hub's
                               hubId and origin (looked up before the Worker file).
  MYRLET_HOME/worker/credentials.json
                               The Worker's own credential (worker or owner tier), used only
                               when the Admin file is absent or unreadable.

Admin onboarding:
  auth login                   Device Authorization; approve the request elsewhere
  auth status                  Show the credential that would be used
  auth logout                  Clear the local Admin credential (no server-side revoke)
  auth devices list            Pending Device Authorization requests
  auth devices approve <id>    Approve a pending request (Admin)
  auth devices deny <id>       Deny a pending request (Admin)
  auth devices revoke <id>     Revoke another Admin CLI credential (Admin)
  auth web-token rotate        Rotate the shared Web Admin Token (Admin CLI only)

Hub-local Root (never HTTP; run on the Hub host as the OS administrator):
  auth local devices list      Pending Device Authorization requests
  auth local devices approve <request-id>
  auth local devices deny <request-id>
  auth local devices revoke <credential-id>
  auth local devices revoke-all
                               Revoke every remote Admin credential and clear the Web token
  auth local web-token create  Create the initial Web Admin Token
  auth local web-token rotate  Replace the Web Admin Token
                               Run these on the Hub host as the OS administrator, for example
                               sudo env MYRLET_HOME=/var/lib/myrlet myrlet auth local ...

Hub reads (Owner or Admin; Worker only for its own Task and direct related Tasks):
  tasks list [--limit <n>] [--status <s>] [--parent-task-id <id>] [--workspace <id>]
             [--claimed-worker-id <wkr_…>] [--owner-worker-id <wkr_…>] [--cursor <c>]
                                           Filtered, keyset-paginated Task summaries
  tasks show <id>                          One Task with its claim, Result, run record, and Summary
  tasks tree <id> [--direction ancestors|descendants] [--max-depth <n>] [--limit <n>]
  tasks eligibility <id>                   Why a queued Task is or is not claimable right now
  tasks activity <id> [--after <seq>] [--limit <n>]
  workers list                             Enrolled Workers, approval, inventory, and roles
  workers show <id>                        One Worker with inventory, unknownCapabilities, and claimable Tasks
  capabilities list                        The Hub's Admin-managed capability list
  workspaces list                          The Workspace catalog (Owner or Admin)
  workspaces show <id>                     One Workspace
  stats                                    Hub operations overview: Workers, Task counts, queue backlog
  events watch [--cursor <seq>] [--limit <n>]

Task coordination (Owner or Admin):
  tasks submit --file <def.json> | --title <t> --prompt <p> [--idempotency-key <k>]
               [--parent-task-id <id>] [--source-task-id <id>] [--workspace <id>]
               [--depends-on <id>]... [--tag <tag>]... [--input <json>]
               [--expected-output <json>] [--ref <string>]... [--capability <name>]...
               [--preferred-worker-id <wkr_…>] [--preferred-role <role>]
               [--preferred-executor-kind claude|codex|pi|process]
               [--preferred-model <model>] [--timeout-seconds <n>]
  tasks retry <id> [--idempotency-key <k>]
               Resubmit <id>'s definition as a new Task linked by sourceTaskId
  tasks import --file <bundle.json> [--idempotency-key <k>]
  tasks update <id> [options]             Edit an unclaimed Task; omitted fields stay unchanged
      Content:  [--title <t>] [--prompt <p>] [--workspace <id>] [--depends-on <id>]...
                [--file <update.json>]
      Routing:  [--capability <name>]...       Replace requiredCapabilities
                [--clear-capabilities]          Clear requiredCapabilities
                [--preferred-worker-id <wkr_…>] Set preferred Worker
                [--clear-preferred-worker]      Clear preferred Worker
                [--preferred-role <role>]       Set preferred role
                [--clear-preferred-role]        Clear preferred role
                [--preferred-executor-kind claude|codex|pi|process]
                [--clear-preferred-executor-kind]
                                           At least one option is required; a value flag and
                                           its --clear-… flag cannot be combined
      [--idempotency-key <k>]
  tasks cancel <id> [--reason <text>] [--idempotency-key <k>]
  tasks finish <id> [--idempotency-key <k>]   Coordination-only Task that was never claimed
  tasks take <id> [--idempotency-key <k>]     Take ownership of a Task

Admin (Worker and system administration):
  workers enroll [--ttl-seconds <n>] [--suggested-worker-id <wkr_…>]
                                           Issue a one-time pairing code
  workers rotate <id>                      Rotate a Worker credential
  workers revoke <id>                      Revoke a Worker credential
  workers approve <id>                     Admit a pending Worker to scheduling
  workers update <id> [--permission-tier worker|owner] [--name <n>] [--role <r>]...
                                           Set any present Worker attribute
  capabilities add <name> --description <text>
  capabilities remove <name>               Remove a capability name
  workspaces add <id> --name <name>         Create a Workspace (Admin)
  workspaces update <id> --name <name>      Rename a Workspace (Admin)
  workspaces remove <id>                   Delete an unreferenced Workspace (Admin)
  prompts list                             The Hub-managed prompt catalog
  prompts read <name>                      One current prompt
  prompts put <name> --file <path>         Publish/replace one prompt (Admin)
  skills list                              The Hub-managed skill catalog
  skills read <name>                       One current skill directory with every file
  skills put <name> <directory>            Publish/replace one skill directory (Admin)
  bindings show <scope>                    Read one scope binding (Owner/Admin)
  bindings set <scope> [--prompt <name>]... [--skill <name>]...
                                           Replace both binding lists (Admin);
                                           scope is hub, workspace:<id>, or worker:<id>
  policy show                              Read the Worker approval policy
  policy set --auto-approve <bool>         Enable/disable automatic Worker approval

Execution-local (no Hub credential; uses the local Worker control socket):
  context show <task-id>                 Read the bounded claim-captured context index
  context prompts read <task-id> [name] [--cursor <c>]
                                         Read effective prompt texts in order, or one prompt
  context skills read <task-id> <name> [path] [--cursor <c>]
                                         Read SKILL.md or one relative skill file
  progress sync <task-id>                The Harness rewrote its Progress file; request reconciliation
  done <task-id>                         Harness finished its work
  result check <task-id>                 Advisory Markdown feedback
  result sync <task-id>                  Request one Result reconciliation
  result status <task-id>                Compare local and Hub Result content
  deliverable artifact add <task-id> <path>
                                         Stage and register a local file as an Artifact
  deliverable artifact remove <task-id> <artifact-id>
                                         Remove one pending or confirmed Artifact
  deliverable link add <task-id> <url> [--title <title>]
                                         Register an external Link
  deliverable link remove <task-id> <link-id>
                                         Remove one Link

env: MYRLET_HUB_URL (default http://127.0.0.1:4140),
     MYRLET_ADMIN_TOKEN (optional Admin override; never grants Local Root),
     MYRLET_HUB_CA_FILE (optional additional PEM CA bundle),
     MYRLET_HOME (Admin/Worker credential and execution-local commands)
";

pub async fn run_with_io<W: Write, E: Write, F: Fn(&str) -> Option<String>>(
    args: &[String],
    env: F,
    stdout: &mut W,
    stderr: &mut E,
) -> ExitCode {
    let parsed = match args::parse_args(args) {
        Ok(parsed) => parsed,
        Err(failure) => return report(failure.error, failure.json, stderr),
    };
    let json = parsed.json;
    match dispatch(parsed, &env, stdout).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => report(error, json, stderr),
    }
}

/// Write one failure: a single JSON object under `--json`, the human line otherwise.
fn report<E: Write>(error: CliError, json: bool, stderr: &mut E) -> ExitCode {
    let exit_code = error.exit_code();
    let message = match &error {
        CliError::Usage(message) | CliError::Runtime(message) => message,
    };
    let message = output::sanitize_terminal(message);
    if json {
        let code = if exit_code == 2 {
            "UsageError"
        } else {
            "RuntimeError"
        };
        let payload = serde_json::json!({
            "error": {
                "code": code,
                "message": message,
                "exitCode": exit_code,
            }
        });
        let _ = serde_json::to_writer(&mut *stderr, &payload);
        let _ = writeln!(stderr);
    } else {
        let _ = writeln!(stderr, "error: {message}");
    }
    ExitCode::from(exit_code)
}

async fn dispatch<W: Write, F: Fn(&str) -> Option<String>>(
    parsed: args::ParsedCli,
    env: &F,
    stdout: &mut W,
) -> Result<(), CliError> {
    if matches!(&parsed.command, args::Command::Help) {
        return stdout
            .write_all(HELP.as_bytes())
            .map_err(|error| CliError::Runtime(error.to_string()));
    }
    let hub_url = env("MYRLET_HUB_URL")
        .filter(|url| !url.trim().is_empty())
        .unwrap_or_else(|| args::DEFAULT_HUB_URL.to_string());
    let hub_ca_file = env("MYRLET_HUB_CA_FILE").filter(|path| !path.trim().is_empty());
    let admin_token = env("MYRLET_ADMIN_TOKEN").filter(|token| !token.is_empty());
    let home = env("MYRLET_HOME").filter(|home| !home.trim().is_empty());
    let environment = commands::Env {
        hub_url: &hub_url,
        hub_ca_file: hub_ca_file.as_deref(),
        admin_token: admin_token.as_deref(),
        home: home.as_deref(),
    };
    commands::execute(&environment, parsed.command, parsed.json, stdout).await
}
