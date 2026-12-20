//! Worker inventory, metrics, fleet reads, pairing, approval, and Admin credentials schemas.

use super::super::yaml::Node;
use super::{
    all_of, array_of, boolean_schema, closed, describe, int64, json_value, named, nullable_boolean,
    nullable_number, nullable_ref, nullable_string, nullable_uint64, object, ref_, string_schema,
    uint32, uint64, with_minimum, Schema,
};

pub fn schemas() -> Vec<Schema> {
    vec![
        named("ExecutorInventory", executor_inventory()),
        named("WorkerInventory", worker_inventory()),
        named("CpuMetrics", cpu_metrics()),
        named("MemoryMetrics", memory_metrics()),
        named("DiskMetrics", disk_metrics()),
        named("WorkerMetricSample", worker_metric_sample()),
        named("WorkerMetricSampleRecord", worker_metric_sample_record()),
        named("WorkerMetricsSummary", worker_metrics_summary()),
        named("SnapshotWorker", snapshot_worker()),
        named("SnapshotTaskSummary", snapshot_task_summary()),
        named("GlobalSnapshot", global_snapshot()),
        named("HubEventEnvelope", hub_event_envelope()),
        named("HubStreamEvent", hub_stream_event()),
        named("WorkerListResponse", worker_list_response()),
        named("WorkerDetailView", worker_detail_view()),
        named("WorkerCredentials", worker_credentials()),
        named("PairWorkerRequest", pair_worker_request()),
        named("HealthResponse", health_response()),
        named(
            "CreateEnrollmentCodeRequest",
            create_enrollment_code_request(),
        ),
        named(
            "CreateEnrollmentCodeResponse",
            create_enrollment_code_response(),
        ),
        named("ClaimContextSnapshot", claim_context_snapshot()),
        named("ClaimNextRequest", claim_next_request()),
        named("ClaimTaskRequest", claim_task_request()),
        named("ClaimTaskResponse", claim_task_response()),
        named("EligibilityDiagnostics", eligibility_diagnostics()),
        named("TaskEligibility", task_eligibility()),
        named("WorkerUpdateRequest", worker_update_request()),
        named("WorkerUpdateResponse", worker_update_response()),
        named("SecurityTrustSettings", security_trust_settings()),
        named(
            "UpdateSecurityTrustRequest",
            update_security_trust_request(),
        ),
        named("AdminCredentialSummary", admin_credential_summary()),
        named(
            "AdminCredentialListResponse",
            admin_credential_list_response(),
        ),
        named(
            "IssueAdminCredentialResponse",
            issue_admin_credential_response(),
        ),
        named(
            "RotateWebAdminTokenResponse",
            rotate_web_admin_token_response(),
        ),
    ]
}

fn executor_inventory() -> Node {
    object(
        &["kind", "models"],
        &[
            ("kind", ref_("ExecutorKind")),
            (
                "name",
                describe(
                    nullable_string(),
                    "Optional alias of a named `acp` Executor instance; omitted for unnamed and non-ACP Executors.",
                ),
            ),
            ("models", array_of(string_schema())),
        ],
    )
}

fn worker_inventory() -> Node {
    object(
        &["slots", "capabilities", "executors", "osFamily"],
        &[
            ("slots", with_minimum(uint32(), 0)),
            ("capabilities", array_of(ref_("CapabilityName"))),
            ("executors", array_of(ref_("ExecutorInventory"))),
            ("osFamily", nullable_ref("OsFamily")),
        ],
    )
}

fn cpu_metrics() -> Node {
    object(
        &["usageCores", "capacityCores"],
        &[
            ("usageCores", nullable_number()),
            ("capacityCores", nullable_number()),
        ],
    )
}

fn memory_metrics() -> Node {
    object(
        &["usedBytes", "capacityBytes"],
        &[
            ("usedBytes", nullable_uint64()),
            ("capacityBytes", nullable_uint64()),
        ],
    )
}

fn disk_metrics() -> Node {
    object(
        &[
            "totalBytes",
            "availableBytes",
            "readBytesPerSecond",
            "writeBytesPerSecond",
        ],
        &[
            ("totalBytes", nullable_uint64()),
            ("availableBytes", nullable_uint64()),
            ("readBytesPerSecond", nullable_number()),
            ("writeBytesPerSecond", nullable_number()),
        ],
    )
}

fn worker_metric_sample() -> Node {
    object(
        &[
            "sampleSeq",
            "sampledAtMs",
            "intervalMs",
            "scope",
            "cpu",
            "memory",
            "disk",
        ],
        &[
            ("sampleSeq", uint64()),
            ("sampledAtMs", int64()),
            ("intervalMs", uint64()),
            ("scope", ref_("MetricScope")),
            ("cpu", ref_("CpuMetrics")),
            ("memory", ref_("MemoryMetrics")),
            ("disk", ref_("DiskMetrics")),
        ],
    )
}

fn worker_metric_sample_record() -> Node {
    all_of(vec![
        ref_("WorkerMetricSample"),
        object(&["acceptedAtMs"], &[("acceptedAtMs", int64())]),
    ])
}

fn worker_metrics_summary() -> Node {
    object(
        &["latest", "freshness"],
        &[
            ("latest", nullable_ref("WorkerMetricSampleRecord")),
            ("freshness", ref_("MetricsFreshness")),
        ],
    )
}

fn snapshot_worker() -> Node {
    object(
        &[
            "workerId",
            "online",
            "revoked",
            "approval",
            "permissionTier",
            "draining",
            "lastSeenAtMs",
            "activeTasks",
            "inventory",
            "unknownCapabilities",
            "name",
            "metrics",
        ],
        &[
            ("workerId", ref_("WorkerId")),
            ("online", boolean_schema()),
            ("revoked", boolean_schema()),
            ("approval", ref_("WorkerApprovalStatus")),
            ("permissionTier", ref_("PermissionTier")),
            ("draining", boolean_schema()),
            ("lastSeenAtMs", nullable_uint64()),
            ("activeTasks", uint64()),
            ("inventory", nullable_ref("WorkerInventory")),
            ("unknownCapabilities", array_of(string_schema())),
            ("name", nullable_string()),
            ("metrics", ref_("WorkerMetricsSummary")),
        ],
    )
}

fn snapshot_task_summary() -> Node {
    describe(
        all_of(vec![
            ref_("TaskState"),
            object(
                &[
                    "id",
                    "parentTaskId",
                    "rootTaskId",
                    "depth",
                    "sourceTaskId",
                    "dependencies",
                    "blockedBy",
                    "spaceId",
                    "priority",
                    "title",
                    "createdAtMs",
                    "updatedAtMs",
                    "finishedAtMs",
                    "archivedAtMs",
                    "claimedWorkerId",
                    "slotId",
                    "executorKind",
                    "claimReleasedAtMs",
                    "workerOnline",
                    "controlAvailable",
                    "cancelState",
                    "rounds",
                    "activityCount",
                    "subtree",
                ],
                &[
                    ("id", ref_("TaskId")),
                    ("parentTaskId", nullable_ref("TaskId")),
                    ("rootTaskId", ref_("TaskId")),
                    ("depth", uint32()),
                    ("sourceTaskId", nullable_ref("TaskId")),
                    ("dependencies", array_of(ref_("Dependency"))),
                    ("blockedBy", array_of(ref_("BlockingDependency"))),
                    ("spaceId", ref_("SpaceId")),
                    ("priority", ref_("TaskPriority")),
                    ("title", string_schema()),
                    ("createdAtMs", int64()),
                    ("updatedAtMs", int64()),
                    ("finishedAtMs", nullable_uint64()),
                    ("archivedAtMs", nullable_uint64()),
                    ("claimedWorkerId", nullable_ref("WorkerId")),
                    ("slotId", nullable_ref("SlotId")),
                    ("executorKind", nullable_ref("ExecutorKind")),
                    ("claimReleasedAtMs", nullable_uint64()),
                    ("workerOnline", boolean_schema()),
                    ("controlAvailable", boolean_schema()),
                    ("cancelState", nullable_ref("CancelState")),
                    ("rounds", ref_("RoundStats")),
                    ("activityCount", uint64()),
                    ("subtree", ref_("SubtreeCounts")),
                ],
            ),
        ]),
        "Bounded Task read-model summary used by Task lists and the Global Snapshot.",
    )
}

fn global_snapshot() -> Node {
    object(
        &[
            "generatedAtMs",
            "tasksTruncated",
            "totalTasks",
            "workers",
            "tasks",
        ],
        &[
            ("generatedAtMs", int64()),
            ("tasksTruncated", boolean_schema()),
            ("totalTasks", uint64()),
            ("workers", array_of(ref_("SnapshotWorker"))),
            ("tasks", array_of(ref_("SnapshotTaskSummary"))),
        ],
    )
}

fn hub_event_envelope() -> Node {
    object(
        &["kind", "createdAtMs", "payload"],
        &[
            (
                "kind",
                describe(
                    string_schema(),
                    "Event kind such as `task.created`, `task.updated`, `task.finished`, `task.owner_changed`, `inbox.changed`, `space.changed`, `schedule.changed`, `worker.updated`, or `capability.changed`.",
                ),
            ),
            ("createdAtMs", int64()),
            (
                "payload",
                describe(
                    json_value(),
                    "Event payload; its object shape is selected by `kind` and owned by `docs/architecture/hub-api.md`.",
                ),
            ),
        ],
    )
}

fn hub_stream_event() -> Node {
    all_of(vec![
        ref_("HubEventEnvelope"),
        object(
            &["eventSeq", "epochId"],
            &[
                (
                    "eventSeq",
                    describe(
                        uint64(),
                        "Hub-process-monotonic event sequence; `0` before the first event in an epoch.",
                    ),
                ),
                (
                    "epochId",
                    describe(
                        string_schema(),
                        "Opaque identifier for the current Hub process epoch; changes on Hub restart.",
                    ),
                ),
            ],
        ),
    ])
}

fn worker_list_response() -> Node {
    object(
        &["workers"],
        &[("workers", array_of(ref_("SnapshotWorker")))],
    )
}

fn worker_detail_view() -> Node {
    object(
        &["worker", "claimableTaskIds"],
        &[
            ("worker", ref_("SnapshotWorker")),
            ("createdAtMs", int64()),
            ("rotatedAtMs", int64()),
            ("claimableTaskIds", array_of(ref_("TaskId"))),
        ],
    )
}

fn worker_credentials() -> Node {
    object(
        &["workerId", "credential"],
        &[
            ("workerId", ref_("WorkerId")),
            (
                "credential",
                describe(
                    string_schema(),
                    "Opaque Worker bearer credential; returned only by pairing or rotation.",
                ),
            ),
        ],
    )
}

fn pair_worker_request() -> Node {
    object(
        &["enrollmentCode"],
        &[
            ("enrollmentCode", string_schema()),
            ("workerId", nullable_ref("WorkerId")),
        ],
    )
}

fn health_response() -> Node {
    object(
        &["status"],
        &[(
            "status",
            describe(
                string_schema(),
                "Liveness marker; `ok` when the Hub is serving.",
            ),
        )],
    )
}

fn create_enrollment_code_request() -> Node {
    object(
        &[],
        &[
            ("ttlSeconds", nullable_uint64()),
            ("suggestedWorkerId", nullable_ref("WorkerId")),
        ],
    )
}

fn create_enrollment_code_response() -> Node {
    object(
        &["enrollmentCode", "expiresAtMs", "suggestedWorkerId"],
        &[
            ("enrollmentCode", string_schema()),
            ("expiresAtMs", int64()),
            ("suggestedWorkerId", nullable_ref("WorkerId")),
        ],
    )
}

fn claim_context_snapshot() -> Node {
    object(
        &[
            "spaceId",
            "workerId",
            "hubPrompt",
            "spacePrompt",
            "workerPrompt",
        ],
        &[
            ("spaceId", ref_("SpaceId")),
            ("workerId", ref_("WorkerId")),
            ("hubPrompt", nullable_string()),
            ("spacePrompt", nullable_string()),
            ("workerPrompt", nullable_string()),
        ],
    )
}

fn claim_task_request() -> Node {
    closed(object(
        &["taskId"],
        &[
            ("taskId", ref_("TaskId")),
            ("slotId", ref_("SlotId")),
            ("executorKind", nullable_ref("ExecutorKind")),
            ("capabilities", array_of(ref_("CapabilityName"))),
        ],
    ))
}

fn claim_next_request() -> Node {
    closed(object(
        &[],
        &[
            ("slotId", nullable_ref("SlotId")),
            ("executorKind", nullable_ref("ExecutorKind")),
            ("capabilities", array_of(ref_("CapabilityName"))),
        ],
    ))
}

fn claim_task_response() -> Node {
    object(
        &["taskId", "slotId", "executorKind", "task", "context"],
        &[
            ("taskId", ref_("TaskId")),
            ("slotId", ref_("SlotId")),
            ("executorKind", ref_("ExecutorKind")),
            ("task", ref_("TaskDefinition")),
            ("context", ref_("ClaimContextSnapshot")),
        ],
    )
}

fn eligibility_diagnostics() -> Node {
    object(
        &[
            "onlineEligibleWorkerCount",
            "missingCapabilities",
            "workerWithPreferredExecutorKindOnline",
            "queuedForMs",
        ],
        &[
            ("onlineEligibleWorkerCount", uint64()),
            ("missingCapabilities", array_of(ref_("CapabilityName"))),
            ("workerWithPreferredExecutorKindOnline", nullable_boolean()),
            ("queuedForMs", nullable_uint64()),
        ],
    )
}

fn task_eligibility() -> Node {
    object(
        &["taskId", "claimable", "blockedBy", "diagnostics"],
        &[
            ("taskId", ref_("TaskId")),
            ("claimable", boolean_schema()),
            ("blockedBy", array_of(ref_("BlockingDependency"))),
            ("diagnostics", ref_("EligibilityDiagnostics")),
        ],
    )
}

fn worker_update_request() -> Node {
    object(
        &[],
        &[
            ("permissionTier", ref_("PermissionTier")),
            ("name", string_schema()),
            ("draining", boolean_schema()),
        ],
    )
}

fn worker_update_response() -> Node {
    object(
        &["workerId", "permissionTier", "name", "draining"],
        &[
            ("workerId", ref_("WorkerId")),
            ("permissionTier", ref_("PermissionTier")),
            ("name", nullable_string()),
            ("draining", boolean_schema()),
        ],
    )
}

fn security_trust_settings() -> Node {
    object(
        &["requireWorkerApproval"],
        &[("requireWorkerApproval", boolean_schema())],
    )
}

fn update_security_trust_request() -> Node {
    object(&[], &[("requireWorkerApproval", boolean_schema())])
}

fn admin_credential_summary() -> Node {
    object(
        &["credentialId", "createdAtMs"],
        &[
            ("credentialId", ref_("AdminCredentialId")),
            ("createdAtMs", int64()),
        ],
    )
}

fn admin_credential_list_response() -> Node {
    object(
        &["credentials"],
        &[
            ("credentials", array_of(ref_("AdminCredentialSummary"))),
            ("currentCredentialId", ref_("AdminCredentialId")),
        ],
    )
}

fn issue_admin_credential_response() -> Node {
    object(
        &["credentialId", "credential"],
        &[
            ("credentialId", ref_("AdminCredentialId")),
            (
                "credential",
                describe(
                    string_schema(),
                    "New Admin CLI bearer credential; returned once.",
                ),
            ),
        ],
    )
}

fn rotate_web_admin_token_response() -> Node {
    object(
        &["webAdminToken"],
        &[(
            "webAdminToken",
            describe(
                string_schema(),
                "New shared Web Admin Token; returned once.",
            ),
        )],
    )
}
