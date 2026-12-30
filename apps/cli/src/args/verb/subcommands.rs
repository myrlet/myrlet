//! Shared subcommands and positional argument groups used by the top-level grammar.

use clap::{Args, Subcommand};

use super::super::command::McpConfigClient;
use super::super::locator::{
    canonical_space, canonical_task, task_target, tokens, webhook_id, Target,
};

/// A bare Task ID and an optional idempotency key.
#[derive(Args)]
pub(crate) struct TaskKey {
    /// Bare Task ID, without a task: prefix
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
    /// Key that makes a retried request safe; generated when omitted
    #[arg(long)]
    pub(crate) idempotency_key: Option<String>,
}

/// A bare Task ID handled by the Worker control socket.
#[derive(Args)]
pub(crate) struct LocalTask {
    /// Task ID on this Worker
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
}

/// A bare Task ID for `done`, with an optional graceful Close request.
#[derive(Args)]
pub(crate) struct DoneTask {
    /// Locally claimed Task whose Result to reconcile
    #[arg(value_parser = task_target)]
    pub(crate) task_id: String,
    /// After reconciling the Result, request graceful Close of this Worker's live execution
    #[arg(long)]
    pub(crate) close: bool,
}

/// A typed target plus the Hub-local Root switch.
#[derive(Args)]
pub(crate) struct LocalTarget {
    /// worker:<id> for approval or rotation; rotate also supports Web login credentials
    #[arg(value_parser = Target::parse)]
    pub(crate) target: Target,
    /// Hub-local Root for Web login rotation only; not valid for Workers
    #[arg(long)]
    pub(crate) local: bool,
}

#[derive(Subcommand)]
pub(crate) enum McpVerb {
    /// Print a ready-to-paste stdio MCP client configuration snippet
    ///
    /// Read-only and offline: prints the resolved Hub URL and MYRLET_HOME for the
    /// selected client, and never reads or prints secrets or tokens.
    ///
    /// Credential: none.
    Config {
        /// Target MCP client: claude, codex, or cursor (default claude)
        #[arg(long, value_name = "CLIENT", default_value = "claude",
              value_parser = tokens(&["claude", "codex", "cursor"], mcp_client))]
        client: McpConfigClient,
    },
}

#[derive(Subcommand)]
pub(crate) enum ChatVerb {
    /// Post to Space Chat. Task mentions can start a new Round on an idle Task
    ///
    /// For a passive update, omit mentions and use bare IDs. Even in a notice,
    /// @task:<id>, @role:<name> and @<handle> use append in the same Space and can
    /// steer a running Task. @owner and @admin signal coordinator attention.
    /// Check deliveries for each target.
    ///
    /// Credential: Task sender needs an active claim and Space collaborate authority;
    /// Owner or Admin may post standalone.
    Post {
        /// Space whose timeline receives the message
        #[arg(long, value_name = "ID", value_parser = canonical_space)]
        space: protocol::SpaceId,
        /// Originating Task with an active claim (Task sender provenance)
        #[arg(long, value_parser = canonical_task)]
        from_task: Option<protocol::TaskId>,
        /// Nonblank Markdown up to 64 KiB
        #[arg(long, allow_hyphen_values = true)]
        message: String,
        /// notice (default) can still wake mentioned Tasks. Use decision with --from-task for Web Pending Decisions
        #[arg(long, value_parser = tokens(
            &["notice", "decision"],
            |raw| matches!(raw, "notice" | "decision").then(|| raw.to_string()),
        ))]
        intent: Option<String>,
        /// Offer ID=LABEL with --intent decision (up to 16); omit for a free-text question
        #[arg(long = "choice", value_name = "ID=LABEL", allow_hyphen_values = true)]
        choices: Vec<String>,
        /// Key that makes a retried post safe; generated when omitted
        #[arg(long)]
        idempotency_key: Option<String>,
    },
    /// List newest Space Chat messages, newest first
    ///
    /// Credential: Readonly, Owner, Admin or Worker with read/collaborate on the Space.
    List {
        /// Space whose timeline is read
        #[arg(long, value_name = "ID", value_parser = canonical_space)]
        space: protocol::SpaceId,
        /// Page size (default 20, maximum 50)
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u8).range(1..=50))]
        limit: Option<u8>,
        /// Opaque cursor from a previous page's nextCursor
        #[arg(long, value_name = "CURSOR")]
        before: Option<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum OwnerVerb {
    /// Print one compact cross-Space operational brief
    ///
    /// Credential: Readonly, Owner or Admin.
    Brief {
        /// Resume scanning older Inbox rows from a previous brief's pendingInboxDecisionsNextCursor
        #[arg(long, value_name = "CURSOR", value_parser = inbox_cursor)]
        inbox_cursor: Option<String>,
        /// Resume scanning older Space Chat rows from recentOwnerMentionsNextCursor
        #[arg(long, value_name = "CURSOR", value_parser = mention_cursor)]
        mentions_cursor: Option<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum WebhookVerb {
    /// Send one `webhook.test` event to the configured webhook and report the outcome
    ///
    /// Credential: Admin.
    Test {
        /// Webhook id declared in hub.yaml
        #[arg(value_parser = webhook_id)]
        id: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum ImportWorker {
    /// Store a complete Worker credential document
    ///
    /// Takes exactly one source, validates the document, takes the Worker Instance Lock, and
    /// writes worker/credentials.json atomically with owner-only permissions.
    ///
    /// Credential: none.
    Worker {
        /// Credential document file
        #[arg(
            long,
            value_name = "PATH",
            required_unless_present = "stdin",
            conflicts_with = "stdin"
        )]
        file: Option<String>,
        /// Read the credential document from standard input
        #[arg(long)]
        stdin: bool,
    },
}

#[derive(Subcommand)]
pub(crate) enum CheckTarget {
    /// Validate $MYRLET_HOME/worker/worker.yaml offline
    ///
    /// Uses the Worker startup schema and rules without reading credentials, taking the
    /// Worker lock, resolving executor binaries, or contacting the Hub.
    ///
    /// Credential: none.
    Config,
}

fn mcp_client(raw: &str) -> Option<McpConfigClient> {
    match raw {
        "claude" => Some(McpConfigClient::Claude),
        "codex" => Some(McpConfigClient::Codex),
        "cursor" => Some(McpConfigClient::Cursor),
        _ => None,
    }
}

fn inbox_cursor(raw: &str) -> Result<String, String> {
    protocol::InboxCursor::decode(raw)
        .map(|cursor| cursor.encode())
        .ok_or_else(|| "inbox cursor must be a previously returned Inbox cursor".to_owned())
}

fn mention_cursor(raw: &str) -> Result<String, String> {
    protocol::OwnerBriefMentionCursor::decode(raw)
        .map(|cursor| cursor.encode())
        .ok_or_else(|| "mention cursor must be a previously returned owner-brief cursor".to_owned())
}
