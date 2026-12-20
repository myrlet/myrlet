//! Worker pairing, connection, claims, reporting, deliverables, fleet administration,
//! enrollment codes, and Hub trust settings.

use super::super::schema::{
    closed, null_type, object, one_of, ref_, string_schema, uint64, with_minimum,
};
use super::{op, route};
use crate::http::openapi::yaml::Node;

pub(super) fn operations() -> Vec<(&'static str, &'static str, Node)> {
    vec![
        route(
            "/v1/worker/pair",
            "POST",
            op(
                "pairWorker",
                "Worker",
                "Redeem a one-time Worker pairing code",
            )
            .description(
                "Public one-time pairing exchange in one step. Redeems `enrollmentCode` for `{ workerId, credential }`; an invalid or expired code returns `401 Unauthorized`. The returned credential is shown once and stored only as its verifier.",
            )
            .public()
            .json_body("PairWorkerRequest")
            .ok("WorkerCredentials")
            .errors(&[400, 401, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/enrollment-codes",
            "POST",
            op(
                "createEnrollmentCode",
                "Workers",
                "Issue a one-time Worker pairing code",
            )
            .description(
                "Admin-only. Issue a short-lived one-time Worker pairing code with optional `ttlSeconds` and `suggestedWorkerId`; the response echoes the suggested ID as `null` when none was supplied.",
            )
            .json_body("CreateEnrollmentCodeRequest")
            .ok("CreateEnrollmentCodeResponse")
            .errors(&[400, 401, 403, 408, 413, 500, 503]),
        ),
        route(
            "/v1/worker/connect",
            "GET",
            op(
                "connectWorker",
                "Worker",
                "Open the Worker WebSocket session",
            )
            .description(
                "Authenticated Worker WebSocket upgrade endpoint. Requires a Worker bearer credential; the Admin principal is rejected with `401`. Standard WebSocket upgrade headers are required and the connection speaks the Worker WSS protocol.",
            )
            .bearer()
            .switching_protocols(
                "WebSocket upgrade accepted; subsequent frames follow the Worker WSS protocol.",
            )
            .errors(&[400, 401, 500]),
        ),
        route(
            "/v1/worker/claim",
            "POST",
            op("claimTask", "Worker", "Claim one queued Task or the next eligible Task")
                .description(
                    "Authenticated Worker credential, plus `Myrlet-Connection-Id` when the Worker has a live WSS connection. With `taskId` explicitly claims one `queued` Task for a local Slot (`ClaimTaskRequest`); omitting `taskId` claims the highest-priority eligible queued Task (`ClaimNextRequest`, same as `POST /v1/worker/claim-next`). A pull Worker with no reported inventory may supply claim-time `capabilities`, which also applies to explicit claims. The Hub rechecks eligibility and claim uniqueness atomically; a missing `collaborate` Space grant returns `403`, and a Context snapshot over budget returns `409 ContextSnapshotTooLarge` without claiming. When no Task is eligible the response is `200` with `{ \"claimed\": null }`.",
                )
                .bearer()
                .connection_id()
                .json_body_node(
                    "Explicit claim (`ClaimTaskRequest`) when `taskId` is present; otherwise claim-next (`ClaimNextRequest`).",
                    one_of(vec![ref_("ClaimTaskRequest"), ref_("ClaimNextRequest")]),
                )
                .ok_json_node(
                    "The claimed Task and Context, or `{ \"claimed\": null }` when no eligible Task is available.",
                    claim_response_schema(),
                )
                .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/worker/claim-next",
            "POST",
            op("claimNextTask", "Worker", "Claim the next eligible queued Task")
                .description(
                    "Authenticated Worker credential, plus `Myrlet-Connection-Id` when the Worker has a live WSS connection. Atomically claims the highest-priority eligible `queued` Task matching the Worker's capabilities and Space `collaborate` grants, returning the same `ClaimTaskResponse` (Task + claim-captured Context) as `POST /v1/worker/claim`; `{ \"claimed\": null }` is returned when no Task is eligible. A pull Worker with no reported inventory supplies optional `slotId` (default `slot-1`), `capabilities`, and `executorKind` (default `claude`). If this Worker's Slot already holds an active claimed Task (a lost-ack replay), that claim is returned instead of claiming another.",
                )
                .bearer()
                .connection_id()
                .json_body("ClaimNextRequest")
                .ok_json_node(
                    "The claimed Task and Context, or `{ \"claimed\": null }` when no eligible Task is available.",
                    claim_response_schema(),
                )
                .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/worker/tasks/:task_id/progress",
            "POST",
            op("reportProgress", "Worker", "Report latest Round Progress")
                .description(
                    "Authenticated claiming Worker credential, plus `Myrlet-Connection-Id` when the Worker has a live WSS connection. Record the latest-value Progress snapshot for one Round claimed by this Worker; stale `observedAtMs` stamps return `409 StaleObservation`.",
                )
                .bearer()
                .connection_id()
                .path("task_id", "Canonical Task identifier.", ref_("TaskId"))
                .json_body("ProgressReportRequest")
                .ok("ProgressReceipt")
                .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/worker/tasks/:task_id/lifecycle",
            "POST",
            op("reportLifecycle", "Worker", "Report one ordered lifecycle event")
                .description(
                    "Authenticated claiming Worker credential, plus `Myrlet-Connection-Id` when the Worker has a live WSS connection. Submit one ordered `LifecycleReport` (`seq` starts at 1) for a Task claimed by this Worker. An exact duplicate of the last committed report with the same digest returns a receipt with `duplicate: true`; an older or conflicting sequence returns `409 StaleObservation`, while a skipped or gapped sequence returns `409 InvalidTransition`.",
                )
                .bearer()
                .connection_id()
                .path("task_id", "Canonical Task identifier.", ref_("TaskId"))
                .json_body("LifecycleReport")
                .ok("LifecycleReceipt")
                .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/worker/tasks/:task_id/rounds/:number/result",
            "POST",
            op("reportRoundResult", "Worker", "Report a Round Result and Usage")
                .description(
                    "Authenticated claiming Worker credential, plus `Myrlet-Connection-Id` when the Worker has a live WSS connection. Record the Round-owned final output text and/or normalized Usage for one positive Round number. This does not change Task status or lifecycle.",
                )
                .bearer()
                .connection_id()
                .path("task_id", "Canonical Task identifier.", ref_("TaskId"))
                .path(
                    "number",
                    "Positive Task-local Round number starting at 1.",
                    with_minimum(super::super::schema::uint32(), 1),
                )
                .json_body("RoundResultReport")
                .ok("RoundResultReceipt")
                .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/worker/tasks/:task_id/result",
            "GET",
            op(
                "readWorkerResult",
                "Worker",
                "Read the Hub Result copy for comparison",
            )
            .description(
                "Authenticated owning Worker credential only; this read requires no connection token. Returns the current Task-wide Result copy so `myrlet result --status` can compare without writing.",
            )
            .bearer()
            .path("task_id", "Canonical Task identifier.", ref_("TaskId"))
            .ok("WorkerResultView")
            .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/worker/tasks/:task_id/result",
            "POST",
            op("reportResult", "Worker", "Reconcile the Task-wide Result")
                .description(
                    "Authenticated claiming Worker credential, plus `Myrlet-Connection-Id` when the Worker has a live WSS connection. Reconcile the Task-wide Markdown Result, or send `text: null` to clear it. An omitted `text` is rejected as a malformed report.",
                )
                .bearer()
                .connection_id()
                .path("task_id", "Canonical Task identifier.", ref_("TaskId"))
                .json_body("ResultReportRequest")
                .ok("ResultReceipt")
                .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/worker/tasks/:task_id/activity",
            "POST",
            op("reportActivity", "Worker", "Upload Task Activity")
                .description(
                    "Authenticated claiming Worker credential, plus `Myrlet-Connection-Id` when the Worker has a live WSS connection. Upload Harness Activity items and the optional run record for a Task claimed by this Worker.",
                )
                .bearer()
                .connection_id()
                .path("task_id", "Canonical Task identifier.", ref_("TaskId"))
                .json_body("ActivityUploadRequest")
                .ok("ActivityUploadReceipt")
                .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/worker/tasks/:task_id/archive",
            "PUT",
            op("uploadArchive", "Worker", "Publish the raw Task archive")
                .description(
                    "Authenticated claiming Worker credential, plus `Myrlet-Connection-Id` when the Worker has a live WSS connection. Publish a whole gzip stdout archive described by the required query metadata. The body must use `Content-Type: application/octet-stream`; the compressed and uncompressed sizes are bounded, and declared checksum/length mismatches return `409 ArchiveVerificationFailed`.",
                )
                .bearer()
                .connection_id()
                .path("task_id", "Canonical Task identifier.", ref_("TaskId"))
                .query_required(
                    "rawLength",
                    "Declared uncompressed archive byte length (at most 128 MiB).",
                    uint64(),
                )
                .query_required(
                    "rawSha256",
                    "Lowercase SHA-256 of the uncompressed archive bytes.",
                    ref_("Sha256"),
                )
                .binary_body("Gzip-compressed Harness stdout archive bytes.")
                .ok("ArchiveReceipt")
                .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/worker/tasks/:task_id/deliverable/artifacts/:artifact_id",
            "PUT",
            op("uploadArtifact", "Worker", "Publish a Deliverable Artifact")
                .description(
                    "Authenticated claiming Worker credential, plus `Myrlet-Connection-Id` when the Worker has a live WSS connection. Publish one whole Artifact described by the required query metadata. The body must use `Content-Type: application/octet-stream`; validation or size failures reject the upload and declared length/checksum mismatches return `409 ArtifactVerificationFailed`.",
                )
                .bearer()
                .connection_id()
                .path("task_id", "Canonical Task identifier.", ref_("TaskId"))
                .path("artifact_id", "Artifact identifier.", ref_("ArtifactId"))
                .query_required(
                    "name",
                    "Display basename of the Artifact.",
                    string_schema(),
                )
                .query(
                    "mediaType",
                    "Optional media type of the Artifact; omitted when unknown.",
                    string_schema(),
                )
                .query_required(
                    "sizeBytes",
                    "Declared Artifact byte length.",
                    uint64(),
                )
                .query_required(
                    "sha256",
                    "Lowercase SHA-256 of the exact Artifact bytes.",
                    ref_("Sha256"),
                )
                .query(
                    "sourceRoundNumber",
                    "Optional positive source Round number captured at local acceptance.",
                    with_minimum(super::super::schema::uint32(), 1),
                )
                .binary_body("Exact Artifact bytes.")
                .ok("ArtifactUploadReceipt")
                .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/worker/tasks/:task_id/deliverable/artifacts/:artifact_id",
            "DELETE",
            op("deleteArtifact", "Worker", "Remove a Deliverable Artifact")
                .description(
                    "Authenticated claiming Worker credential, plus `Myrlet-Connection-Id` when the Worker has a live WSS connection. Remove a pending or confirmed Artifact; a foreign Task or absent Artifact is concealed as `404`.",
                )
                .bearer()
                .connection_id()
                .path("task_id", "Canonical Task identifier.", ref_("TaskId"))
                .path("artifact_id", "Artifact identifier.", ref_("ArtifactId"))
                .no_content()
                .errors(&[400, 401, 403, 404, 408, 409, 500, 503]),
        ),
        route(
            "/v1/worker/tasks/:task_id/deliverable/links/:link_id",
            "PUT",
            op("registerLink", "Worker", "Register a Deliverable Link")
                .description(
                    "Authenticated claiming Worker credential, plus `Myrlet-Connection-Id` when the Worker has a live WSS connection. Register the identified Link metadata; reusing a Link ID with different metadata returns `409 LinkConflict`.",
                )
                .bearer()
                .connection_id()
                .path("task_id", "Canonical Task identifier.", ref_("TaskId"))
                .path("link_id", "Link identifier.", ref_("LinkId"))
                .json_body("LinkRegistrationRequest")
                .ok("LinkRegistrationReceipt")
                .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/worker/tasks/:task_id/deliverable/links/:link_id",
            "DELETE",
            op("deleteLink", "Worker", "Remove a Deliverable Link")
                .description(
                    "Authenticated claiming Worker credential, plus `Myrlet-Connection-Id` when the Worker has a live WSS connection. Remove one Link; a foreign Task or absent Link is concealed as `404`.",
                )
                .bearer()
                .connection_id()
                .path("task_id", "Canonical Task identifier.", ref_("TaskId"))
                .path("link_id", "Link identifier.", ref_("LinkId"))
                .no_content()
                .errors(&[400, 401, 403, 404, 408, 409, 500, 503]),
        ),
        route(
            "/v1/workers",
            "GET",
            op("listWorkers", "Workers", "List enrolled Workers")
                .description(
                    "Owner/Admin. Return the Worker inventory, connectivity, approval status, latest metrics, and other shared operational fields.",
                )
                .ok("WorkerListResponse")
                .errors(&[401, 403, 408, 500, 503]),
        ),
        route(
            "/v1/workers/:id",
            "GET",
            op("getWorker", "Workers", "Read one Worker detail view")
                .description(
                    "Owner/Admin. Return one Worker detail view. Admin additionally receives credential lifecycle timestamps and bounded `claimableTaskIds`; an Owner receives `claimableTaskIds: []` and the lifecycle timestamps are omitted.",
                )
                .path("id", "Canonical Worker identifier.", ref_("WorkerId"))
                .ok("WorkerDetailView")
                .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/workers/:id",
            "PATCH",
            op("updateWorker", "Workers", "Update Worker attributes")
                .description(
                    "Admin-only. Update any present `permissionTier` (`worker` or `owner`), display `name`, or `draining` boolean and return the stored values including `draining`. Draining affects only new claim admission and wakeup hints; existing claims keep reporting, live control, and settlement normally. The `admin` tier cannot be assigned to a Worker.",
                )
                .path("id", "Canonical Worker identifier.", ref_("WorkerId"))
                .json_body("WorkerUpdateRequest")
                .ok("WorkerUpdateResponse")
                .errors(&[400, 401, 403, 404, 408, 413, 500, 503]),
        ),
        route(
            "/v1/workers/:id/rotate",
            "POST",
            op("rotateWorker", "Workers", "Rotate a Worker credential")
                .description(
                    "Admin-only. Rotate a Worker's bearer credential and close its active WSS session while preserving its permission tier. The fresh credential is returned once.",
                )
                .path("id", "Canonical Worker identifier.", ref_("WorkerId"))
                .ok("WorkerCredentials")
                .errors(&[400, 401, 403, 404, 408, 409, 500, 503]),
        ),
        route(
            "/v1/workers/:id/revoke",
            "POST",
            op("revokeWorker", "Workers", "Revoke a Worker credential")
                .description(
                    "Admin-only. Revoke a Worker's credential and disconnect its active WSS session; returns `204`.",
                )
                .path("id", "Canonical Worker identifier.", ref_("WorkerId"))
                .no_content()
                .errors(&[400, 401, 403, 404, 408, 409, 500, 503]),
        ),
        route(
            "/v1/workers/:id/approve",
            "POST",
            op("approveWorker", "Workers", "Approve a pending Worker")
                .description(
                    "Admin-only. Approve a pending Worker; repeating approval for an already-approved Worker succeeds. A revoked Worker requires a new Pair.",
                )
                .path("id", "Canonical Worker identifier.", ref_("WorkerId"))
                .no_content()
                .errors(&[400, 401, 403, 404, 408, 409, 500, 503]),
        ),
        route(
            "/v1/settings/security-trust",
            "GET",
            op(
                "getSecurityTrust",
                "Workers",
                "Read Hub security and trust settings",
            )
            .description(
                "Admin-only. Return the stored Hub-wide Worker approval policy.",
            )
            .ok("SecurityTrustSettings")
            .errors(&[401, 403, 408, 500, 503]),
        ),
        route(
            "/v1/settings/security-trust",
            "PATCH",
            op(
                "updateSecurityTrust",
                "Workers",
                "Update Hub security and trust settings",
            )
            .description(
                "Admin-only. Update the `requireWorkerApproval` boolean and return the stored policy; an omitted field retains its stored value.",
            )
            .json_body("UpdateSecurityTrustRequest")
            .ok("SecurityTrustSettings")
            .errors(&[400, 401, 403, 408, 413, 500, 503]),
        ),
    ]
}

fn claim_response_schema() -> Node {
    one_of(vec![
        ref_("ClaimTaskResponse"),
        closed(object(&["claimed"], &[("claimed", null_type())])),
    ])
}
