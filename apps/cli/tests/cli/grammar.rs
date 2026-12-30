//! Every flat command parses to the intended operation (table-driven).

use myrlet::args::{
    parse_args, AuthCommand, ChatCommand, Command, CreateCommand, DeleteCommand, ListCommand,
    ShowCommand, TasksCommand, UpdateCommand,
};
use protocol::LocalCommand;

fn parsed(argv: &[&str]) -> Command {
    let args: Vec<String> = argv.iter().map(|arg| arg.to_string()).collect();
    match parse_args(&args) {
        Ok(parsed) => parsed.command,
        Err(failure) => panic!("{argv:?} failed to parse: {:?}", failure.error),
    }
}

/// A stable label for the operation a command selects.
fn label(command: &Command) -> &'static str {
    match command {
        Command::Help(_) => "help",
        Command::Version => "version",
        Command::Doctor => "doctor",
        Command::Completions(_) => "completions",
        Command::Mcp => "mcp",
        Command::McpConfig { .. } => "mcp config",
        Command::CheckConfig => "check config",
        Command::Pair { .. } => "pair",
        Command::ImportWorker { .. } => "import worker",
        Command::List(ListCommand::Tasks { .. }) => "list tasks",
        Command::List(ListCommand::Messages { summary: false, .. }) => "list messages",
        Command::List(ListCommand::Messages { summary: true, .. }) => "list messages --summary",
        Command::Show(ShowCommand::Message { .. }) => "show message",
        Command::Create(CreateCommand::Message { .. }) => "create message",
        Command::Update(UpdateCommand::Message { .. }) => "update message",
        Command::Answer(_) => "answer",
        Command::Chat(ChatCommand::Post(_)) => "chat post",
        Command::Chat(ChatCommand::List(_)) => "chat list",
        Command::OwnerBrief { .. } => "owner brief",
        Command::WebhookTest { .. } => "webhook test",
        Command::List(ListCommand::Workers) => "list workers",
        Command::List(ListCommand::Spaces) => "list spaces",
        Command::List(ListCommand::Prompts) => "list prompts",
        Command::List(ListCommand::Roles) => "list roles",
        Command::List(ListCommand::Capabilities) => "list capabilities",
        Command::List(ListCommand::Credentials { local: false }) => "list credentials",
        Command::List(ListCommand::Credentials { local: true }) => "list credentials --local",
        Command::List(ListCommand::Schedules) => "list schedules",
        Command::List(ListCommand::WebhookDeliveries) => "list webhook-deliveries",
        Command::List(ListCommand::Webhooks) => "list webhooks",
        Command::List(ListCommand::EventSubscriptions) => "list event-subscriptions",
        Command::Show(ShowCommand::Schedule { .. }) => "show schedule",
        Command::Show(ShowCommand::Webhook { .. }) => "show webhook",
        Command::Create(CreateCommand::Schedule { .. }) => "create schedule",
        Command::Create(CreateCommand::Webhook { .. }) => "create webhook",
        Command::Update(UpdateCommand::Schedule { .. }) => "update schedule",
        Command::Update(UpdateCommand::Webhook { .. }) => "update webhook",
        Command::Delete(DeleteCommand::Schedule { .. }) => "delete schedule",
        Command::Delete(DeleteCommand::Webhook { .. }) => "delete webhook",
        Command::Delete(DeleteCommand::EventSubscription { .. }) => "delete event-subscription",
        Command::Show(ShowCommand::Task { .. }) => "show task",
        Command::Show(ShowCommand::Round { .. }) => "show round",
        Command::Show(ShowCommand::Worker { .. }) => "show worker",
        Command::Show(ShowCommand::Space { .. }) => "show space",
        Command::Show(ShowCommand::SpaceGrants { .. }) => "show space grants",
        Command::Show(ShowCommand::Prompt { .. }) => "show prompt",
        Command::Show(ShowCommand::Document { .. }) => "show document",
        Command::Show(ShowCommand::Role { .. }) => "show role",
        Command::Show(ShowCommand::Policy) => "show policy",
        Command::Show(ShowCommand::Settings) => "show settings",
        Command::Show(ShowCommand::WorkerConfig) => "show worker-config",
        Command::Download(_) => "download",
        Command::Backup { .. } => "backup",
        Command::Prune { dry_run: false, .. } => "prune",
        Command::Prune { dry_run: true, .. } => "prune --dry-run",
        Command::Restore { .. } => "restore",
        Command::Export(_) => "export",
        Command::Create(CreateCommand::Task { .. }) => "create task",
        Command::Create(CreateCommand::Role { .. }) => "create role",
        Command::Create(CreateCommand::Space { .. }) => "create space",
        Command::Create(CreateCommand::Capability { .. }) => "create capability",
        Command::Create(CreateCommand::WebToken) => "create webtoken",
        Command::Create(CreateCommand::Password) => "create password",
        Command::Create(CreateCommand::Credential { .. }) => "create credential",
        Command::Update(UpdateCommand::Task { .. }) => "update task",
        Command::Update(UpdateCommand::Role { .. }) => "update role",
        Command::Update(UpdateCommand::Worker { .. }) => "update worker",
        Command::Update(UpdateCommand::Space { .. }) => "update space",
        Command::Update(UpdateCommand::SpaceGrant { .. }) => "update space grant",
        Command::Update(UpdateCommand::SpaceRevoke { .. }) => "update space revoke",
        Command::Update(UpdateCommand::Prompt { .. }) => "update prompt",
        Command::Update(UpdateCommand::Document { .. }) => "update document",
        Command::Update(UpdateCommand::Policy { .. }) => "update policy",
        Command::Update(UpdateCommand::Settings { .. }) => "update settings",
        Command::Update(UpdateCommand::WorkerConfig(_)) => "update worker-config",
        Command::Delete(DeleteCommand::Space { .. }) => "delete space",
        Command::Delete(DeleteCommand::Prompt { .. }) => "delete prompt",
        Command::Delete(DeleteCommand::Role { .. }) => "delete role",
        Command::Delete(DeleteCommand::Capability { .. }) => "delete capability",
        Command::Tasks(TasksCommand::Submit { .. }) => "submit",
        Command::Tasks(TasksCommand::Import { .. }) => "import",
        Command::Tasks(TasksCommand::Trigger { .. }) => "trigger",
        Command::Tasks(TasksCommand::Retry { .. }) => "retry",
        Command::Tasks(TasksCommand::Cancel { .. }) => "cancel",
        Command::Tasks(TasksCommand::Take { .. }) => "take",
        Command::Tasks(TasksCommand::Tree { .. }) => "tree",
        Command::Tasks(TasksCommand::Activity { .. }) => "activity",
        Command::Tasks(TasksCommand::Rounds { .. }) => "rounds",
        Command::Tasks(TasksCommand::Eligibility { .. }) => "eligibility",
        Command::Tasks(TasksCommand::Append { request, .. })
        | Command::Tasks(TasksCommand::Pause { request, .. })
        | Command::Tasks(TasksCommand::Close { request, .. }) => request.operation().as_str(),
        Command::Watch { .. } => "watch",
        Command::Brief { .. } => "brief",
        Command::Stats { usage: false, .. } => "stats",
        Command::Stats { usage: true, .. } => "stats --usage",
        Command::Auth(AuthCommand::Login { .. }) => "login",
        Command::Auth(AuthCommand::Logout) => "logout",
        Command::Auth(AuthCommand::Whoami) => "whoami",
        Command::Auth(AuthCommand::Enroll { .. }) => "enroll",
        Command::Auth(AuthCommand::ApproveWorker { .. }) => "approve worker",
        Command::Auth(AuthCommand::RotateWorker { .. }) => "rotate worker",
        Command::Auth(AuthCommand::RotateWebToken { local: false }) => "rotate webtoken",
        Command::Auth(AuthCommand::RotateWebToken { local: true }) => "rotate webtoken --local",
        Command::Auth(AuthCommand::RotateWebPassword) => "rotate password --local",
        Command::Auth(AuthCommand::RevokeWorker { .. }) => "revoke worker",
        Command::Auth(AuthCommand::RevokeCredential { local: false, .. }) => "revoke credential",
        Command::Auth(AuthCommand::RevokeCredential { local: true, .. }) => {
            "revoke credential --local"
        }
        Command::Auth(AuthCommand::RevokeAll) => "revoke --all --local",
        Command::Local(LocalCommand::Context { .. }) => "context",
        Command::Local(LocalCommand::Progress { .. }) => "progress",
        Command::Local(LocalCommand::ResultSync { .. }) => "result",
        Command::Local(LocalCommand::ResultCheck { .. }) => "result --check",
        Command::Local(LocalCommand::ResultStatus { .. }) => "result --status",
        Command::Local(LocalCommand::Attach { .. }) => "attach",
        Command::Local(LocalCommand::Detach { .. }) => "detach",
        Command::Local(LocalCommand::Link { .. }) => "link",
        Command::Local(LocalCommand::Unlink { .. }) => "unlink",
        Command::Local(LocalCommand::Done { close: false, .. }) => "done",
        Command::Local(LocalCommand::Done { close: true, .. }) => "done --close",
        Command::Claim { .. } => "claim",
        Command::Finish { .. } => "finish",
        Command::Fail { .. } => "fail",
        Command::Settle { .. } => "settle",
    }
}

#[test]
fn every_command_parses_to_its_operation() {
    let cases: &[(&[&str], &str)] = &[
        (&["mcp"], "mcp"),
        (&["mcp", "config"], "mcp config"),
        (&["mcp", "config", "--client", "codex"], "mcp config"),
        (&["claim"], "claim"),
        (&["claim", "R1DX502S605EFK24"], "claim"),
        (&["finish", "R1DX502S605EFK24"], "finish"),
        (&["fail", "R1DX502S605EFK24"], "fail"),
        (&["settle", "R1DX502S605EFK24", "--idle"], "settle"),
        (&["version"], "version"),
        (&["doctor"], "doctor"),
        (&["completions", "bash"], "completions"),
        (&["completions", "zsh"], "completions"),
        (&["completions", "fish"], "completions"),
        (&["--version"], "version"),
        (&["-V"], "version"),
        (&["list", "tasks"], "list tasks"),
        (
            &[
                "chat",
                "post",
                "--space",
                "general",
                "--message",
                "hello @owner",
            ],
            "chat post",
        ),
        (
            &["chat", "list", "--space", "general", "--limit", "10"],
            "chat list",
        ),
        (&["owner", "brief"], "owner brief"),
        (&["--json", "owner", "brief"], "owner brief"),
        (&["list", "messages", "--limit", "10"], "list messages"),
        (
            &["list", "messages", "--summary", "--limit", "10"],
            "list messages --summary",
        ),
        (
            &[
                "create",
                "message",
                "--task-id",
                "R1DX502S605EFK24",
                "--message",
                "Which build?",
                "--intent",
                "decision",
                "--choice",
                "publish=Publish now",
            ],
            "create message",
        ),
        (
            &[
                "answer",
                "message:msg_0123456789abcdef0123456789abcdef",
                "--choice-id",
                "publish",
            ],
            "answer",
        ),
        (
            &[
                "answer",
                "message:msg_0123456789abcdef0123456789abcdef",
                "--text",
                "Send it to staging first",
            ],
            "answer",
        ),
        (
            &[
                "create",
                "message",
                "--task-id",
                "R1DX502S605EFK24",
                "--message",
                "FYI",
            ],
            "create message",
        ),
        (
            &["show", "message:msg_0123456789abcdef0123456789abcdef"],
            "show message",
        ),
        (
            &[
                "update",
                "message:msg_0123456789abcdef0123456789abcdef",
                "--read",
            ],
            "update message",
        ),
        (&["list", "workers"], "list workers"),
        (&["list", "spaces"], "list spaces"),
        (&["list", "prompts"], "list prompts"),
        (&["list", "capabilities"], "list capabilities"),
        (&["list", "credentials"], "list credentials"),
        (
            &["list", "credentials", "--local"],
            "list credentials --local",
        ),
        (&["list", "schedules"], "list schedules"),
        (&["list", "webhook-deliveries"], "list webhook-deliveries"),
        (&["list", "webhooks"], "list webhooks"),
        (&["list", "event-subscriptions"], "list event-subscriptions"),
        (&["webhook", "test", "ops-alerts"], "webhook test"),
        (&["show", "schedule:ABCDEFGHJKMNPQRS"], "show schedule"),
        (&["show", "webhook:ops-alerts"], "show webhook"),
        (
            &[
                "create",
                "webhook:ops-alerts",
                "--url",
                "https://hooks.example.test/ops",
                "--event",
                "task.failed",
                "--event",
                "task.finished",
                "--space",
                "general",
                "--task-id",
                "R1DX502S605EFK24",
                "--worker-id",
                "0000000000000000",
                "--disabled",
                "--secret-stdin",
            ],
            "create webhook",
        ),
        (
            &[
                "update",
                "webhook:ops-alerts",
                "--url",
                "https://hooks.example.test/v2",
                "--event",
                "task.failed",
                "--clear-bearer-token",
                "--enabled",
            ],
            "update webhook",
        ),
        (&["delete", "webhook:ops-alerts"], "delete webhook"),
        (
            &[
                "delete",
                "event-subscription:sub_0123456789abcdef0123456789abcdef",
            ],
            "delete event-subscription",
        ),
        (&["delete", "schedule:ABCDEFGHJKMNPQRS"], "delete schedule"),
        (&["show", "R1DX502S605EFK24"], "show task"),
        (&["show", "worker:0000000000000000"], "show worker"),
        (&["show", "space:myrlet"], "show space"),
        (&["show", "space:myrlet", "--grants"], "show space grants"),
        (&["show", "prompt:hub"], "show prompt"),
        (&["show", "prompt:space:myrlet"], "show prompt"),
        (&["show", "prompt:review"], "show prompt"),
        (&["show", "doc:hub:memory"], "show document"),
        (&["show", "doc:space:myrlet:board"], "show document"),
        (
            &["show", "doc:space:myrlet:memory", "--revisions"],
            "show document",
        ),
        (
            &["show", "doc:hub:memory", "--revision", "2"],
            "show document",
        ),
        (&["show", "policy"], "show policy"),
        (&["show", "settings"], "show settings"),
        (&["show", "worker-config"], "show worker-config"),
        (
            &["update", "worker-config", "--slots", "2"],
            "update worker-config",
        ),
        (
            &[
                "download",
                "R1DX502S605EFK24",
                "art_1",
                "--output",
                "report.bin",
            ],
            "download",
        ),
        (
            &[
                "download",
                "R1DX502S605EFK24",
                "--archive",
                "--output",
                "stdout.log",
            ],
            "download",
        ),
        (
            &["create", "space:ops", "--name", "Operations"],
            "create space",
        ),
        (
            &["create", "capability:docker", "--description", "containers"],
            "create capability",
        ),
        (&["create", "webtoken", "--local"], "create webtoken"),
        (&["create", "password", "--local"], "create password"),
        (&["create", "task", "--title", "Center it"], "create task"),
        (
            &[
                "create", "task", "--title", "T", "--prompt", "P", "--space", "ops",
            ],
            "create task",
        ),
        (
            &["update", "R1DX502S605EFK24", "--title", "Renamed"],
            "update task",
        ),
        (
            &["update", "R1DX502S605EFK24", "--handle", "review-42"],
            "update task",
        ),
        (
            &["update", "R1DX502S605EFK24", "--clear-handle"],
            "update task",
        ),
        (
            &["update", "worker:0000000000000000", "--name", "builder"],
            "update worker",
        ),
        (
            &["update", "space:ops", "--name", "Renamed"],
            "update space",
        ),
        (
            &[
                "update",
                "space:ops",
                "--grant-worker",
                "0000000000000000",
                "--access",
                "read",
            ],
            "update space grant",
        ),
        (
            &["update", "space:ops", "--revoke-worker", "0000000000000000"],
            "update space revoke",
        ),
        (
            &["update", "prompt:hub", "--file", "hub.md"],
            "update prompt",
        ),
        (
            &["update", "prompt:review", "--file", "review.md"],
            "update prompt",
        ),
        (
            &[
                "update",
                "doc:space:myrlet:board",
                "--file",
                "board.md",
                "--expected-revision",
                "2",
            ],
            "update document",
        ),
        (
            &["update", "policy", "--auto-approve", "true"],
            "update policy",
        ),
        (
            &["update", "settings", "--mcp-mode", "light_actions"],
            "update settings",
        ),
        (
            &[
                "update",
                "settings",
                "--archive-retention-days",
                "30",
                "--mcp-allow-admin-token",
                "true",
                "--mcp-allowed-subject",
                "alice",
                "--mcp-allowed-email",
                "bob@example.test",
            ],
            "update settings",
        ),
        (
            &["update", "settings", "--clear-archive-retention-days"],
            "update settings",
        ),
        (&["delete", "space:ops"], "delete space"),
        (&["delete", "prompt:hub"], "delete prompt"),
        (&["delete", "prompt:review"], "delete prompt"),
        (&["delete", "capability:docker"], "delete capability"),
        (&["submit", "--title", "T", "--prompt", "P"], "submit"),
        (&["submit", "--file", "def.json"], "submit"),
        (&["import", "--file", "bundle.json"], "import"),
        (
            &["import", "worker", "--file", "credentials.json"],
            "import worker",
        ),
        (&["import", "worker", "--stdin"], "import worker"),
        (&["check", "config"], "check config"),
        (
            &[
                "pair",
                "--hub-url",
                "https://hub.test",
                "--worker-id",
                "0000000000000000",
            ],
            "pair",
        ),
        (
            &[
                "trigger",
                "R1DX502S605EFK24",
                "--idempotency-key",
                "release-A",
            ],
            "trigger",
        ),
        (&["retry", "R1DX502S605EFK24"], "retry"),
        (
            &["cancel", "R1DX502S605EFK24", "--reason", "stop"],
            "cancel",
        ),
        (&["take", "R1DX502S605EFK24"], "take"),
        (
            &["tree", "R1DX502S605EFK24", "--direction", "ancestors"],
            "tree",
        ),
        (
            &["activity", "R1DX502S605EFK24", "--after", "4"],
            "activity",
        ),
        (
            &["activity", "R1DX502S605EFK24", "--limit", "10"],
            "activity",
        ),
        (&["rounds", "R1DX502S605EFK24"], "rounds"),
        (
            &[
                "rounds",
                "R1DX502S605EFK24",
                "--after",
                "1",
                "--limit",
                "50",
            ],
            "rounds",
        ),
        (&["show", "R1DX502S605EFK24", "--round", "2"], "show round"),
        (&["eligibility", "R1DX502S605EFK24"], "eligibility"),
        (
            &["append", "R1DX502S605EFK24", "--message", "also this"],
            "append",
        ),
        (&["pause", "R1DX502S605EFK24"], "interrupt"),
        (
            &[
                "append",
                "R1DX502S605EFK24",
                "--message",
                "after round two",
                "--after-round",
                "2",
            ],
            "append",
        ),
        (&["close", "R1DX502S605EFK24"], "close"),
        (
            &["close", "R1DX502S605EFK24", "--request-id", "req_1"],
            "close",
        ),
        (&["watch", "--limit", "0"], "watch"),
        (&["brief", "--space", "ops"], "brief"),
        (&["stats"], "stats"),
        (&["stats", "--usage"], "stats --usage"),
        (
            &["stats", "--usage", "--space", "ops", "--since", "24h"],
            "stats --usage",
        ),
        (&["context", "R1DX502S605EFK24"], "context"),
        (&["progress", "R1DX502S605EFK24"], "progress"),
        (&["result", "R1DX502S605EFK24"], "result"),
        (&["result", "R1DX502S605EFK24", "--check"], "result --check"),
        (
            &["result", "R1DX502S605EFK24", "--status"],
            "result --status",
        ),
        (&["attach", "R1DX502S605EFK24", "report.pdf"], "attach"),
        (&["detach", "R1DX502S605EFK24", "art_1"], "detach"),
        (
            &["link", "R1DX502S605EFK24", "https://example.test"],
            "link",
        ),
        (&["unlink", "R1DX502S605EFK24", "link_1"], "unlink"),
        (&["done", "R1DX502S605EFK24"], "done"),
        (&["done", "R1DX502S605EFK24", "--close"], "done --close"),
        (&["login"], "login"),
        (&["prune", "--local", "--older-than", "30d"], "prune"),
        (
            &["prune", "--local", "--older-than", "24h", "--dry-run"],
            "prune --dry-run",
        ),
        (
            &[
                "restore",
                "--local",
                "--input",
                "backup.tar.gz",
                "--target",
                "/var/lib/myrlet/hub",
                "--force",
            ],
            "restore",
        ),
        (&["create", "credential", "--local"], "create credential"),
        (&["logout"], "logout"),
        (&["whoami"], "whoami"),
        (&["enroll", "--ttl-seconds", "60"], "enroll"),
        (&["approve", "worker:0000000000000000"], "approve worker"),
        (&["rotate", "worker:0000000000000000"], "rotate worker"),
        (&["rotate", "webtoken"], "rotate webtoken"),
        (
            &["rotate", "webtoken", "--local"],
            "rotate webtoken --local",
        ),
        (
            &["rotate", "password", "--local"],
            "rotate password --local",
        ),
        (&["revoke", "worker:0000000000000000"], "revoke worker"),
        (&["revoke", "credential:adm_1"], "revoke credential"),
        (
            &["revoke", "credential:adm_1", "--local"],
            "revoke credential --local",
        ),
        (&["revoke", "--all", "--local"], "revoke --all --local"),
    ];
    for (argv, expected) in cases {
        assert_eq!(label(&parsed(argv)), *expected, "{argv:?}");
    }
}

#[test]
fn result_check_and_status_are_mutually_exclusive() {
    let args = ["result", "R1DX502S605EFK24", "--check", "--status"];
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    let failure = match parse_args(&args) {
        Ok(_) => panic!("--check and --status must conflict"),
        Err(failure) => failure,
    };
    assert_eq!(failure.error.exit_code(), 2);
}

/// Every `myrlet …` invocation in the shipped Hub Prompt must be valid CLI grammar, and the
/// Prompt must keep the commands that carry its required reporting instructions.
#[test]
fn shipped_hub_prompt_invocations_parse() {
    let mut commands = std::collections::BTreeSet::new();
    for line in protocol::DEFAULT_HUB_PROMPT.lines() {
        let Some(invocation) = line.trim().strip_prefix("myrlet ") else {
            continue;
        };
        // The Prompt documents shell placeholders; replace the Task ID placeholder with a
        // canonical example so the grammar (including canonical ID validation) is exercised.
        let invocation = invocation.replace("<task-id>", "R1DX502S605EFK24");
        let argv: Vec<String> = invocation.split_whitespace().map(str::to_string).collect();
        parse_args(&argv)
            .unwrap_or_else(|failure| panic!("prompt invocation {argv:?}: {:?}", failure.error));
        if let Some(command) = argv.first() {
            commands.insert(command.clone());
        }
    }
    for required in ["progress", "attach", "link", "done"] {
        assert!(
            commands.contains(required),
            "the shipped Prompt must keep `myrlet {required}`"
        );
    }
}

/// A pairing code on argv is refused without echoing it back.
#[test]
fn pair_rejects_a_code_argument_without_echoing_it() {
    for argv in [
        vec!["--code"],
        vec!["--code=fixture"],
        vec!["--code", "fixture"],
    ] {
        let args: Vec<_> = std::iter::once("pair")
            .chain(argv)
            .map(String::from)
            .collect();
        let failure = parse_args(&args)
            .err()
            .expect("pairing codes require stdin");
        let myrlet::CliError::Usage(message) = failure.error else {
            panic!("expected usage error")
        };
        assert!(message.contains("--code"), "{message}");
        assert!(!message.contains("fixture"), "{message}");
    }
}
