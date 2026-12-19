//! Shared wire identifiers, enums, and the error envelope.

use super::super::yaml::Node;
use super::{describe, named, object, patterned, string_enum, string_schema, uint64, Schema};

pub fn schemas() -> Vec<Schema> {
    let ids = vec![
        named(
            "TaskId",
            patterned(
                "^[0-9A-HJKMNP-TV-Z]{16}$",
                "Canonical Task identifier: 16 uppercase Crockford Base32 characters.",
            ),
        ),
        named(
            "WorkerId",
            patterned(
                "^[0-9A-HJKMNP-TV-Z]{16}$",
                "Canonical Worker identifier: 16 uppercase Crockford Base32 characters.",
            ),
        ),
        named(
            "ScheduleId",
            patterned(
                "^[0-9A-HJKMNP-TV-Z]{16}$",
                "Canonical Schedule identifier: 16 uppercase Crockford Base32 characters.",
            ),
        ),
        named(
            "SpaceId",
            patterned(
                "^[A-Za-z0-9._:+-]{1,64}$",
                "Stable Space identifier: 1-64 ASCII token characters, never `.` or `..`.",
            ),
        ),
        named(
            "SlotId",
            patterned(
                "^slot-(?:[1-9]|[1-9][0-9]|1[0-9]{2}|2[0-4][0-9]|25[0-6])$",
                "Worker-local Slot identifier: `slot-1` through the configured Slot count (at most `slot-256`).",
            ),
        ),
        named(
            "TaskHandle",
            patterned(
                "^[a-z0-9](?:[a-z0-9-]{0,30}[a-z0-9])?$",
                "Optional Task handle: 1-32 lowercase ASCII letters, digits, or hyphens, starting and ending alphanumeric; `owner`, `admin`, `all`, and `task` are reserved.",
            ),
        ),
        named(
            "RoleName",
            patterned(
                "^[a-z0-9][a-z0-9._-]{0,58}$",
                "Canonical Role blueprint name: 1-59 lowercase ASCII letters, digits, `.`, `_`, or `-`.",
            ),
        ),
        named(
            "CapabilityName",
            patterned(
                "^[a-z0-9][a-z0-9-]{0,31}$",
                "Capability name: 1-32 lowercase ASCII letters, digits, or hyphens, starting alphanumeric.",
            ),
        ),
        named(
            "MessageId",
            patterned(
                "^msg_[0-9a-f]{32}$",
                "Opaque message identifier: `msg_` followed by 32 lowercase hex characters.",
            ),
        ),
        named(
            "AdminCredentialId",
            patterned(
                "^adm_[0-9a-f]{32}$",
                "Opaque Admin CLI credential identifier: `adm_` followed by 32 lowercase hex characters.",
            ),
        ),
        named(
            "ArtifactId",
            patterned(
                "^[a-z][a-z0-9_-]{0,63}$",
                "Opaque Artifact identifier generated as `art_` plus 32 lowercase hex characters.",
            ),
        ),
        named(
            "LinkId",
            patterned(
                "^[a-z][a-z0-9_-]{0,63}$",
                "Opaque Link identifier generated as `lnk_` plus 32 lowercase hex characters.",
            ),
        ),
        named(
            "PromptId",
            patterned(
                "^(?:hub|worker:[0-9A-HJKMNP-TV-Z]{16}|space:[A-Za-z0-9._:+-]{1,64}|[a-z0-9][a-z0-9._-]{0,63})$",
                "Prompt identifier: `hub`, `space:<spaceId>`, `worker:<workerId>`, or a named key.",
            ),
        ),
        named(
            "DocumentId",
            patterned(
                "^(?:hub:memory|space:[A-Za-z0-9._:+-]{1,64}:(?:board|memory))$",
                "Coordinator Document slot: `hub:memory`, `space:<spaceId>:board`, or `space:<spaceId>:memory`.",
            ),
        ),
        named(
            "Sha256",
            patterned(
                "^[0-9a-f]{64}$",
                "Lowercase hexadecimal SHA-256 digest.",
            ),
        ),
        named(
            "WebhookId",
            patterned(
                "^[a-z0-9][a-z0-9._-]{0,63}$",
                "Outbound webhook identifier from `hub.yaml`: 1-64 lowercase ASCII letters, digits, `.`, `_`, or `-`, starting alphanumeric.",
            ),
        ),
    ];

    let mut all = ids;
    all.extend(enums());
    all.push(named("ErrorResponse", error_response()));
    all
}

fn error_response() -> Node {
    object(
        &["error", "message"],
        &[
            (
                "error",
                describe(
                    string_schema(),
                    "Stable machine-readable error code such as `InvalidInput`, `NotFound`, `Forbidden`, `Conflict`, or `InvalidTransition`.",
                ),
            ),
            (
                "message",
                describe(
                    string_schema(),
                    "Fixed safe message; never includes internal SQLite, I/O, filesystem, or credential material.",
                ),
            ),
            (
                "hint",
                describe(
                    string_schema(),
                    "Optional next action that corrects the request. Omitted when absent.",
                ),
            ),
            (
                "field",
                describe(
                    string_schema(),
                    "Optional request-body field that was rejected. Omitted when absent.",
                ),
            ),
            (
                "param",
                describe(
                    string_schema(),
                    "Optional query, path, or header parameter that was rejected. Omitted when absent.",
                ),
            ),
            (
                "requestId",
                describe(
                    string_schema(),
                    "Correlates a `5xx` response with the Hub log. Present only on `5xx`; never present on `4xx`.",
                ),
            ),
            (
                "requiredTier",
                describe(
                    string_enum(&["worker", "owner", "admin"]),
                    "Required permission tier on a `403 Forbidden` tier denial. Omitted otherwise.",
                ),
            ),
            (
                "currentTier",
                describe(
                    string_enum(&["worker", "owner", "admin"]),
                    "Authenticated caller tier on a `403 Forbidden` tier denial. Omitted otherwise.",
                ),
            ),
            (
                "revision",
                describe(
                    uint64(),
                    "Current Document revision on a `409 Conflict` optimistic-lock failure. Omitted otherwise.",
                ),
            ),
        ],
    )
}

fn enums() -> Vec<Schema> {
    let entries: Vec<(&str, &[&str], &str)> = vec![
        (
            "TaskStatus",
            &[
                "draft",
                "held",
                "queued",
                "starting",
                "running",
                "idle",
                "closing",
                "finished",
                "failed",
                "cancelled",
            ],
            "Current execution Task status.",
        ),
        (
            "TaskKind",
            &["execution", "coordination"],
            "Whether a Task executes work or groups sibling Tasks.",
        ),
        (
            "TaskPriority",
            &["low", "normal", "high"],
            "Claim ordering priority; omitted means `normal`.",
        ),
        (
            "CoordinationState",
            &["pending", "active", "finished"],
            "Derived state of a coordination Task.",
        ),
        (
            "CompletionPolicy",
            &["auto", "manual"],
            "When the Worker begins closing the live native execution.",
        ),
        (
            "CancelState",
            &["confirmed", "failed", "uncertain", "unsupported"],
            "Worker-reported outcome of a cancellation.",
        ),
        (
            "DependencyCondition",
            &["finished", "idle"],
            "Satisfaction condition of a declared sibling dependency.",
        ),
        (
            "ExecutorKind",
            &["claude", "codex", "pi", "acp", "process"],
            "Configured Harness Executor kind.",
        ),
        (
            "OsFamily",
            &["linux", "macos", "windows", "android", "ios"],
            "Optional display-only operating system family reported by a Worker.",
        ),
        (
            "WorkerApprovalStatus",
            &["pending", "approved", "revoked"],
            "Effective trust state of a Worker.",
        ),
        (
            "PermissionTier",
            &["worker", "owner"],
            "Server-controlled permission tier of a Worker principal.",
        ),
        (
            "RoundEndReason",
            &[
                "idle",
                "closed",
                "terminated",
                "cancelled",
                "timeout",
                "interrupted",
            ],
            "Why a Round settled.",
        ),
        (
            "StepStatus",
            &["pending", "running", "blocked", "done", "skipped"],
            "Status of one Progress step.",
        ),
        (
            "RunEndOutcome",
            &["completed", "failed", "interrupted"],
            "Observed outcome of the final native Harness turn.",
        ),
        (
            "MetricScope",
            &["container", "vm", "host"],
            "Resource boundary measured by a Worker metric sample.",
        ),
        (
            "MetricsFreshness",
            &["fresh", "stale", "neverReported"],
            "Freshness of the latest accepted Worker metric sample.",
        ),
        (
            "ActivityStatus",
            &["running", "completed", "incomplete"],
            "Observed status of a logical Activity item.",
        ),
        (
            "ToolCallCategory",
            &["shell", "read", "edit", "write", "mcp", "other"],
            "Normalized optional category of a `toolCall` Activity item.",
        ),
        (
            "LifecycleScope",
            &["session", "agent", "turn"],
            "Lifecycle boundary named by a lifecycle Activity item.",
        ),
        (
            "LifecyclePhase",
            &["start", "end", "settled"],
            "Lifecycle phase named by a lifecycle Activity item.",
        ),
        (
            "MessageRole",
            &["assistant", "user", "system"],
            "Role of a message Activity item.",
        ),
        (
            "MessageSenderKind",
            &["task", "owner", "admin"],
            "Verified origin of a unified message.",
        ),
        (
            "MessageVisibility",
            &["space", "inbox_only"],
            "Visibility of a unified message.",
        ),
        (
            "MessageDeliveryOutcome",
            &[
                "appended",
                "skipped_finished",
                "inbox",
                "rate_limited",
                "rejected",
            ],
            "Routing outcome of one mention in a Space message.",
        ),
        (
            "SpaceAccessLevel",
            &["read", "collaborate"],
            "Explicit Worker grant level on a Space.",
        ),
        (
            "ControlOperation",
            &["append", "interrupt", "close"],
            "Live Task control operation.",
        ),
        (
            "ControlOutcome",
            &[
                "accepted",
                "rejected",
                "unsupported",
                "unavailable",
                "uncertain",
            ],
            "Explicit answer to one live control request.",
        ),
        (
            "ControlReason",
            &[
                "taskNotLive",
                "workerOffline",
                "noLiveExecution",
                "controlChannelLost",
                "notInteractive",
                "notSupported",
                "closing",
                "noActiveTurn",
                "roundMismatch",
                "nativeDeliveryUnknown",
                "nativeRejected",
                "replyTimeout",
                "connectionChanged",
                "requestInFlight",
                "controlBusy",
                "requestIdReused",
                "supersededByInterrupt",
                "interruptFailed",
            ],
            "Closed vocabulary of reasons and caveats carried with a control answer.",
        ),
        (
            "TaskTreeDirection",
            &["ancestors", "descendants"],
            "Direction of a bounded Task tree walk.",
        ),
        (
            "TaskArchiveFilter",
            &["include", "exclude", "only"],
            "Archive filter for `GET /v1/tasks`; the default is `include`.",
        ),
    ];
    entries
        .into_iter()
        .map(|(name, values, description)| named(name, describe(string_enum(values), description)))
        .collect()
}
