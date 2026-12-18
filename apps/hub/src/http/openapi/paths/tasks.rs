//! Task coordination, reads, control, Rounds, Activity, and archive operations.

use super::super::schema::{ref_, string_schema, uint32, uint64, with_minimum};
use super::{integer_bounds, op, route};
use crate::http::openapi::yaml::Node;

pub(super) fn operations() -> Vec<(&'static str, &'static str, Node)> {
    vec![
        route(
            "/v1/tasks",
            "GET",
            op("listTasks", "Tasks", "List Task summaries")
                .description(
                    "Bounded newest-first Task summaries with filters and opaque keyset pagination. Owner/Admin see every Task; a Worker credential sees only Tasks in Spaces it may read.",
                )
                .query(
                    "limit",
                    "Page size, 1-2000 (default 500). Out-of-range values are `400 InvalidInput` and are never clamped.",
                    integer_bounds(1, 2_000, Some(500)),
                )
                .query(
                    "status",
                    "Optional execution status filter; a status-filtered page never contains a coordination Task.",
                    ref_("TaskStatus"),
                )
                .query(
                    "parentTaskId",
                    "Optional direct parent Task filter.",
                    ref_("TaskId"),
                )
                .query(
                    "spaceId",
                    "Optional exact Space filter.",
                    ref_("SpaceId"),
                )
                .query(
                    "claimedWorkerId",
                    "Optional current claiming Worker filter.",
                    ref_("WorkerId"),
                )
                .query(
                    "ownerWorkerId",
                    "Optional stored owner Worker filter.",
                    ref_("WorkerId"),
                )
                .query(
                    "archived",
                    "Archive filter: `include` (default), `exclude`, or `only`.",
                    ref_("TaskArchiveFilter"),
                )
                .query(
                    "cursor",
                    "Opaque `nextCursor` returned by a previous page.",
                    string_schema(),
                )
                .ok("TaskListResponse")
                .errors(&[400, 401, 403, 408, 500, 503]),
        ),
        route(
            "/v1/tasks",
            "POST",
            op("createTask", "Tasks", "Submit one Task")
                .description(
                    "Create and authorize one Task from a `TaskDefinition` (`Idempotency-Key` required). An optional `role` is resolved at submit time into an ordinary immutable snapshot. Returns `201` with the commit receipt and readines flag.",
                )
                .idempotency()
                .json_body("TaskDefinition")
                .created("SubmitTaskResponse")
                .errors(&[400, 401, 403, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/tasks/drafts",
            "POST",
            op("createTaskDraft", "Tasks", "Capture one draft Task")
                .description(
                    "Create one `draft` Task without authorizing execution (`Idempotency-Key` required). `title` is required while `prompt` may remain blank until manual trigger. Returns `201` with a `TaskReceipt`.",
                )
                .idempotency()
                .json_body("TaskDefinition")
                .created("TaskReceipt")
                .errors(&[400, 401, 403, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/tasks/:id",
            "GET",
            op("getTask", "Tasks", "Read one Task")
                .description(
                    "Read one Task in full or as a limited related-Task summary. Owner/Admin may read any Task; a Worker may read its claimed Task or a Task in a Space it may read, subject to concealment as `404`.",
                )
                .path(
                    "id",
                    "Canonical Task identifier.",
                    ref_("TaskId"),
                )
                .ok("TaskReadResponse")
                .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/tasks/:id",
            "PATCH",
            op("updateTask", "Tasks", "Partially edit an unclaimed Task")
                .description(
                    "Apply a partial pending edit to mutable `TaskDefinition` fields or dependencies on an unclaimed Task (`Idempotency-Key` required), merged inside the Hub transaction. Returns the commit `TaskReceipt`; immutable fields are rejected with `400 InvalidInput`.",
                )
                .idempotency()
                .path("id", "Canonical Task identifier.", ref_("TaskId"))
                .json_body("PendingTaskUpdate")
                .ok("TaskReceipt")
                .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/tasks/:id/tree",
            "GET",
            op("getTaskTree", "Tasks", "Read a bounded Task tree")
                .description(
                    "Read the anchor Task plus up to a bounded traversal in `direction` from `maxDepth` and `limit`. A Worker-scoped read returns only the anchor Task and its fixed one-hop related page, and rejects traversal parameters with `400 InvalidInput`.",
                )
                .path("id", "Canonical anchor Task identifier.", ref_("TaskId"))
                .query(
                    "direction",
                    "Traversal direction: `descendants` (default) or `ancestors`.",
                    ref_("TaskTreeDirection"),
                )
                .query(
                    "maxDepth",
                    "Traversal depth, 1-5 (default 5).",
                    integer_bounds(1, 5, Some(5)),
                )
                .query(
                    "limit",
                    "Page size, 1-500 (default 200).",
                    integer_bounds(1, 500, Some(200)),
                )
                .ok("TaskTreeResponse")
                .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/tasks/:id/trigger",
            "POST",
            op("triggerTask", "Tasks", "Manually release a draft Task")
                .description(
                    "Validate and release an existing `draft` Task under its existing ID (`Idempotency-Key` required). Returns `queued` when all dependency conditions are satisfied, otherwise `held`.",
                )
                .idempotency()
                .path("id", "Canonical draft Task identifier.", ref_("TaskId"))
                .json_body("TriggerTaskRequest")
                .ok("TriggerTaskResponse")
                .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/tasks/:id/cancel",
            "POST",
            op("cancelTask", "Tasks", "Cancel a non-terminal Task")
                .description(
                    "Cancel any non-terminal execution Task (`Idempotency-Key` required); a coordination Task is `409 InvalidTransition`. The optional `reason` is bounded to 4 KiB. Returns the commit `TaskReceipt`.",
                )
                .idempotency()
                .path("id", "Canonical Task identifier.", ref_("TaskId"))
                .json_body("CancelTaskRequest")
                .ok("TaskReceipt")
                .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/tasks/:id/owner",
            "POST",
            op("takeTaskOwnership", "Tasks", "Take ownership of a Task")
                .description(
                    "Unconditionally take ownership of a Task (`Idempotency-Key` required) and emit `task.owner_changed`. Returns the commit `TaskReceipt`.",
                )
                .idempotency()
                .path("id", "Canonical Task identifier.", ref_("TaskId"))
                .json_body("TakeOwnershipRequest")
                .ok("TaskReceipt")
                .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/tasks/:id/control",
            "POST",
            op("controlTask", "Tasks", "Relay live Task control")
                .description(
                    "Append, Interrupt, or Close a live native execution through the claiming Worker. Requires Admin, the claiming Worker, or a Worker with `collaborate` on the Task's Space. The body carries `requestId`; no `Idempotency-Key` header is used. Invalid Interrupt states return `409 InvalidTransition`.",
                )
                .path("id", "Canonical Task identifier.", ref_("TaskId"))
                .json_body("TaskControlRequest")
                .ok("TaskControlReply")
                .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/tasks/:id/eligibility",
            "GET",
            op(
                "getTaskEligibility",
                "Tasks",
                "Read Task eligibility diagnostics",
            )
            .description(
                "Owner/Admin may inspect any Task; a Worker may inspect its claimed Task or a readable Space Task. Returns claimability and advisory diagnostics that never reserve a Worker or Slot.",
            )
            .path("id", "Canonical Task identifier.", ref_("TaskId"))
            .ok("TaskEligibility")
            .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/tasks/:id/activity",
            "GET",
            op("getTaskActivity", "Tasks", "Read Task Activity")
                .description(
                    "Read one bounded page of Task Activity items in sequence order. `round` is rejected with `400 InvalidInput`; read Rounds through the Round routes.",
                )
                .path("id", "Canonical Task identifier.", ref_("TaskId"))
                .query(
                    "after",
                    "Return Activity items strictly after this sequence number.",
                    uint64(),
                )
                .query(
                    "limit",
                    "Page size, 1-1000 (default 200).",
                    integer_bounds(1, 1_000, Some(200)),
                )
                .ok("ActivityPage")
                .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/tasks/:id/rounds",
            "GET",
            op("listTaskRounds", "Tasks", "List Task Rounds")
                .description(
                    "Read one bounded page of Rounds in ascending number order. Owner/Admin may read any Task; a Worker may read the claiming Worker's Task or a Task in a Space it may read.",
                )
                .path("id", "Canonical Task identifier.", ref_("TaskId"))
                .query(
                    "after",
                    "Return Rounds with a number strictly after this positive Round number.",
                    with_minimum(uint32(), 1),
                )
                .query(
                    "limit",
                    "Page size, 1-100 (default 20).",
                    integer_bounds(1, 100, Some(20)),
                )
                .ok("RoundPage")
                .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/tasks/:id/rounds/:number",
            "GET",
            op("getTaskRound", "Tasks", "Read one Round")
                .description(
                    "Read one Round's summary together with its latest Progress and final output text. The Round number must be positive.",
                )
                .path("id", "Canonical Task identifier.", ref_("TaskId"))
                .path(
                    "number",
                    "Positive Task-local Round number starting at 1.",
                    with_minimum(uint32(), 1),
                )
                .ok("RoundDetail")
                .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/tasks/:id/archive",
            "GET",
            op("downloadTaskArchive", "Tasks", "Download the raw Task archive")
                .description(
                    "Download the exact uncompressed Harness stdout bytes for a Task. Requires the full Task read rule; an absent, unconfirmed, expired, or corrupt archive is concealed as `404`.",
                )
                .path("id", "Canonical Task identifier.", ref_("TaskId"))
                .ok_binary(
                    "The exact uncompressed Harness stdout bytes.",
                    vec![
                        (
                            "Content-Length",
                            "Uncompressed byte length of the archive.",
                            uint64(),
                        ),
                        (
                            "ETag",
                            "Quoted lowercase SHA-256 of the uncompressed bytes.",
                            string_schema(),
                        ),
                    ],
                )
                .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/tasks/:id/deliverable/artifacts/:artifact_id",
            "GET",
            op(
                "downloadTaskArtifact",
                "Tasks",
                "Download one confirmed Artifact",
            )
            .description(
                "Download one confirmed Artifact as an attachment under the full Task read rule. An absent, unconfirmed, or unverifiable Artifact is concealed as `404`.",
            )
            .path("id", "Canonical Task identifier.", ref_("TaskId"))
            .path(
                "artifact_id",
                "Artifact identifier.",
                ref_("ArtifactId"),
            )
            .ok_binary(
                "The exact confirmed Artifact bytes.",
                vec![
                    (
                        "Content-Length",
                        "Byte length of the Artifact.",
                        uint64(),
                    ),
                    (
                        "Content-Disposition",
                        "Attachment header with the sanitized display filename.",
                        string_schema(),
                    ),
                    (
                        "ETag",
                        "Quoted lowercase SHA-256 of the Artifact bytes.",
                        string_schema(),
                    ),
                ],
            )
            .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/task-bundles/import",
            "POST",
            op("importTaskBundle", "Tasks", "Import a Task bundle")
                .description(
                    "Atomically submit up to 100 Tasks with bundle-local `clientRef` resolution (`Idempotency-Key` required). Returns receipts in input order plus `eligibleTaskIds` and `clientRefToTaskId`.",
                )
                .idempotency()
                .json_body("TaskBundleImportRequest")
                .created("TaskBundleImportResponse")
                .errors(&[400, 401, 403, 408, 409, 413, 500, 503]),
        ),
    ]
}
