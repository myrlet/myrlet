//! Worker reporting, Activity, Deliverable, Archive, and live control schemas.

use super::super::yaml::Node;
use super::{
    all_of, array_of, boolean_schema, describe, int64, json_value, named, nullable_int64,
    nullable_ref, nullable_string, nullable_uint64, object, patterned, ref_, string_schema,
    tagged_const, tagged_union, uint32, uint64, with_minimum, Schema,
};

pub fn schemas() -> Vec<Schema> {
    let mut all = vec![
        named("ProgressStep", progress_step()),
        named("ProgressReportRequest", progress_report_request()),
        named("ProgressReceipt", progress_receipt()),
        named("LifecycleBeginEvent", lifecycle_begin_event()),
        named("LifecycleRejectedEvent", lifecycle_rejected_event()),
        named("LifecycleClosingEvent", lifecycle_closing_event()),
        named("LifecycleTerminatedEvent", lifecycle_terminated_event()),
        named("LifecycleSettleEvent", lifecycle_settle_event()),
        named("LifecycleFinishEvent", lifecycle_finish_event()),
        named("LifecycleEvent", lifecycle_event()),
        named("LifecycleReport", lifecycle_report()),
        named("LifecycleReceipt", lifecycle_receipt()),
        named("ResultReportRequest", result_report_request()),
        named("ResultReceipt", result_receipt()),
        named("WorkerResultView", worker_result_view()),
        named(
            "ActivityLifecycle",
            activity_variant("lifecycle", "LifecycleData"),
        ),
        named(
            "ActivityMessage",
            activity_variant("message", "MessageData"),
        ),
        named(
            "ActivityReasoning",
            activity_variant("reasoning", "ReasoningData"),
        ),
        named(
            "ActivityToolCall",
            activity_variant("toolCall", "ToolCallData"),
        ),
        named(
            "ActivityBackgroundTask",
            activity_variant("backgroundTask", "BackgroundTaskData"),
        ),
        named(
            "ActivityNotification",
            activity_variant("notification", "NotificationData"),
        ),
        named("ActivityError", activity_variant("error", "ErrorData")),
        named("ActivityOutput", activity_variant("output", "OutputData")),
        named(
            "ActivityUnknown",
            activity_variant("unknown", "UnknownData"),
        ),
        named(
            "ActivityOmitted",
            activity_variant("omitted", "OmittedData"),
        ),
        named("ActivityData", activity_data()),
        named("LifecycleData", lifecycle_data()),
        named("MessageData", message_data()),
        named("ReasoningData", reasoning_data()),
        named("ToolCallData", tool_call_data()),
        named("BackgroundTaskData", background_task_data()),
        named("NotificationData", notification_data()),
        named("ErrorData", error_data()),
        named("OutputData", output_data()),
        named("UnknownData", unknown_data()),
        named("OmittedData", omitted_data()),
        named("ActivityItem", activity_item()),
        named("ActivityUploadRequest", activity_upload_request()),
        named("ActivityUploadReceipt", activity_upload_receipt()),
        named("ActivityPage", activity_page()),
        named("DeliverableResult", deliverable_result()),
        named("ArtifactMetadata", artifact_metadata()),
        named("LinkMetadata", link_metadata()),
        named("Deliverable", deliverable()),
        named("ArtifactUploadReceipt", artifact_upload_receipt()),
        named("LinkRegistrationRequest", link_registration_request()),
        named("LinkRegistrationReceipt", link_registration_receipt()),
        named("ArchiveReceipt", archive_receipt()),
        named("TaskControlAppendRequest", task_control_append_request()),
        named(
            "TaskControlInterruptRequest",
            task_control_interrupt_request(),
        ),
        named("TaskControlCloseRequest", task_control_close_request()),
        named("TaskControlRequest", task_control_request()),
        named("TaskControlReply", task_control_reply()),
    ];
    all.sort_by(|left, right| left.0.cmp(&right.0));
    all
}

fn progress_step() -> Node {
    object(
        &["index", "title", "status", "estimateMin"],
        &[
            ("index", with_minimum(uint32(), 1)),
            ("title", string_schema()),
            ("status", ref_("StepStatus")),
            ("detail", string_schema()),
            ("estimateMin", with_minimum(uint32(), 1)),
            ("startedAtMs", uint64()),
            ("endedAtMs", uint64()),
        ],
    )
}

fn progress_report_request() -> Node {
    object(
        &["observedAtMs", "roundNumber", "progress"],
        &[
            ("observedAtMs", int64()),
            ("roundNumber", with_minimum(uint32(), 1)),
            ("progress", array_of(ref_("ProgressStep"))),
        ],
    )
}

fn progress_receipt() -> Node {
    object(
        &[
            "taskId",
            "roundNumber",
            "acceptedAtMs",
            "firstAcceptedAtMs",
            "duplicate",
        ],
        &[
            ("taskId", ref_("TaskId")),
            ("roundNumber", with_minimum(uint32(), 1)),
            ("acceptedAtMs", int64()),
            ("firstAcceptedAtMs", int64()),
            ("duplicate", boolean_schema()),
        ],
    )
}

fn lifecycle_begin_event() -> Node {
    object(
        &["kind", "roundNumber"],
        &[
            ("kind", tagged_const("begin")),
            ("roundNumber", with_minimum(uint32(), 1)),
            ("requestId", string_schema()),
        ],
    )
}

fn lifecycle_rejected_event() -> Node {
    object(
        &["kind"],
        &[
            ("kind", tagged_const("rejected")),
            ("requestId", string_schema()),
        ],
    )
}

fn lifecycle_closing_event() -> Node {
    object(&["kind"], &[("kind", tagged_const("closing"))])
}

fn lifecycle_terminated_event() -> Node {
    object(
        &["kind", "diagnostic"],
        &[
            ("kind", tagged_const("terminated")),
            ("diagnostic", string_schema()),
        ],
    )
}

fn lifecycle_settle_event() -> Node {
    object(
        &["kind", "roundNumber", "reason"],
        &[
            ("kind", tagged_const("settle")),
            ("roundNumber", with_minimum(uint32(), 1)),
            ("reason", ref_("RoundEndReason")),
        ],
    )
}

fn lifecycle_finish_event() -> Node {
    object(&["kind"], &[("kind", tagged_const("finish"))])
}

fn lifecycle_event() -> Node {
    tagged_union(
        "kind",
        &[
            ("begin", "LifecycleBeginEvent"),
            ("rejected", "LifecycleRejectedEvent"),
            ("closing", "LifecycleClosingEvent"),
            ("terminated", "LifecycleTerminatedEvent"),
            ("settle", "LifecycleSettleEvent"),
            ("finish", "LifecycleFinishEvent"),
        ],
    )
}

fn lifecycle_report() -> Node {
    object(
        &["seq", "observedAtMs", "event"],
        &[
            ("seq", with_minimum(uint64(), 1)),
            ("observedAtMs", int64()),
            ("event", ref_("LifecycleEvent")),
        ],
    )
}

fn lifecycle_receipt() -> Node {
    object(
        &["taskId", "seq", "duplicate"],
        &[
            ("taskId", ref_("TaskId")),
            ("seq", uint64()),
            ("duplicate", boolean_schema()),
        ],
    )
}

fn result_report_request() -> Node {
    describe(
        object(
            &["observedAtMs", "text"],
            &[
                ("observedAtMs", int64()),
                (
                    "text",
                    describe(
                        nullable_string(),
                        "Task-wide Result Markdown; send `null` to clear the stored Result.",
                    ),
                ),
            ],
        ),
        "Reconcile or clear the Task-wide Markdown Result.",
    )
}

fn result_receipt() -> Node {
    object(
        &[
            "taskId",
            "recordedAtMs",
            "resultSha256",
            "cleared",
            "duplicate",
        ],
        &[
            ("taskId", ref_("TaskId")),
            ("recordedAtMs", nullable_int64()),
            ("resultSha256", nullable_ref("Sha256")),
            ("cleared", boolean_schema()),
            ("duplicate", boolean_schema()),
        ],
    )
}

fn worker_result_view() -> Node {
    object(
        &["taskId", "text", "recordedAtMs", "resultSha256"],
        &[
            ("taskId", ref_("TaskId")),
            ("text", nullable_string()),
            ("recordedAtMs", nullable_int64()),
            ("resultSha256", nullable_ref("Sha256")),
        ],
    )
}

fn activity_variant(kind: &str, payload_schema: &str) -> Node {
    describe(
        object(
            &["kind", "data"],
            &[("kind", tagged_const(kind)), ("data", ref_(payload_schema))],
        ),
        &format!("Activity item with `kind` `{kind}`."),
    )
}

fn activity_data() -> Node {
    tagged_union(
        "kind",
        &[
            ("lifecycle", "ActivityLifecycle"),
            ("message", "ActivityMessage"),
            ("reasoning", "ActivityReasoning"),
            ("toolCall", "ActivityToolCall"),
            ("backgroundTask", "ActivityBackgroundTask"),
            ("notification", "ActivityNotification"),
            ("error", "ActivityError"),
            ("output", "ActivityOutput"),
            ("unknown", "ActivityUnknown"),
            ("omitted", "ActivityOmitted"),
        ],
    )
}

fn lifecycle_data() -> Node {
    object(
        &["scope", "phase"],
        &[
            ("scope", ref_("LifecycleScope")),
            ("phase", ref_("LifecyclePhase")),
            ("stopReason", string_schema()),
            ("willRetry", boolean_schema()),
            ("aborted", boolean_schema()),
        ],
    )
}

fn message_data() -> Node {
    object(
        &["role", "status", "text"],
        &[
            ("role", ref_("MessageRole")),
            ("status", ref_("ActivityStatus")),
            ("text", string_schema()),
            ("isSynthetic", boolean_schema()),
        ],
    )
}

fn reasoning_data() -> Node {
    object(
        &["status"],
        &[
            ("status", ref_("ActivityStatus")),
            ("text", string_schema()),
            ("displaySummary", string_schema()),
            ("durationMs", uint64()),
            ("estimatedTokens", uint64()),
        ],
    )
}

fn tool_call_data() -> Node {
    object(
        &["status", "name"],
        &[
            ("status", ref_("ActivityStatus")),
            ("durationMs", uint64()),
            ("isError", boolean_schema()),
            ("progress", string_schema()),
            ("name", string_schema()),
            (
                "category",
                describe(
                    ref_("ToolCallCategory"),
                    "Optional normalized category derived from the native tool kind or name.",
                ),
            ),
            ("input", json_value()),
            ("output", string_schema()),
            (
                "truncated",
                describe(
                    boolean_schema(),
                    "Set when `output` is a bounded preview of oversized tool output.",
                ),
            ),
            (
                "originalBytes",
                describe(
                    uint64(),
                    "Original UTF-8 byte length of the tool output before preview truncation.",
                ),
            ),
        ],
    )
}

fn background_task_data() -> Node {
    object(
        &["taskId", "status"],
        &[
            ("taskId", string_schema()),
            ("status", ref_("ActivityStatus")),
            ("description", string_schema()),
            ("reportedStatus", string_schema()),
            ("summary", string_schema()),
            ("durationMs", uint64()),
        ],
    )
}

fn notification_data() -> Node {
    object(
        &["text"],
        &[
            ("text", string_schema()),
            ("action", string_schema()),
            ("provider", string_schema()),
            ("identifier", string_schema()),
            ("url", string_schema()),
        ],
    )
}

fn error_data() -> Node {
    object(
        &["text"],
        &[("text", string_schema()), ("code", string_schema())],
    )
}

fn output_data() -> Node {
    object(&["text"], &[("text", string_schema())])
}

fn unknown_data() -> Node {
    object(&["count"], &[("count", uint64())])
}

fn omitted_data() -> Node {
    object(&["omittedBytes"], &[("omittedBytes", uint64())])
}

fn activity_item() -> Node {
    describe(
        all_of(vec![
            ref_("ActivityData"),
            object(
                &["seq"],
                &[
                    ("seq", uint64()),
                    ("roundNumber", with_minimum(uint32(), 1)),
                    ("sourceType", string_schema()),
                    ("sourceSubtype", string_schema()),
                    ("sourceId", string_schema()),
                    ("parentSeq", uint64()),
                    ("timestampMs", int64()),
                    ("receivedAtMs", int64()),
                ],
            ),
        ]),
        "One Activity timeline item: `seq` plus the `kind`-selected `data` payload and optional provenance.",
    )
}

fn activity_upload_request() -> Node {
    object(
        &[],
        &[
            ("run", nullable_ref("RunRecord")),
            ("items", array_of(ref_("ActivityItem"))),
        ],
    )
}

fn activity_upload_receipt() -> Node {
    object(
        &["taskId", "stored", "changed"],
        &[
            ("taskId", ref_("TaskId")),
            ("stored", uint64()),
            ("changed", boolean_schema()),
        ],
    )
}

fn activity_page() -> Node {
    object(
        &["taskId", "items", "nextSeq", "truncated"],
        &[
            ("taskId", ref_("TaskId")),
            ("items", array_of(ref_("ActivityItem"))),
            ("nextSeq", nullable_uint64()),
            ("truncated", boolean_schema()),
        ],
    )
}

fn deliverable_result() -> Node {
    object(
        &["markdown", "sha256", "recordedAtMs"],
        &[
            ("markdown", string_schema()),
            ("sha256", ref_("Sha256")),
            ("recordedAtMs", int64()),
        ],
    )
}

fn artifact_metadata() -> Node {
    object(
        &["id", "name", "mediaType", "sizeBytes", "sha256"],
        &[
            ("id", ref_("ArtifactId")),
            ("name", string_schema()),
            ("mediaType", nullable_string()),
            ("sizeBytes", uint64()),
            ("sha256", ref_("Sha256")),
            ("sourceRoundNumber", with_minimum(uint32(), 1)),
        ],
    )
}

fn link_metadata() -> Node {
    object(
        &["id", "title", "url"],
        &[
            ("id", ref_("LinkId")),
            ("title", nullable_string()),
            ("url", string_schema()),
            ("sourceRoundNumber", with_minimum(uint32(), 1)),
        ],
    )
}

fn deliverable() -> Node {
    object(
        &["result", "artifacts", "links"],
        &[
            ("result", nullable_ref("DeliverableResult")),
            ("artifacts", array_of(ref_("ArtifactMetadata"))),
            ("links", array_of(ref_("LinkMetadata"))),
        ],
    )
}

fn artifact_upload_receipt() -> Node {
    object(
        &["taskId", "artifactId", "confirmed"],
        &[
            ("taskId", ref_("TaskId")),
            ("artifactId", ref_("ArtifactId")),
            ("confirmed", boolean_schema()),
        ],
    )
}

fn link_registration_request() -> Node {
    object(
        &["url"],
        &[
            ("title", nullable_string()),
            ("url", string_schema()),
            ("sourceRoundNumber", with_minimum(uint32(), 1)),
        ],
    )
}

fn link_registration_receipt() -> Node {
    object(
        &["taskId", "linkId"],
        &[("taskId", ref_("TaskId")), ("linkId", ref_("LinkId"))],
    )
}

fn archive_receipt() -> Node {
    object(
        &["taskId", "confirmed"],
        &[("taskId", ref_("TaskId")), ("confirmed", boolean_schema())],
    )
}

fn control_request_id() -> Node {
    patterned(
        "^[A-Za-z0-9_-]{1,64}$",
        "Client-chosen stable correlation ID for one control request.",
    )
}

fn task_control_append_request() -> Node {
    object(
        &["operation", "requestId", "message"],
        &[
            ("operation", tagged_const("append")),
            ("requestId", control_request_id()),
            (
                "message",
                describe(
                    string_schema(),
                    "Message to append; at most 64 KiB and nonblank.",
                ),
            ),
            (
                "afterRound",
                describe(
                    with_minimum(uint32(), 1),
                    "Optional compare-and-act guard: apply only while the Round still matches.",
                ),
            ),
        ],
    )
}

fn task_control_interrupt_request() -> Node {
    object(
        &["operation", "requestId"],
        &[
            ("operation", tagged_const("interrupt")),
            ("requestId", control_request_id()),
        ],
    )
}

fn task_control_close_request() -> Node {
    object(
        &["operation", "requestId"],
        &[
            ("operation", tagged_const("close")),
            ("requestId", control_request_id()),
        ],
    )
}

fn task_control_request() -> Node {
    describe(
        tagged_union(
            "operation",
            &[
                ("append", "TaskControlAppendRequest"),
                ("interrupt", "TaskControlInterruptRequest"),
                ("close", "TaskControlCloseRequest"),
            ],
        ),
        "Structurally tagged live control request; `requestId` is the end-to-end idempotency key.",
    )
}

fn task_control_reply() -> Node {
    object(
        &["taskId", "requestId", "operation", "outcome", "startsRound"],
        &[
            ("taskId", ref_("TaskId")),
            ("requestId", string_schema()),
            ("operation", ref_("ControlOperation")),
            ("outcome", ref_("ControlOutcome")),
            ("reason", ref_("ControlReason")),
            ("roundNumber", with_minimum(uint32(), 1)),
            ("startsRound", boolean_schema()),
        ],
    )
}
