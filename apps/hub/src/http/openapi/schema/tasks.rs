//! Task definitions, reads, Rounds, and read-only Hub statistics schemas.

use super::super::yaml::Node;
use super::{
    all_of, array_of, boolean_schema, describe, int64, json_value, map_of, named,
    nullable_array_of, nullable_int64, nullable_number, nullable_ref, nullable_string,
    nullable_uint32, nullable_uint64, object, one_of, ref_, string_schema, tagged_const,
    tagged_union, uint32, uint64, Schema,
};

pub fn schemas() -> Vec<Schema> {
    vec![
        named("TaskRouting", task_routing()),
        named("TaskExecution", task_execution()),
        named("Dependency", dependency()),
        named("TaskDefinition", task_definition()),
        named("TaskRoutingUpdate", task_routing_update()),
        named("TaskExecutionUpdate", task_execution_update()),
        named("PendingTaskUpdate", pending_task_update()),
        named("TaskReceipt", task_receipt()),
        named("SubmitTaskResponse", submit_task_response()),
        named(
            "TriggerTaskRequest",
            empty_object("Empty JSON object; send `{}`."),
        ),
        named("TriggerTaskResponse", trigger_task_response()),
        named("CancelTaskRequest", cancel_task_request()),
        named(
            "TakeOwnershipRequest",
            empty_object("Empty JSON object; send `{}`."),
        ),
        named("ExecutionTaskState", execution_task_state()),
        named("CoordinationTaskState", coordination_task_state()),
        named("TaskState", task_state()),
        named("SubtreeCounts", subtree_counts()),
        named("BlockingDependency", blocking_dependency()),
        named("TaskRecord", task_record()),
        named("RelatedTaskSummary", related_task_summary()),
        named("TaskReadResponse", task_read_response()),
        named("TaskTreeResponse", task_tree_response()),
        named("TaskListResponse", task_list_response()),
        named("TaskBundleImportRequest", task_bundle_import_request()),
        named("TaskBundleImportResponse", task_bundle_import_response()),
        named("StatsResponse", stats_response()),
        named("WorkerStats", worker_stats()),
        named("TaskStatusCounts", task_status_counts()),
        named("StatsTotals", stats_totals()),
        named("QueuedStats", queued_stats()),
        named("UsageStatsResponse", usage_stats_response()),
        named("UsageTaskCounts", usage_task_counts()),
        named("UsageRoundAggregate", usage_round_aggregate()),
        named("RoundDurationPercentiles", round_duration_percentiles()),
        named("TokenTotals", token_totals()),
        named("WorkerUsage", worker_usage()),
        named("Usage", usage()),
        named("RunRecord", run_record()),
        named("RoundStats", round_stats()),
        named("RoundSummary", round_summary()),
        named("RoundDetail", round_detail()),
        named("RoundPage", round_page()),
        named("RoundResultReport", round_result_report()),
        named("RoundResultReceipt", round_result_receipt()),
    ]
}

fn empty_object(description: &str) -> Node {
    describe(object(&[], &[]), description)
}

fn task_routing() -> Node {
    describe(
        object(
            &[],
            &[
                (
                    "requiredCapabilities",
                    describe(
                        array_of(ref_("CapabilityName")),
                        "Capability names every eligible Worker must report. Defaults to `[]`.",
                    ),
                ),
                (
                    "preferredWorkerId",
                    describe(
                        nullable_ref("WorkerId"),
                        "Soft Worker preference; never blocks a claim.",
                    ),
                ),
                (
                    "preferredExecutorKind",
                    describe(
                        nullable_ref("ExecutorKind"),
                        "Soft Executor-kind preference; never blocks a claim.",
                    ),
                ),
                (
                    "preferredExecutorName",
                    describe(
                        nullable_string(),
                        "Soft named ACP Executor instance preference; omitted when unset.",
                    ),
                ),
            ],
        ),
        "Routing constraints; capabilities are hard, while Worker and Executor preferences are soft.",
    )
}

fn task_execution() -> Node {
    describe(
        object(
            &[],
            &[
                (
                    "preferredModel",
                    describe(
                        nullable_string(),
                        "Advisory model name passed through to the Harness. Omitted means the Harness default.",
                    ),
                ),
                (
                    "timeoutSeconds",
                    describe(
                        nullable_uint64(),
                        "Whole-execution timeout in seconds; `null` means no declared timeout.",
                    ),
                ),
                (
                    "completionPolicy",
                    describe(
                        ref_("CompletionPolicy"),
                        "When the Worker begins closing the live execution. Defaults to `auto`.",
                    ),
                ),
                (
                    "parameters",
                    describe(
                        map_of(json_value()),
                        "Harness-specific parameters passed through without Hub interpretation. Defaults to `{}`.",
                    ),
                ),
            ],
        ),
        "Execution hints passed through to the Harness.",
    )
}

fn dependency() -> Node {
    describe(
        object(
            &["taskId"],
            &[
                (
                    "taskId",
                    describe(
                        string_schema(),
                        "Sibling Task ID, or a bundle-local `clientRef` inside a Task Bundle import.",
                    ),
                ),
                (
                    "condition",
                    describe(
                        ref_("DependencyCondition"),
                        "Satisfaction condition. Defaults to `finished`.",
                    ),
                ),
            ],
        ),
        "One declared sibling dependency.",
    )
}

fn task_definition() -> Node {
    describe(
        object(
            &["title"],
            &[
                (
                    "kind",
                    describe(ref_("TaskKind"), "Defaults to `execution`."),
                ),
                (
                    "clientRef",
                    describe(
                        nullable_string(),
                        "Bundle-local reference; reserved for Task Bundle import.",
                    ),
                ),
                (
                    "parentTaskId",
                    describe(
                        nullable_string(),
                        "Parent Task ID, or a bundle-local `clientRef` inside a Task Bundle import.",
                    ),
                ),
                ("sourceTaskId", nullable_ref("TaskId")),
                ("dependencies", array_of(ref_("Dependency"))),
                ("spaceId", ref_("SpaceId")),
                (
                    "priority",
                    describe(
                        ref_("TaskPriority"),
                        "Claim ordering priority; omitted means `normal`.",
                    ),
                ),
                ("tags", array_of(string_schema())),
                (
                    "title",
                    describe(string_schema(), "Task title; required on every Task."),
                ),
                (
                    "prompt",
                    describe(
                        string_schema(),
                        "Task prompt. May be blank only while a captured Task remains a `draft`.",
                    ),
                ),
                (
                    "input",
                    describe(json_value(), "Optional structured Task input."),
                ),
                (
                    "expectedOutput",
                    describe(json_value(), "Optional structured expected output."),
                ),
                ("externalReferences", array_of(string_schema())),
                ("routing", ref_("TaskRouting")),
                ("execution", ref_("TaskExecution")),
                ("metadata", map_of(json_value())),
                (
                    "role",
                    describe(
                        nullable_ref("RoleName"),
                        "Optional Role blueprint resolved at submission time.",
                    ),
                ),
                (
                    "handle",
                    describe(
                        nullable_ref("TaskHandle"),
                        "Optional stable per-Space handle across non-terminal Tasks.",
                    ),
                ),
            ],
        ),
        "Immutable client-supplied Task definition; the Hub owns identity, status, and timestamps.",
    )
}

fn task_routing_update() -> Node {
    describe(
        object(
            &[],
            &[
                ("requiredCapabilities", array_of(string_schema())),
                (
                    "preferredWorkerId",
                    describe(
                        nullable_ref("WorkerId"),
                        "Omit to leave unchanged, send `null` to clear, or send a Worker ID to set.",
                    ),
                ),
                (
                    "preferredExecutorKind",
                    describe(
                        nullable_ref("ExecutorKind"),
                        "Omit to leave unchanged, send `null` to clear, or send a kind to set.",
                    ),
                ),
                (
                    "preferredExecutorName",
                    describe(
                        nullable_string(),
                        "Omit to leave unchanged, send `null` to clear, or send an ACP instance alias to set.",
                    ),
                ),
            ],
        ),
        "Partial routing edit on an unclaimed Task; omitted fields retain their stored values.",
    )
}

fn task_execution_update() -> Node {
    describe(
        object(
            &[],
            &[
                (
                    "preferredModel",
                    describe(
                        nullable_string(),
                        "Omit to leave unchanged, send `null` to clear, or send a model name to set.",
                    ),
                ),
                (
                    "timeoutSeconds",
                    describe(
                        nullable_uint64(),
                        "Omit to leave unchanged, send `null` to clear, or send seconds to set.",
                    ),
                ),
                ("completionPolicy", ref_("CompletionPolicy")),
                ("parameters", map_of(json_value())),
            ],
        ),
        "Partial execution edit on an unclaimed Task; omitted fields retain their stored values.",
    )
}

fn pending_task_update() -> Node {
    describe(
        object(
            &[],
            &[
                ("dependencies", array_of(ref_("Dependency"))),
                ("spaceId", ref_("SpaceId")),
                (
                    "priority",
                    describe(
                        ref_("TaskPriority"),
                        "Claim ordering priority; omitted means unchanged.",
                    ),
                ),
                ("tags", array_of(string_schema())),
                ("title", string_schema()),
                ("prompt", string_schema()),
                (
                    "input",
                    describe(
                        json_value(),
                        "Omit to leave unchanged, send `null` to clear, or send a JSON value to set.",
                    ),
                ),
                (
                    "expectedOutput",
                    describe(
                        json_value(),
                        "Omit to leave unchanged, send `null` to clear, or send a JSON value to set.",
                    ),
                ),
                ("externalReferences", array_of(string_schema())),
                ("routing", ref_("TaskRoutingUpdate")),
                ("execution", ref_("TaskExecutionUpdate")),
                ("metadata", map_of(json_value())),
                (
                    "handle",
                    describe(
                        nullable_ref("TaskHandle"),
                        "Omit to leave unchanged, send `null` to clear, or send a handle to set.",
                    ),
                ),
            ],
        ),
        "Partial edit of an unclaimed Task; immutable fields such as `kind`, `clientRef`, `parentTaskId`, and `sourceTaskId` are rejected.",
    )
}

fn task_receipt() -> Node {
    object(
        &["id", "status", "ownerWorkerId"],
        &[
            ("id", ref_("TaskId")),
            (
                "status",
                describe(
                    nullable_ref("TaskStatus"),
                    "Current status; `null` for a coordination Task.",
                ),
            ),
            (
                "ownerWorkerId",
                describe(
                    nullable_ref("WorkerId"),
                    "Stored owner; `null` when unowned or submitted by Admin.",
                ),
            ),
        ],
    )
}

fn submit_task_response() -> Node {
    object(
        &["task", "eligible"],
        &[
            ("task", ref_("TaskReceipt")),
            (
                "eligible",
                describe(
                    boolean_schema(),
                    "`true` when every prerequisite was already satisfied and the Task is `queued`.",
                ),
            ),
        ],
    )
}

fn trigger_task_response() -> Node {
    object(
        &["taskId", "status"],
        &[
            ("taskId", ref_("TaskId")),
            (
                "status",
                describe(
                    ref_("TaskStatus"),
                    "`queued` when readiness was satisfied, otherwise `held`.",
                ),
            ),
        ],
    )
}

fn cancel_task_request() -> Node {
    describe(
        object(
            &[],
            &[(
                "reason",
                describe(
                    nullable_string(),
                    "Optional cancellation reason, at most 4 KiB when supplied.",
                ),
            )],
        ),
        "Optional cancellation reason.",
    )
}

fn execution_task_state() -> Node {
    describe(
        object(
            &["kind", "status"],
            &[
                ("kind", tagged_const("execution")),
                ("status", ref_("TaskStatus")),
            ],
        ),
        "Execution Task state: `kind` is `execution` and `status` is one of the ten execution statuses.",
    )
}

fn coordination_task_state() -> Node {
    describe(
        object(
            &["kind", "status"],
            &[
                ("kind", tagged_const("coordination")),
                ("status", ref_("CoordinationState")),
            ],
        ),
        "Coordination Task state: `kind` is `coordination` and `status` is `pending`, `active`, or `finished`.",
    )
}

fn task_state() -> Node {
    describe(
        tagged_union(
            "kind",
            &[
                ("execution", "ExecutionTaskState"),
                ("coordination", "CoordinationTaskState"),
            ],
        ),
        "Flattened Task state: `kind` and `status` appear together on Task records and summaries.",
    )
}

fn subtree_counts() -> Node {
    let counts = [
        "total",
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
    ];
    object(
        &counts,
        &counts
            .iter()
            .map(|name| (*name, uint64()))
            .collect::<Vec<_>>(),
    )
}

fn blocking_dependency() -> Node {
    object(
        &["taskId", "status", "condition"],
        &[
            ("taskId", ref_("TaskId")),
            ("status", ref_("TaskStatus")),
            ("condition", ref_("DependencyCondition")),
        ],
    )
}

fn task_record() -> Node {
    describe(
        all_of(vec![
            ref_("TaskState"),
            object(
                &[
                    "id",
                    "rootTaskId",
                    "depth",
                    "ownerWorkerId",
                    "createdByWorkerId",
                    "createdAtMs",
                    "updatedAtMs",
                    "terminalAtMs",
                    "archivedAtMs",
                    "finishedAtMs",
                    "task",
                    "blockedBy",
                    "claimedWorkerId",
                    "slotId",
                    "executorKind",
                    "claimedAtMs",
                    "claimReleasedAtMs",
                    "workerOnline",
                    "controlAvailable",
                    "cancelState",
                    "cancelReason",
                    "lastRejectedRequestId",
                    "deliverable",
                    "rounds",
                    "activityCount",
                    "run",
                    "subtree",
                ],
                &[
                    ("id", ref_("TaskId")),
                    ("rootTaskId", ref_("TaskId")),
                    ("depth", uint32()),
                    ("ownerWorkerId", nullable_ref("WorkerId")),
                    ("createdByWorkerId", nullable_ref("WorkerId")),
                    ("createdAtMs", int64()),
                    ("updatedAtMs", int64()),
                    ("terminalAtMs", nullable_int64()),
                    ("archivedAtMs", nullable_int64()),
                    ("finishedAtMs", nullable_int64()),
                    ("failureDiagnostic", nullable_string()),
                    ("task", ref_("TaskDefinition")),
                    ("blockedBy", array_of(ref_("BlockingDependency"))),
                    ("claimedWorkerId", nullable_ref("WorkerId")),
                    ("slotId", nullable_ref("SlotId")),
                    ("executorKind", nullable_ref("ExecutorKind")),
                    ("claimedAtMs", nullable_int64()),
                    ("claimReleasedAtMs", nullable_int64()),
                    ("workerOnline", boolean_schema()),
                    ("controlAvailable", boolean_schema()),
                    ("cancelState", nullable_ref("CancelState")),
                    ("cancelReason", nullable_string()),
                    ("lastRejectedRequestId", nullable_string()),
                    ("deliverable", ref_("Deliverable")),
                    ("rounds", ref_("RoundStats")),
                    ("activityCount", uint64()),
                    ("run", nullable_ref("RunRecord")),
                    ("subtree", ref_("SubtreeCounts")),
                ],
            ),
        ]),
        "Authoritative Hub-owned Task record returned by full Task reads.",
    )
}

fn related_task_summary() -> Node {
    describe(
        all_of(vec![
            ref_("TaskState"),
            object(
                &[
                    "id",
                    "parentTaskId",
                    "depth",
                    "dependencies",
                    "blockedBy",
                    "title",
                ],
                &[
                    ("id", ref_("TaskId")),
                    ("parentTaskId", nullable_ref("TaskId")),
                    ("depth", uint32()),
                    ("dependencies", array_of(ref_("Dependency"))),
                    ("blockedBy", array_of(ref_("BlockingDependency"))),
                    ("title", string_schema()),
                ],
            ),
        ]),
        "Limited one-hop related-Task projection; never carries prompt, input, claim, Round data, Deliverable, run record, or Activity.",
    )
}

fn task_read_response() -> Node {
    one_of(vec![
        describe(
            object(
                &["task", "related", "relatedTruncated"],
                &[
                    ("task", ref_("TaskRecord")),
                    ("related", array_of(ref_("RelatedTaskSummary"))),
                    ("relatedTruncated", boolean_schema()),
                ],
            ),
            "Full read variant: the complete Task record plus its bounded one-hop related list.",
        ),
        describe(
            object(&["summary"], &[("summary", ref_("RelatedTaskSummary"))]),
            "Related read variant: a limited summary of one directly related Task.",
        ),
    ])
}

fn task_tree_response() -> Node {
    object(
        &[
            "rootTaskId",
            "tasks",
            "related",
            "relatedTruncated",
            "truncated",
        ],
        &[
            ("rootTaskId", ref_("TaskId")),
            ("tasks", array_of(ref_("TaskRecord"))),
            ("related", array_of(ref_("RelatedTaskSummary"))),
            ("relatedTruncated", boolean_schema()),
            ("truncated", boolean_schema()),
        ],
    )
}

fn task_list_response() -> Node {
    object(
        &["tasks", "totalTasks", "truncated", "nextCursor"],
        &[
            ("tasks", array_of(ref_("SnapshotTaskSummary"))),
            ("totalTasks", uint64()),
            ("truncated", boolean_schema()),
            (
                "nextCursor",
                describe(
                    nullable_string(),
                    "Opaque continuation cursor; `null` on the last page.",
                ),
            ),
        ],
    )
}

fn task_bundle_import_request() -> Node {
    describe(
        object(
            &["tasks"],
            &[(
                "tasks",
                describe(
                    array_of(ref_("TaskDefinition")),
                    "Up to 100 Task definitions; parent and dependency fields may name a bundle-local `clientRef`.",
                ),
            )],
        ),
        "Atomic Task Bundle import request.",
    )
}

fn task_bundle_import_response() -> Node {
    object(
        &["clientRefToTaskId", "tasks", "eligibleTaskIds"],
        &[
            ("clientRefToTaskId", map_of(ref_("TaskId"))),
            ("tasks", array_of(ref_("TaskReceipt"))),
            ("eligibleTaskIds", array_of(ref_("TaskId"))),
        ],
    )
}

fn stats_response() -> Node {
    object(
        &["generatedAtMs", "workers", "tasks", "totals", "queued"],
        &[
            ("generatedAtMs", int64()),
            ("workers", ref_("WorkerStats")),
            ("tasks", ref_("TaskStatusCounts")),
            ("totals", ref_("StatsTotals")),
            ("queued", ref_("QueuedStats")),
        ],
    )
}

fn worker_stats() -> Node {
    object(
        &["online", "offline", "pendingApproval"],
        &[
            ("online", uint64()),
            ("offline", uint64()),
            ("pendingApproval", uint64()),
        ],
    )
}

fn task_status_counts() -> Node {
    let names = [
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
    ];
    object(
        &names,
        &names
            .iter()
            .map(|name| (*name, uint64()))
            .collect::<Vec<_>>(),
    )
}

fn stats_totals() -> Node {
    object(&["tasks"], &[("tasks", uint64())])
}

fn queued_stats() -> Node {
    object(
        &["count", "oldestQueuedForMs", "dependencyReady"],
        &[
            ("count", uint64()),
            (
                "oldestQueuedForMs",
                describe(
                    nullable_uint64(),
                    "Age of the oldest `queued` Task; `null` when none is queued.",
                ),
            ),
            ("dependencyReady", uint64()),
        ],
    )
}

fn usage_stats_response() -> Node {
    object(
        &[
            "generatedAtMs",
            "sinceMs",
            "spaceId",
            "tasks",
            "rounds",
            "tokens",
            "workers",
        ],
        &[
            ("generatedAtMs", int64()),
            ("sinceMs", nullable_int64()),
            ("spaceId", nullable_ref("SpaceId")),
            ("tasks", ref_("UsageTaskCounts")),
            ("rounds", ref_("UsageRoundAggregate")),
            ("tokens", ref_("TokenTotals")),
            ("workers", array_of(ref_("WorkerUsage"))),
        ],
    )
}

fn usage_task_counts() -> Node {
    object(
        &["total", "finished", "failed", "cancelled"],
        &[
            ("total", uint64()),
            ("finished", uint64()),
            ("failed", uint64()),
            ("cancelled", uint64()),
        ],
    )
}

fn usage_round_aggregate() -> Node {
    object(
        &[
            "total",
            "durationMs",
            "toolDurationMs",
            "toolCallCount",
            "toolErrorCount",
            "toolLatencyShare",
            "toolErrorRate",
        ],
        &[
            ("total", uint64()),
            ("durationMs", ref_("RoundDurationPercentiles")),
            ("toolDurationMs", nullable_uint64()),
            ("toolCallCount", nullable_uint64()),
            ("toolErrorCount", nullable_uint64()),
            ("toolLatencyShare", nullable_number()),
            ("toolErrorRate", nullable_number()),
        ],
    )
}

fn round_duration_percentiles() -> Node {
    object(
        &["median", "p90", "max"],
        &[
            ("median", nullable_uint64()),
            ("p90", nullable_uint64()),
            ("max", nullable_uint64()),
        ],
    )
}

fn token_totals() -> Node {
    object(
        &[
            "inputTokens",
            "outputTokens",
            "cacheReadTokens",
            "cacheWriteTokens",
            "reasoningTokens",
            "cacheHitRate",
        ],
        &[
            ("inputTokens", nullable_uint64()),
            ("outputTokens", nullable_uint64()),
            ("cacheReadTokens", nullable_uint64()),
            ("cacheWriteTokens", nullable_uint64()),
            ("reasoningTokens", nullable_uint64()),
            ("cacheHitRate", nullable_number()),
        ],
    )
}

fn worker_usage() -> Node {
    object(
        &["workerId", "tasks", "tokens"],
        &[
            ("workerId", ref_("WorkerId")),
            ("tasks", uint64()),
            ("tokens", ref_("TokenTotals")),
        ],
    )
}

fn usage() -> Node {
    object(
        &[
            "inputTokens",
            "outputTokens",
            "cacheReadTokens",
            "cacheWriteTokens",
            "reasoningTokens",
        ],
        &[
            ("inputTokens", nullable_uint64()),
            ("outputTokens", nullable_uint64()),
            ("cacheReadTokens", nullable_uint64()),
            ("cacheWriteTokens", nullable_uint64()),
            ("reasoningTokens", nullable_uint64()),
        ],
    )
}

fn run_record() -> Node {
    object(
        &[
            "executorKind",
            "model",
            "sessionId",
            "startedAtMs",
            "endedAtMs",
        ],
        &[
            ("executorKind", ref_("ExecutorKind")),
            ("model", nullable_string()),
            ("sessionId", nullable_string()),
            ("startedAtMs", nullable_int64()),
            ("endedAtMs", nullable_int64()),
            ("endOutcome", ref_("RunEndOutcome")),
        ],
    )
}

fn round_stats() -> Node {
    object(
        &[
            "current",
            "observed",
            "settled",
            "completedSteps",
            "knownSteps",
            "activeMs",
            "usage",
        ],
        &[
            ("current", nullable_uint32()),
            ("observed", uint32()),
            ("settled", uint32()),
            ("settledReceivedAtMs", int64()),
            ("completedSteps", uint64()),
            ("knownSteps", uint64()),
            ("activeMs", uint64()),
            ("usage", nullable_ref("Usage")),
        ],
    )
}

fn round_summary() -> Node {
    object(
        &[
            "taskId",
            "number",
            "startedAtMs",
            "endedAtMs",
            "reason",
            "requestId",
            "usage",
            "completedSteps",
            "knownSteps",
            "hasResult",
        ],
        &[
            ("taskId", ref_("TaskId")),
            ("number", uint32()),
            ("startedAtMs", int64()),
            ("endedAtMs", nullable_int64()),
            ("settledReceivedAtMs", int64()),
            ("reason", nullable_ref("RoundEndReason")),
            ("requestId", nullable_string()),
            ("usage", nullable_ref("Usage")),
            ("toolDurationMs", uint64()),
            ("toolCallCount", uint64()),
            ("toolErrorCount", uint64()),
            ("completedSteps", uint64()),
            ("knownSteps", uint64()),
            ("hasResult", boolean_schema()),
        ],
    )
}

fn round_detail() -> Node {
    describe(
        all_of(vec![
            ref_("RoundSummary"),
            object(
                &["progress", "result"],
                &[
                    ("progress", nullable_array_of(ref_("ProgressStep"))),
                    ("result", nullable_string()),
                ],
            ),
        ]),
        "RoundSummary flattened together with the Round's latest Progress and final output text.",
    )
}

fn round_page() -> Node {
    object(
        &["rounds", "nextAfter"],
        &[
            ("rounds", array_of(ref_("RoundSummary"))),
            ("nextAfter", nullable_uint32()),
        ],
    )
}

fn round_result_report() -> Node {
    object(
        &["observedAtMs"],
        &[
            ("observedAtMs", int64()),
            (
                "text",
                describe(string_schema(), "Round final output text."),
            ),
            ("usage", ref_("Usage")),
            ("toolDurationMs", uint64()),
            ("toolCallCount", uint64()),
            ("toolErrorCount", uint64()),
        ],
    )
}

fn round_result_receipt() -> Node {
    object(
        &["taskId", "roundNumber", "duplicate"],
        &[
            ("taskId", ref_("TaskId")),
            ("roundNumber", uint32()),
            ("duplicate", boolean_schema()),
        ],
    )
}
