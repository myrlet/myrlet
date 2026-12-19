//! Operator Inbox, Space Chat, Space catalog, Schedules, Prompts, Documents, Roles,
//! and Capabilities schemas.

use super::super::yaml::{boolean, map, Node};
use super::{
    array_of, boolean_schema, describe, int64, named, nullable_int64, nullable_ref,
    nullable_string, object, one_of, ref_, string_enum, string_schema, tagged_const, tagged_union,
    uint64, with_minimum, Schema,
};

pub fn schemas() -> Vec<Schema> {
    vec![
        named("InboxChoice", inbox_choice()),
        named("InboxDecision", inbox_decision()),
        named("InboxResponderAdmin", inbox_responder_admin()),
        named("InboxResponderWorker", inbox_responder_worker()),
        named("InboxResponder", inbox_responder()),
        named("InboxAnswer", inbox_answer()),
        named("InboxMessage", inbox_message()),
        named("InboxPage", inbox_page()),
        named("InboxTaskSummary", inbox_task_summary()),
        named("InboxSummaryPage", inbox_summary_page()),
        named("CreateMessageRequest", create_message_request()),
        named("AnswerMessageRequest", answer_message_request()),
        named("UpdateMessageReadRequest", update_message_read_request()),
        named(
            "UpdateMessageWithdrawRequest",
            update_message_withdraw_request(),
        ),
        named("UpdateMessageRequest", update_message_request()),
        named("MessageDelivery", message_delivery()),
        named("SpaceMessage", space_message()),
        named("CreateSpaceMessageRequest", create_space_message_request()),
        named("SpaceMessagePage", space_message_page()),
        named("Space", space()),
        named("SpaceListResponse", space_list_response()),
        named("CreateSpaceRequest", create_space_request()),
        named("UpdateSpaceRequest", update_space_request()),
        named("DeleteSpaceResponse", delete_space_response()),
        named("SpaceGrant", space_grant()),
        named("SpaceGrantListResponse", space_grant_list_response()),
        named("PutSpaceGrantRequest", put_space_grant_request()),
        named("DeleteSpaceGrantResponse", delete_space_grant_response()),
        named("Schedule", schedule()),
        named("ScheduleListResponse", schedule_list_response()),
        named("CreateScheduleRequest", create_schedule_request()),
        named("UpdateScheduleRequest", update_schedule_request()),
        named("DeleteScheduleResponse", delete_schedule_response()),
        named("Capability", capability()),
        named("CapabilityListResponse", capability_list_response()),
        named("CreateCapabilityRequest", create_capability_request()),
        named("CreateCapabilityResponse", create_capability_response()),
        named("RemoveCapabilityResponse", remove_capability_response()),
        named("Prompt", prompt()),
        named("PromptSummary", prompt_summary()),
        named("PromptListResponse", prompt_list_response()),
        named("PutPromptRequest", put_prompt_request()),
        named("DeletePromptResponse", delete_prompt_response()),
        named("DocumentAuthorAdmin", document_author_admin()),
        named("DocumentAuthorWorker", document_author_worker()),
        named("DocumentAuthor", document_author()),
        named("Document", document()),
        named("PutDocumentRequest", put_document_request()),
        named("DocumentRevision", document_revision()),
        named(
            "DocumentRevisionListResponse",
            document_revision_list_response(),
        ),
        named("RoleRecord", role_record()),
        named("RoleListResponse", role_list_response()),
        named("PutRoleRequest", put_role_request()),
        named("DeleteRoleResponse", delete_role_response()),
        named("SearchKind", search_kind()),
        named("SearchResult", search_result()),
        named("SearchResponse", search_response()),
    ]
}

fn search_kind() -> Node {
    describe(
        string_enum(&["task", "message", "doc"]),
        "Indexed resource family.",
    )
}

fn search_result() -> Node {
    object(
        &["kind", "id", "spaceId", "snippet", "timestampMs"],
        &[
            ("kind", ref_("SearchKind")),
            ("id", string_schema()),
            ("spaceId", nullable_ref("SpaceId")),
            ("snippet", string_schema()),
            ("timestampMs", int64()),
        ],
    )
}

fn search_response() -> Node {
    object(&["results"], &[("results", array_of(ref_("SearchResult")))])
}

fn inbox_choice() -> Node {
    object(
        &["id", "label"],
        &[("id", string_schema()), ("label", string_schema())],
    )
}

fn inbox_decision() -> Node {
    describe(
        object(&[], &[("choices", array_of(ref_("InboxChoice")))]),
        "Optional decision request; defaults to `{ \"choices\": [] }`.",
    )
}

fn inbox_responder_admin() -> Node {
    object(&["kind"], &[("kind", tagged_const("admin"))])
}

fn inbox_responder_worker() -> Node {
    object(
        &["kind", "workerId"],
        &[
            ("kind", tagged_const("worker")),
            ("workerId", ref_("WorkerId")),
        ],
    )
}

fn inbox_responder() -> Node {
    tagged_union(
        "kind",
        &[
            ("admin", "InboxResponderAdmin"),
            ("worker", "InboxResponderWorker"),
        ],
    )
}

fn inbox_answer() -> Node {
    object(
        &["answeredBy", "answeredAtMs", "appendResult"],
        &[
            ("choiceId", string_schema()),
            ("text", string_schema()),
            ("answeredBy", ref_("InboxResponder")),
            ("answeredAtMs", int64()),
            ("appendResult", ref_("TaskControlReply")),
        ],
    )
}

fn inbox_message() -> Node {
    object(
        &[
            "id",
            "senderWorkerId",
            "taskId",
            "markdown",
            "createdAtMs",
            "readAtMs",
        ],
        &[
            ("id", ref_("MessageId")),
            ("senderWorkerId", ref_("WorkerId")),
            ("taskId", ref_("TaskId")),
            ("markdown", string_schema()),
            ("createdAtMs", int64()),
            ("readAtMs", nullable_int64()),
            ("decision", ref_("InboxDecision")),
            ("answer", ref_("InboxAnswer")),
            ("withdrawnAtMs", int64()),
        ],
    )
}

fn inbox_page() -> Node {
    object(
        &["messages", "nextCursor"],
        &[
            ("messages", array_of(ref_("InboxMessage"))),
            ("nextCursor", nullable_string()),
        ],
    )
}

fn inbox_task_summary() -> Node {
    object(
        &["taskId", "pendingDecisionCount", "unreadNoticeCount"],
        &[
            ("taskId", ref_("TaskId")),
            ("pendingDecisionCount", uint64()),
            ("unreadNoticeCount", uint64()),
        ],
    )
}

fn inbox_summary_page() -> Node {
    object(
        &["tasks", "nextCursor"],
        &[
            ("tasks", array_of(ref_("InboxTaskSummary"))),
            ("nextCursor", nullable_string()),
        ],
    )
}

fn create_message_request() -> Node {
    object(
        &["markdown", "taskId"],
        &[
            ("markdown", string_schema()),
            ("taskId", ref_("TaskId")),
            ("decision", ref_("InboxDecision")),
        ],
    )
}

fn answer_message_request() -> Node {
    describe(
        object(
            &[],
            &[("choiceId", string_schema()), ("text", string_schema())],
        ),
        "Exactly one of `choiceId` or `text` must be supplied.",
    )
}

fn update_message_read_request() -> Node {
    object(&["read"], &[("read", boolean_schema())])
}

fn update_message_withdraw_request() -> Node {
    object(
        &["withdraw"],
        &[(
            "withdraw",
            map(vec![
                ("type", super::super::yaml::string("boolean")),
                ("const", boolean(true)),
            ]),
        )],
    )
}

fn update_message_request() -> Node {
    describe(
        one_of(vec![
            describe(
                ref_("UpdateMessageReadRequest"),
                "Mark the shared Inbox message read (Admin only).",
            ),
            describe(
                ref_("UpdateMessageWithdrawRequest"),
                "Withdraw the sender's own unanswered decision request.",
            ),
        ]),
        "Externally tagged PATCH carrying exactly one Inbox lifecycle operation.",
    )
}

fn message_delivery() -> Node {
    object(
        &["target", "outcome"],
        &[
            ("target", string_schema()),
            ("outcome", ref_("MessageDeliveryOutcome")),
            ("requestId", string_schema()),
        ],
    )
}

fn space_message() -> Node {
    object(
        &[
            "id",
            "spaceId",
            "senderKind",
            "markdown",
            "createdAtMs",
            "mentions",
            "deliveries",
            "inInbox",
            "visibility",
        ],
        &[
            ("id", ref_("MessageId")),
            ("spaceId", ref_("SpaceId")),
            ("senderKind", ref_("MessageSenderKind")),
            ("senderWorkerId", ref_("WorkerId")),
            ("taskId", ref_("TaskId")),
            ("markdown", string_schema()),
            ("createdAtMs", int64()),
            ("decision", ref_("InboxDecision")),
            ("answer", ref_("InboxAnswer")),
            ("withdrawnAtMs", int64()),
            ("mentions", array_of(string_schema())),
            ("deliveries", array_of(ref_("MessageDelivery"))),
            ("inInbox", boolean_schema()),
            ("visibility", ref_("MessageVisibility")),
        ],
    )
}

fn create_space_message_request() -> Node {
    object(
        &["markdown"],
        &[
            ("markdown", string_schema()),
            ("fromTaskId", ref_("TaskId")),
            ("decision", ref_("InboxDecision")),
        ],
    )
}

fn space_message_page() -> Node {
    object(
        &["messages", "nextCursor"],
        &[
            ("messages", array_of(ref_("SpaceMessage"))),
            ("nextCursor", nullable_string()),
        ],
    )
}

fn space() -> Node {
    object(
        &["id", "name", "createdAtMs", "updatedAtMs"],
        &[
            ("id", ref_("SpaceId")),
            ("name", string_schema()),
            ("createdAtMs", int64()),
            ("updatedAtMs", int64()),
        ],
    )
}

fn space_list_response() -> Node {
    object(&["spaces"], &[("spaces", array_of(ref_("Space")))])
}

fn create_space_request() -> Node {
    object(
        &["id", "name"],
        &[("id", ref_("SpaceId")), ("name", string_schema())],
    )
}

fn update_space_request() -> Node {
    object(&["name"], &[("name", string_schema())])
}

fn delete_space_response() -> Node {
    object(
        &["id", "removed"],
        &[("id", ref_("SpaceId")), ("removed", boolean_schema())],
    )
}

fn space_grant() -> Node {
    object(
        &["spaceId", "workerId", "level", "createdAtMs", "updatedAtMs"],
        &[
            ("spaceId", ref_("SpaceId")),
            ("workerId", ref_("WorkerId")),
            ("level", ref_("SpaceAccessLevel")),
            ("createdAtMs", int64()),
            ("updatedAtMs", int64()),
        ],
    )
}

fn space_grant_list_response() -> Node {
    object(
        &["spaceId", "grants"],
        &[
            ("spaceId", ref_("SpaceId")),
            ("grants", array_of(ref_("SpaceGrant"))),
        ],
    )
}

fn put_space_grant_request() -> Node {
    object(&["level"], &[("level", ref_("SpaceAccessLevel"))])
}

fn delete_space_grant_response() -> Node {
    object(
        &["spaceId", "workerId", "removed"],
        &[
            ("spaceId", ref_("SpaceId")),
            ("workerId", ref_("WorkerId")),
            ("removed", boolean_schema()),
        ],
    )
}

fn schedule() -> Node {
    object(
        &[
            "id",
            "name",
            "definition",
            "nextTriggerAtMs",
            "repeatEverySeconds",
            "enabled",
            "createdByWorkerId",
            "createdAtMs",
            "updatedAtMs",
        ],
        &[
            ("id", ref_("ScheduleId")),
            ("name", string_schema()),
            ("definition", ref_("TaskDefinition")),
            ("nextTriggerAtMs", nullable_int64()),
            ("repeatEverySeconds", nullable_int64()),
            ("enabled", boolean_schema()),
            ("createdByWorkerId", nullable_ref("WorkerId")),
            ("createdAtMs", int64()),
            ("updatedAtMs", int64()),
        ],
    )
}

fn schedule_list_response() -> Node {
    object(&["schedules"], &[("schedules", array_of(ref_("Schedule")))])
}

fn create_schedule_request() -> Node {
    object(
        &["name", "definition", "nextTriggerAtMs"],
        &[
            ("name", string_schema()),
            ("definition", ref_("TaskDefinition")),
            ("nextTriggerAtMs", int64()),
            ("repeatEverySeconds", int64()),
            ("enabled", describe(boolean_schema(), "Defaults to `true`.")),
        ],
    )
}

fn update_schedule_request() -> Node {
    describe(
        object(
            &[],
            &[
                ("name", string_schema()),
                ("definition", ref_("TaskDefinition")),
                (
                    "nextTriggerAtMs",
                    describe(
                        nullable_int64(),
                        "Omit to leave unchanged, send `null` to clear, or send an instant to retime.",
                    ),
                ),
                (
                    "repeatEverySeconds",
                    describe(
                        nullable_int64(),
                        "Omit to leave unchanged, send `null` to clear, or send an interval to set.",
                    ),
                ),
                ("enabled", boolean_schema()),
            ],
        ),
        "Partial Schedule edit; at least one field must change.",
    )
}

fn delete_schedule_response() -> Node {
    object(
        &["id", "removed"],
        &[("id", ref_("ScheduleId")), ("removed", boolean_schema())],
    )
}

fn capability() -> Node {
    object(
        &["name", "description", "createdAtMs"],
        &[
            ("name", ref_("CapabilityName")),
            ("description", string_schema()),
            ("createdAtMs", int64()),
        ],
    )
}

fn capability_list_response() -> Node {
    object(
        &["capabilities"],
        &[("capabilities", array_of(ref_("Capability")))],
    )
}

fn create_capability_request() -> Node {
    object(
        &["name", "description"],
        &[
            ("name", ref_("CapabilityName")),
            ("description", string_schema()),
        ],
    )
}

fn create_capability_response() -> Node {
    object(&["capability"], &[("capability", ref_("Capability"))])
}

fn remove_capability_response() -> Node {
    object(
        &["name", "removed"],
        &[
            ("name", ref_("CapabilityName")),
            ("removed", boolean_schema()),
        ],
    )
}

fn prompt() -> Node {
    object(
        &[
            "id",
            "name",
            "text",
            "isDefault",
            "createdAtMs",
            "updatedAtMs",
        ],
        &[
            ("id", ref_("PromptId")),
            ("name", string_schema()),
            ("text", string_schema()),
            ("isDefault", boolean_schema()),
            ("createdAtMs", int64()),
            ("updatedAtMs", int64()),
        ],
    )
}

fn prompt_summary() -> Node {
    object(
        &[
            "id",
            "name",
            "byteLength",
            "isDefault",
            "createdAtMs",
            "updatedAtMs",
        ],
        &[
            ("id", ref_("PromptId")),
            ("name", string_schema()),
            ("byteLength", uint64()),
            ("isDefault", boolean_schema()),
            ("createdAtMs", int64()),
            ("updatedAtMs", int64()),
        ],
    )
}

fn prompt_list_response() -> Node {
    object(
        &["prompts"],
        &[("prompts", array_of(ref_("PromptSummary")))],
    )
}

fn put_prompt_request() -> Node {
    object(&["text"], &[("text", string_schema())])
}

fn delete_prompt_response() -> Node {
    object(
        &["id", "removed"],
        &[("id", ref_("PromptId")), ("removed", boolean_schema())],
    )
}

fn document_author_admin() -> Node {
    object(&["kind"], &[("kind", tagged_const("admin"))])
}

fn document_author_worker() -> Node {
    object(
        &["kind", "workerId"],
        &[
            ("kind", tagged_const("worker")),
            ("workerId", ref_("WorkerId")),
        ],
    )
}

fn document_author() -> Node {
    tagged_union(
        "kind",
        &[
            ("admin", "DocumentAuthorAdmin"),
            ("worker", "DocumentAuthorWorker"),
        ],
    )
}

fn document() -> Node {
    object(
        &[
            "id",
            "spaceId",
            "markdown",
            "revision",
            "updatedBy",
            "updatedAtMs",
        ],
        &[
            ("id", ref_("DocumentId")),
            ("spaceId", nullable_ref("SpaceId")),
            ("markdown", string_schema()),
            ("revision", uint64()),
            ("updatedBy", nullable_ref("DocumentAuthor")),
            ("updatedAtMs", nullable_int64()),
        ],
    )
}

fn put_document_request() -> Node {
    object(
        &["markdown", "expectedRevision"],
        &[
            ("markdown", string_schema()),
            ("expectedRevision", uint64()),
        ],
    )
}

fn document_revision() -> Node {
    object(
        &["revision", "markdown", "updatedBy", "savedAtMs"],
        &[
            ("revision", with_positive(uint64())),
            ("markdown", string_schema()),
            ("updatedBy", ref_("DocumentAuthor")),
            ("savedAtMs", int64()),
        ],
    )
}

fn with_positive(node: Node) -> Node {
    with_minimum(node, 1)
}

fn document_revision_list_response() -> Node {
    object(
        &["revisions"],
        &[("revisions", array_of(ref_("DocumentRevision")))],
    )
}

fn role_record() -> Node {
    object(
        &[
            "name",
            "description",
            "promptKey",
            "spaceId",
            "priority",
            "tags",
            "routing",
            "execution",
            "createdAtMs",
            "updatedAtMs",
        ],
        &[
            ("name", ref_("RoleName")),
            ("description", string_schema()),
            ("promptKey", nullable_string()),
            ("spaceId", nullable_ref("SpaceId")),
            (
                "priority",
                describe(
                    ref_("TaskPriority"),
                    "Default claim priority a Task submitted from this Role inherits when it omits one.",
                ),
            ),
            ("tags", array_of(string_schema())),
            ("routing", ref_("TaskRouting")),
            ("execution", ref_("TaskExecution")),
            ("createdAtMs", int64()),
            ("updatedAtMs", int64()),
        ],
    )
}

fn role_list_response() -> Node {
    object(&["roles"], &[("roles", array_of(ref_("RoleRecord")))])
}

fn put_role_request() -> Node {
    object(
        &[],
        &[
            ("name", ref_("RoleName")),
            ("description", string_schema()),
            ("promptKey", nullable_string()),
            ("spaceId", nullable_ref("SpaceId")),
            (
                "priority",
                describe(
                    ref_("TaskPriority"),
                    "Default claim priority a Task submitted from this Role inherits when it omits one.",
                ),
            ),
            ("tags", array_of(string_schema())),
            ("routing", ref_("TaskRouting")),
            ("execution", ref_("TaskExecution")),
        ],
    )
}

fn delete_role_response() -> Node {
    object(
        &["name", "removed"],
        &[("name", ref_("RoleName")), ("removed", boolean_schema())],
    )
}
