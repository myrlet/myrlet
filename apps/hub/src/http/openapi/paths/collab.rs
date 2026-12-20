//! Inbox, Space Chat, Space catalog, Schedules, Prompts, Documents, Roles, and
//! Capabilities operations.

use super::super::schema::{ref_, string_schema, uint64, with_minimum};
use super::{integer_bounds, op, route, string_bounds};
use crate::http::openapi::yaml::Node;

pub(super) fn operations() -> Vec<(&'static str, &'static str, Node)> {
    vec![
        route(
            "/v1/search",
            "GET",
            op(
                "search",
                "Search",
                "Search Tasks, Space Chat messages, and Coordinator Documents",
            )
            .description(
                "Read-only full-text search over Task titles and Results, Space Chat messages, and Coordinator Documents. Owner/Admin search all indexed resources; a Worker credential sees only Tasks it may read (readable Space or its own claim), only messages in readable Spaces, and no Coordinator Documents. A Worker requesting `kind=doc` receives `403 Forbidden`. Results carry a highlighted snippet, kind, ID, Space, and timestamp.",
            )
            .query_required(
                "q",
                "Search query; whitespace-separated terms are ANDed, 1-256 UTF-8 bytes.",
                string_bounds(1, 256),
            )
            .query(
                "spaceId",
                "Restrict results to one Space.",
                ref_("SpaceId"),
            )
            .query(
                "kind",
                "Restrict results to one indexed kind.",
                ref_("SearchKind"),
            )
            .query(
                "limit",
                "Maximum number of results, 1-100 (default 20).",
                integer_bounds(1, 100, Some(20)),
            )
            .ok("SearchResponse")
            .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/inbox",
            "GET",
            op("listInbox", "Inbox", "List shared Inbox messages")
                .description(
                    "Admin or Owner-tier Worker. Returns the bounded newest-first page of messages visible to the caller. Reads never mark messages.",
                )
                .query(
                    "limit",
                    "Page size, 1-50 (default 20).",
                    integer_bounds(1, 50, Some(20)),
                )
                .query(
                    "cursor",
                    "Opaque `nextCursor` from a previous Inbox page.",
                    string_schema(),
                )
                .ok("InboxPage")
                .errors(&[400, 401, 403, 408, 500, 503]),
        ),
        route(
            "/v1/inbox",
            "POST",
            op("createInboxMessage", "Inbox", "Create an Inbox notice or decision request")
                .description(
                    "Create one Inbox notice or decision request as the authenticated Worker whose committed claim owns `taskId` (`Idempotency-Key` required). The Hub records `senderWorkerId` from the credential and rejects caller-supplied identity fields; a taskId not claimed by the authenticated Worker returns `404 NotFound`.",
                )
                .idempotency()
                .json_body("CreateMessageRequest")
                .created("InboxMessage")
                .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/inbox/summary",
            "GET",
            op(
                "getInboxSummary",
                "Inbox",
                "Summarize pending Inbox work by Task",
            )
            .description(
                "Admin or Owner-tier Worker. Returns bounded per-Task pending-decision and unread-notice counts ordered by Task ID, without message bodies.",
            )
            .query(
                "limit",
                "Page size, 1-100 (default 50).",
                integer_bounds(1, 100, Some(50)),
            )
            .query(
                "cursor",
                "Opaque `nextCursor` from a previous Inbox summary page.",
                string_schema(),
            )
            .ok("InboxSummaryPage")
            .errors(&[400, 401, 403, 408, 500, 503]),
        ),
        route(
            "/v1/inbox/:id",
            "GET",
            op("getInboxMessage", "Inbox", "Read one Inbox message")
                .description(
                    "Admin or Owner-tier Worker. Returns one visible Inbox message; a read never marks it.",
                )
                .path(
                    "id",
                    "Opaque Inbox message identifier.",
                    ref_("MessageId"),
                )
                .ok("InboxMessage")
                .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/inbox/:id",
            "PATCH",
            op(
                "updateInboxMessage",
                "Inbox",
                "Mark read or withdraw an Inbox message",
            )
            .description(
                "Apply exactly one lifecycle operation (`Idempotency-Key` required): `{ \"read\": boolean }` is the Admin-only shared read marker, while `{ \"withdraw\": true }` retires the sender Worker's own unanswered decision request. Returns the committed `InboxMessage`.",
            )
            .idempotency()
            .path(
                "id",
                "Opaque Inbox message identifier.",
                ref_("MessageId"),
            )
            .json_body("UpdateMessageRequest")
            .ok("InboxMessage")
            .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/inbox/:id/answer",
            "POST",
            op("answerInboxMessage", "Inbox", "Answer an Inbox decision request")
                .description(
                    "Admin or Owner-tier Worker. Records one durable answer (`Idempotency-Key` required) and forwards it once to the originating Task through live Task Append. The recorded `appendResult` is the ordinary `TaskControlReply`.",
                )
                .idempotency()
                .path(
                    "id",
                    "Opaque Inbox message identifier.",
                    ref_("MessageId"),
                )
                .json_body("AnswerMessageRequest")
                .ok("InboxMessage")
                .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/spaces/:id/messages",
            "GET",
            op("listSpaceMessages", "Spaces", "List Space Chat messages")
                .description(
                    "Return a bounded newest-first page of `visibility = space` messages for one Space. Admin and Owner-tier Workers read any Space; a Worker credential may read only a Space it may access.",
                )
                .path("id", "Space identifier.", ref_("SpaceId"))
                .query(
                    "limit",
                    "Page size, 1-50 (default 20).",
                    integer_bounds(1, 50, Some(20)),
                )
                .query(
                    "before",
                    "Opaque `nextCursor` from a previous Space message page.",
                    string_schema(),
                )
                .ok("SpaceMessagePage")
                .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/spaces/:id/messages",
            "POST",
            op("createSpaceMessage", "Spaces", "Post a Space Chat message")
                .description(
                    "Persist one Space Chat message and route its mentions (`Idempotency-Key` required). A Task sender must supply `fromTaskId` for an active claimed Task in this Space and hold `collaborate`; an Admin or Owner-tier Worker may post without `fromTaskId` as `admin` or `owner`.",
                )
                .idempotency()
                .path("id", "Space identifier.", ref_("SpaceId"))
                .json_body("CreateSpaceMessageRequest")
                .created("SpaceMessage")
                .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/spaces",
            "GET",
            op("listSpaces", "Spaces", "List readable Spaces")
                .description(
                    "Owner/Admin receive the whole Space catalog in ID order; a Worker credential receives only Spaces where it holds `read` or higher.",
                )
                .ok("SpaceListResponse")
                .errors(&[401, 403, 408, 500, 503]),
        ),
        route(
            "/v1/spaces",
            "POST",
            op("createSpace", "Spaces", "Create a Space")
                .description(
                    "Admin-only. Create one Space `{ id, name }`; a duplicate ID returns `409 SpaceExists`. Cookie-authenticated writes require a matching same-origin `Origin`.",
                )
                .json_body("CreateSpaceRequest")
                .created("Space")
                .errors(&[400, 401, 403, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/spaces/:id",
            "GET",
            op("getSpace", "Spaces", "Read one Space")
                .description(
                    "Owner/Admin may read any Space; a Worker credential with `read` access reads the Space, otherwise it is concealed as `404`.",
                )
                .path("id", "Space identifier.", ref_("SpaceId"))
                .ok("Space")
                .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/spaces/:id",
            "PATCH",
            op("updateSpace", "Spaces", "Update a Space")
                .description("Admin-only. Update the present Space display `name`.")
                .path("id", "Space identifier.", ref_("SpaceId"))
                .json_body("UpdateSpaceRequest")
                .ok("Space")
                .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/spaces/:id",
            "DELETE",
            op("deleteSpace", "Spaces", "Delete an unreferenced Space")
                .description(
                    "Admin-only. Delete an unreferenced Space and its Space Prompt and explicit grants. `general` returns `409 SpaceProtected`; a referenced Space returns `409 SpaceInUse`; returns `{ id, removed: true }`.",
                )
                .path("id", "Space identifier.", ref_("SpaceId"))
                .ok("DeleteSpaceResponse")
                .errors(&[400, 401, 403, 404, 408, 409, 500, 503]),
        ),
        route(
            "/v1/spaces/:id/grants",
            "GET",
            op("listSpaceGrants", "Spaces", "List explicit Space grants")
                .description(
                    "Owner/Admin. List explicit per-Worker grants for one Space in Worker-ID order.",
                )
                .path("id", "Space identifier.", ref_("SpaceId"))
                .ok("SpaceGrantListResponse")
                .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/spaces/:id/grants/:worker_id",
            "PUT",
            op("putSpaceGrant", "Spaces", "Create or update a Space grant")
                .description(
                    "Admin-only. Create or change one explicit Worker grant `{ level: \"read\" | \"collaborate\" }`. The `general` Space is immutable; repeating the same level is idempotent.",
                )
                .path("id", "Space identifier.", ref_("SpaceId"))
                .path("worker_id", "Worker identifier.", ref_("WorkerId"))
                .json_body("PutSpaceGrantRequest")
                .ok("SpaceGrant")
                .errors(&[400, 401, 403, 404, 408, 413, 500, 503]),
        ),
        route(
            "/v1/spaces/:id/grants/:worker_id",
            "DELETE",
            op("deleteSpaceGrant", "Spaces", "Revoke a Space grant")
                .description(
                    "Admin-only. Revoke one explicit Worker grant; an absent grant is `404`. The `general` Space cannot be overridden.",
                )
                .path("id", "Space identifier.", ref_("SpaceId"))
                .path("worker_id", "Worker identifier.", ref_("WorkerId"))
                .ok("DeleteSpaceGrantResponse")
                .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/schedules",
            "GET",
            op("listSchedules", "Schedules", "List visible Schedules")
                .description(
                    "Admin or Owner-tier Worker. Returns Schedules within the caller's visibility in deterministic order; a Worker-tier credential receives `403`.",
                )
                .ok("ScheduleListResponse")
                .errors(&[401, 403, 408, 500, 503]),
        ),
        route(
            "/v1/schedules",
            "POST",
            op("createSchedule", "Schedules", "Create a standalone Schedule")
                .description(
                    "Admin or Owner-tier Worker. Create one standalone Schedule (`Idempotency-Key` required) and emit `schedule.changed`; a replayed key returns the original Schedule.",
                )
                .idempotency()
                .json_body("CreateScheduleRequest")
                .created("Schedule")
                .errors(&[400, 401, 403, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/schedules/:id",
            "GET",
            op("getSchedule", "Schedules", "Read one Schedule")
                .description(
                    "Admin or Owner-tier Worker. Read one Schedule within the caller's visibility.",
                )
                .path("id", "Schedule identifier.", ref_("ScheduleId"))
                .ok("Schedule")
                .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/schedules/:id",
            "PATCH",
            op("updateSchedule", "Schedules", "Edit a Schedule")
                .description(
                    "Admin or Owner-tier Worker. Edit `name`, `definition`, `nextTriggerAtMs`, `repeatEverySeconds`, or `enabled` (`Idempotency-Key` required). Omitted fields retain their stored values; explicit `null` clears nullable fields.",
                )
                .idempotency()
                .path("id", "Schedule identifier.", ref_("ScheduleId"))
                .json_body("UpdateScheduleRequest")
                .ok("Schedule")
                .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/schedules/:id",
            "DELETE",
            op("deleteSchedule", "Schedules", "Delete a Schedule")
                .description(
                    "Admin or Owner-tier Worker. Remove one Schedule record (`Idempotency-Key` required) and return `{ id, removed: true }`; Tasks already created by the Schedule remain ordinary Tasks.",
                )
                .idempotency()
                .path("id", "Schedule identifier.", ref_("ScheduleId"))
                .ok("DeleteScheduleResponse")
                .errors(&[400, 401, 403, 404, 408, 409, 500, 503]),
        ),
        route(
            "/v1/prompts",
            "GET",
            op("listPrompts", "Prompts", "List configured Prompts")
                .description(
                    "Owner/Admin. List configured scoped and named Prompts as summaries without their Markdown bodies, in ID order.",
                )
                .ok("PromptListResponse")
                .errors(&[401, 403, 408, 500, 503]),
        ),
        route(
            "/v1/prompts/:id",
            "GET",
            op("getPrompt", "Prompts", "Read one configured Prompt")
                .description(
                    "Owner/Admin. Read one scoped or named Prompt including its `text`. An unconfigured Prompt or missing referenced Space/Worker is `404 NotFound`.",
                )
                .path(
                    "id",
                    "Prompt identifier (`hub`, `space:<spaceId>`, `worker:<workerId>`, or a named key).",
                    ref_("PromptId"),
                )
                .ok("Prompt")
                .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/prompts/:id",
            "PUT",
            op("putPrompt", "Prompts", "Create or replace a Prompt")
                .description(
                    "Admin-only. Create or replace one scoped Prompt or named key with `{ text }`. Reserved or malformed IDs are `400 InvalidInput`; a `space:` or `worker:` scope whose Space or Worker does not exist returns `404 NotFound`.",
                )
                .path(
                    "id",
                    "Prompt identifier (`hub`, `space:<spaceId>`, `worker:<workerId>`, or a named key).",
                    ref_("PromptId"),
                )
                .json_body("PutPromptRequest")
                .ok("Prompt")
                .errors(&[400, 401, 403, 404, 408, 413, 500, 503]),
        ),
        route(
            "/v1/prompts/:id",
            "DELETE",
            op("deletePrompt", "Prompts", "Delete a configured Prompt")
                .description(
                    "Admin-only. Delete one scoped or named Prompt; an unconfigured Prompt or key is `404 NotFound`.",
                )
                .path(
                    "id",
                    "Prompt identifier (`hub`, `space:<spaceId>`, `worker:<workerId>`, or a named key).",
                    ref_("PromptId"),
                )
                .ok("DeletePromptResponse")
                .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/documents/:id",
            "GET",
            op("getDocument", "Documents", "Read a coordinator Document")
                .description(
                    "Admin or Owner-tier Worker. Read the current Document; an unknown referenced Space is `404 NotFound`, and an uninitialized slot returns `revision: 0` with empty Markdown.",
                )
                .path(
                    "id",
                    "Coordinator Document slot ID (`hub:memory` or `space:<spaceId>:board|memory`).",
                    ref_("DocumentId"),
                )
                .ok("Document")
                .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/documents/:id",
            "PUT",
            op("putDocument", "Documents", "Replace a coordinator Document")
                .description(
                    "Admin or Owner-tier Worker. Replace the Document with `{ markdown, expectedRevision }`. A mismatched `expectedRevision` returns `409 Conflict` carrying the current `revision`; a successful write archives the prior revision and advances `revision` by one.",
                )
                .path(
                    "id",
                    "Coordinator Document slot ID (`hub:memory` or `space:<spaceId>:board|memory`).",
                    ref_("DocumentId"),
                )
                .json_body("PutDocumentRequest")
                .ok("Document")
                .errors(&[400, 401, 403, 404, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/documents/:id/revisions",
            "GET",
            op(
                "listDocumentRevisions",
                "Documents",
                "List retained Document revisions",
            )
            .description(
                "Admin or Owner-tier Worker. Return retained prior Document revisions newest first, or select one retained `revision`; a non-retained revision is `404 NotFound`.",
            )
            .path(
                "id",
                "Coordinator Document slot ID (`hub:memory` or `space:<spaceId>:board|memory`).",
                ref_("DocumentId"),
            )
            .query(
                "revision",
                "Optional positive Document revision to select from the retained history.",
                with_minimum(uint64(), 1),
            )
            .ok("DocumentRevisionListResponse")
            .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/roles",
            "GET",
            op("listRoles", "Roles", "List Role blueprints")
                .description(
                    "Owner/Admin. List static Role blueprint records in name order.",
                )
                .ok("RoleListResponse")
                .errors(&[401, 403, 408, 500, 503]),
        ),
        route(
            "/v1/roles/:name",
            "GET",
            op("getRole", "Roles", "Read one Role blueprint")
                .description(
                    "Owner/Admin. Read one Role record by canonical slug; a malformed name is `400 InvalidInput` and a missing Role is `404 NotFound`.",
                )
                .path(
                    "name",
                    "Canonical Role name (1-59 lowercase ASCII letters, digits, `.`, `_`, or `-`).",
                    ref_("RoleName"),
                )
                .ok("RoleRecord")
                .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/roles/:name",
            "PUT",
            op("putRole", "Roles", "Create or replace a Role blueprint")
                .description(
                    "Admin-only. Create or replace one static Role blueprint. A referenced `promptKey` must name an existing independent Named Prompt and `spaceId` must name an existing Space; returns the stored `RoleRecord`.",
                )
                .path(
                    "name",
                    "Canonical Role name (1-59 lowercase ASCII letters, digits, `.`, `_`, or `-`).",
                    ref_("RoleName"),
                )
                .json_body("PutRoleRequest")
                .ok("RoleRecord")
                .errors(&[400, 401, 403, 408, 413, 500, 503]),
        ),
        route(
            "/v1/roles/:name",
            "DELETE",
            op("deleteRole", "Roles", "Delete a Role blueprint")
                .description(
                    "Admin-only. Delete one Role blueprint; an absent Role is `404 NotFound`. Existing Tasks created from the Role are untouched.",
                )
                .path(
                    "name",
                    "Canonical Role name (1-59 lowercase ASCII letters, digits, `.`, `_`, or `-`).",
                    ref_("RoleName"),
                )
                .ok("DeleteRoleResponse")
                .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/capabilities",
            "GET",
            op("listCapabilities", "Capabilities", "List capabilities")
                .description(
                    "Available to any authenticated tier. Returns the Admin-managed capability catalog.",
                )
                .ok("CapabilityListResponse")
                .errors(&[401, 408, 500, 503]),
        ),
        route(
            "/v1/capabilities",
            "POST",
            op("createCapability", "Capabilities", "Add a capability")
                .description(
                    "Admin-only. Add one capability `{ name, description }`; a duplicate name returns `409 CapabilityExists`.",
                )
                .json_body("CreateCapabilityRequest")
                .created("CreateCapabilityResponse")
                .errors(&[400, 401, 403, 408, 409, 413, 500, 503]),
        ),
        route(
            "/v1/capabilities/:name",
            "DELETE",
            op("removeCapability", "Capabilities", "Remove a capability")
                .description(
                    "Admin-only. Remove one capability; returns `409 CapabilityInUse` while any non-terminal Task requires it and `404 NotFound` when it does not exist.",
                )
                .path(
                    "name",
                    "Capability name (1-32 lowercase ASCII letters, digits, or hyphens).",
                    ref_("CapabilityName"),
                )
                .ok("RemoveCapabilityResponse")
                .errors(&[400, 401, 403, 404, 408, 409, 500, 503]),
        ),
    ]
}
