//! Query-parameter parsing for the Task read routes.
//!
//! One place owns the accepted names, their bounds, and the rejection shape, so a handler
//! cannot silently ignore a typo or clamp an out-of-range value.

use std::collections::HashSet;

use protocol::{
    InboxCursor, InboxSummaryCursor, SearchKind, SpaceId, SpaceMessageCursor, TaskArchiveFilter,
    TaskCursor, TaskListQuery, TaskStatus, TaskTreeDirection, UsageStatsQuery, DEFAULT_INBOX_LIMIT,
    DEFAULT_INBOX_SUMMARY_LIMIT, DEFAULT_ROUNDS_LIMIT, DEFAULT_SEARCH_LIMIT,
    DEFAULT_SPACE_MESSAGE_LIMIT, MAX_INBOX_LIMIT, MAX_INBOX_SUMMARY_LIMIT, MAX_ROUNDS_LIMIT,
    MAX_SEARCH_LIMIT, MAX_SEARCH_QUERY_BYTES, MAX_SPACE_MESSAGE_LIMIT, MAX_TREE_DEPTH,
};

use crate::error::ApiError;
use crate::http::ids;

pub(crate) const DEFAULT_TREE_LIMIT: usize = 200;
pub(crate) const MAX_TREE_LIMIT: usize = 500;
pub(crate) const DEFAULT_TASK_LIST_LIMIT: usize = 500;
pub(crate) const MAX_TASK_LIST_LIMIT: usize = 2_000;
pub(crate) const DEFAULT_ACTIVITY_LIMIT: usize = 200;
pub(crate) const MAX_ACTIVITY_LIMIT: usize = 1_000;

/// The bounded tree walk a `GET /v1/tasks/{id}/tree` request selects.
pub(crate) struct TreeQuery {
    pub direction: TaskTreeDirection,
    pub max_depth: u8,
    pub limit: usize,
}

/// The Activity page a `GET /v1/tasks/{id}/activity` request selects.
pub(crate) struct ActivityQuery {
    pub after: Option<u64>,
    pub limit: usize,
}

/// One parsed `GET /v1/search` request.
pub(crate) struct SearchQuery {
    pub query: String,
    pub space_id: Option<SpaceId>,
    pub kind: Option<SearchKind>,
    pub limit: usize,
}

/// Parse `q`, optional `spaceId` and `kind`, and `limit` for `GET /v1/search`.
pub(crate) fn search(query: Vec<(String, String)>) -> Result<SearchQuery, ApiError> {
    let mut text = None;
    let mut space_id = None;
    let mut kind = None;
    let mut limit = DEFAULT_SEARCH_LIMIT;
    for (name, value) in unique_pairs(query)? {
        match name.as_str() {
            "q" => text = Some(value),
            "spaceId" => space_id = Some(ids::space_id(value)?),
            "kind" => {
                kind = Some(SearchKind::parse(&value).ok_or_else(|| {
                    ApiError::invalid_param(
                        "kind",
                        format!("kind must be task, message, or doc, got {value}"),
                        "pass kind=task, kind=message, or kind=doc",
                    )
                })?)
            }
            "limit" => limit = bounded_in_range(&value, "limit", 1, MAX_SEARCH_LIMIT)?,
            _ => return Err(unknown_query_parameter(&name)),
        }
    }
    let text = text.ok_or_else(|| {
        ApiError::invalid_param("q", "q is required", "pass q with one or more search terms")
    })?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(ApiError::invalid_param(
            "q",
            "q must not be blank",
            "pass one or more search terms",
        ));
    }
    if trimmed.len() > MAX_SEARCH_QUERY_BYTES {
        return Err(ApiError::invalid_param(
            "q",
            format!("q must be at most {MAX_SEARCH_QUERY_BYTES} bytes"),
            format!("keep the search query within {MAX_SEARCH_QUERY_BYTES} UTF-8 bytes"),
        ));
    }
    Ok(SearchQuery {
        query: trimmed.to_owned(),
        space_id,
        kind,
        limit,
    })
}

/// Optional resume position for `GET /v1/events`.
pub(crate) struct EventsQuery {
    pub after_event: Option<u64>,
    pub epoch: Option<String>,
}

/// Parse `after_event` and optional `epoch` for the global event stream.
pub(crate) fn events(query: Vec<(String, String)>) -> Result<EventsQuery, ApiError> {
    let mut after_event = None;
    let mut epoch = None;
    for (name, value) in unique_pairs(query)? {
        match name.as_str() {
            "after_event" => {
                after_event = Some(value.parse::<u64>().map_err(|_| {
                    ApiError::invalid_param(
                        "after_event",
                        "after_event must be a nonnegative event sequence",
                        "pass after_event as a nonnegative integer",
                    )
                })?)
            }
            "epoch" => {
                if value.is_empty() || value.len() > 128 {
                    return Err(ApiError::invalid_param(
                        "epoch",
                        "epoch must be the 1-128 character identifier from a previous stream event",
                        "pass the epochId carried by a previous stream event",
                    ));
                }
                epoch = Some(value);
            }
            _ => return Err(unknown_query_parameter(&name)),
        }
    }
    if epoch.is_some() && after_event.is_none() {
        return Err(ApiError::invalid_param(
            "epoch",
            "epoch requires after_event",
            "omit epoch unless resuming from an event sequence",
        ));
    }
    Ok(EventsQuery { after_event, epoch })
}

/// Parse `spaceId` and `since` for `GET /v1/stats/usage`.
///
/// `since` accepts a positive duration (`24h`) or an RFC3339 timestamp and is resolved
/// against the Hub clock `now_ms`.
pub(crate) fn usage_stats(
    query: Vec<(String, String)>,
    now_ms: i64,
) -> Result<UsageStatsQuery, ApiError> {
    let mut request = UsageStatsQuery::default();
    for (name, value) in unique_pairs(query)? {
        match name.as_str() {
            "spaceId" => request.space_id = Some(ids::space_id(value)?),
            "since" => {
                request.since_ms =
                    Some(protocol::parse_since(&value, now_ms).map_err(|message| {
                        ApiError::invalid_param(
                            "since",
                            message,
                            "pass a positive duration such as 24h or an RFC3339 timestamp",
                        )
                    })?)
            }
            _ => return Err(unknown_query_parameter(&name)),
        }
    }
    Ok(request)
}

/// Parse every filter and pagination field of `GET /v1/tasks`.
pub(crate) fn task_list(query: Vec<(String, String)>) -> Result<TaskListQuery, ApiError> {
    let mut request = TaskListQuery {
        limit: Some(DEFAULT_TASK_LIST_LIMIT),
        ..Default::default()
    };
    for (name, value) in unique_pairs(query)? {
        match name.as_str() {
            "limit" => {
                request.limit = Some(bounded_in_range(&value, "limit", 1, MAX_TASK_LIST_LIMIT)?)
            }
            "status" => request.status = Some(parse_status(&value)?),
            "parentTaskId" => {
                request.parent_task_id =
                    Some(ids::task_id(value).map_err(|error| error.with_param("parentTaskId"))?)
            }
            "spaceId" => request.space_id = Some(ids::space_id(value)?),
            "claimedWorkerId" => {
                request.claimed_worker_id = Some(
                    ids::worker_id(value).map_err(|error| error.with_param("claimedWorkerId"))?,
                )
            }
            "ownerWorkerId" => {
                request.owner_worker_id =
                    Some(ids::worker_id(value).map_err(|error| error.with_param("ownerWorkerId"))?)
            }
            "archived" => request.archived = parse_archive_filter(&value)?,
            "cursor" => {
                TaskCursor::decode(&value).ok_or_else(|| {
                    ApiError::invalid_param(
                        "cursor",
                        "cursor is not a cursor this Hub issued",
                        "pass the opaque nextCursor from a previous page",
                    )
                })?;
                request.cursor = Some(value);
            }
            _ => return Err(unknown_query_parameter(&name)),
        }
    }
    Ok(request)
}

/// Parse `direction`, `maxDepth`, and `limit` for `GET /v1/tasks/{id}/tree`.
pub(crate) fn task_tree(query: Vec<(String, String)>) -> Result<TreeQuery, ApiError> {
    let mut direction = TaskTreeDirection::Descendants;
    let mut max_depth = MAX_TREE_DEPTH;
    let mut limit = DEFAULT_TREE_LIMIT;
    for (name, value) in unique_pairs(query)? {
        match name.as_str() {
            "direction" if value == "descendants" => direction = TaskTreeDirection::Descendants,
            "direction" if value == "ancestors" => direction = TaskTreeDirection::Ancestors,
            "direction" => {
                return Err(ApiError::invalid_param(
                    "direction",
                    "direction must be ancestors or descendants",
                    "pass direction=ancestors or direction=descendants",
                ))
            }
            "maxDepth" => {
                max_depth =
                    bounded_in_range(&value, "maxDepth", 1, usize::from(MAX_TREE_DEPTH))? as u8;
            }
            "limit" => limit = bounded_in_range(&value, "limit", 1, MAX_TREE_LIMIT)?,
            _ => return Err(unknown_query_parameter(&name)),
        }
    }
    Ok(TreeQuery {
        direction,
        max_depth,
        limit,
    })
}

/// Reject traversal bounds on a Worker-scoped tree read.
///
/// A Worker anchor always returns the claimed Task plus its fixed one-hop related page, so
/// `direction`, `maxDepth`, and `limit` cannot change the response. Any other query
/// parameter is still an unknown-parameter error.
pub(crate) fn worker_task_tree(query: Vec<(String, String)>) -> Result<(), ApiError> {
    if let Some((name, _)) = unique_pairs(query)?.into_iter().next() {
        return match name.as_str() {
            "direction" | "maxDepth" | "limit" => Err(ApiError::invalid_param(
                name,
                "tree traversal bounds apply only to Owner/Admin reads",
                "omit direction, maxDepth, and limit for a Worker-scoped tree read",
            )),
            _ => Err(unknown_query_parameter(&name)),
        };
    }
    Ok(())
}

/// Parse `after` and `limit` for `GET /v1/tasks/{id}/activity`.
///
/// Activity is Task-scoped. A `round` parameter is not accepted.
pub(crate) fn task_activity(query: Vec<(String, String)>) -> Result<ActivityQuery, ApiError> {
    let mut after = None;
    let mut limit = DEFAULT_ACTIVITY_LIMIT;
    for (name, value) in unique_pairs(query)? {
        match name.as_str() {
            "after" => {
                after = Some(value.parse::<u64>().map_err(|_| {
                    ApiError::invalid_param(
                        "after",
                        "after must be a sequence number",
                        "pass after as a nonnegative integer",
                    )
                })?)
            }
            "limit" => limit = bounded_in_range(&value, "limit", 1, MAX_ACTIVITY_LIMIT)?,
            "round" => {
                return Err(ApiError::invalid_param(
                    "round",
                    "Activity is not filtered by Round",
                    "omit round; read Rounds from the Round routes",
                ))
            }
            _ => return Err(unknown_query_parameter(&name)),
        }
    }
    Ok(ActivityQuery { after, limit })
}

/// Parse `after` and `limit` for `GET /v1/tasks/{id}/rounds`.
pub(crate) fn round_page(query: Vec<(String, String)>) -> Result<(Option<u32>, usize), ApiError> {
    let mut after = None;
    let mut limit = DEFAULT_ROUNDS_LIMIT;
    for (name, value) in unique_pairs(query)? {
        match name.as_str() {
            "after" => after = Some(round_number(&value)?),
            "limit" => limit = bounded_in_range(&value, "limit", 1, MAX_ROUNDS_LIMIT)?,
            _ => return Err(unknown_query_parameter(&name)),
        }
    }
    Ok((after, limit))
}

/// Parse a positive Task-local Round number.
pub(crate) fn round_number(raw: &str) -> Result<u32, ApiError> {
    match raw.parse::<u32>() {
        Ok(number) if number >= 1 => Ok(number),
        _ => Err(ApiError::invalid_param(
            "round",
            format!("round must be a positive Task-local Round number, got {raw}"),
            "pass a Round number starting at 1",
        )),
    }
}

/// Parse `limit` and `cursor` for `GET /v1/inbox/summary`.
pub(crate) fn inbox_summary(
    query: Vec<(String, String)>,
) -> Result<(usize, Option<InboxSummaryCursor>), ApiError> {
    let mut limit = DEFAULT_INBOX_SUMMARY_LIMIT;
    let mut cursor = None;
    for (name, value) in unique_pairs(query)? {
        match name.as_str() {
            "limit" => limit = bounded_in_range(&value, "limit", 1, MAX_INBOX_SUMMARY_LIMIT)?,
            "cursor" => {
                cursor = Some(InboxSummaryCursor::decode(&value).ok_or_else(|| {
                    ApiError::invalid_param(
                        "cursor",
                        "cursor is not a cursor this Hub issued",
                        "pass the opaque nextCursor from a previous Inbox summary page",
                    )
                })?)
            }
            _ => return Err(unknown_query_parameter(&name)),
        }
    }
    Ok((limit, cursor))
}

/// Parse `limit` and `cursor` for `GET /v1/inbox`.
pub(crate) fn inbox_list(
    query: Vec<(String, String)>,
) -> Result<(usize, Option<InboxCursor>), ApiError> {
    let mut limit = DEFAULT_INBOX_LIMIT;
    let mut cursor = None;
    for (name, value) in unique_pairs(query)? {
        match name.as_str() {
            "limit" => limit = bounded_in_range(&value, "limit", 1, MAX_INBOX_LIMIT)?,
            "cursor" => {
                cursor = Some(InboxCursor::decode(&value).ok_or_else(|| {
                    ApiError::invalid_param(
                        "cursor",
                        "cursor is not a cursor this Hub issued",
                        "pass the opaque nextCursor from a previous page",
                    )
                })?)
            }
            _ => return Err(unknown_query_parameter(&name)),
        }
    }
    Ok((limit, cursor))
}
/// Parse `limit` and `before` for `GET /v1/spaces/{spaceId}/messages`.
pub(crate) fn space_messages(
    query: Vec<(String, String)>,
) -> Result<(usize, Option<SpaceMessageCursor>), ApiError> {
    let mut limit = DEFAULT_SPACE_MESSAGE_LIMIT;
    let mut before = None;
    for (name, value) in unique_pairs(query)? {
        match name.as_str() {
            "limit" => limit = bounded_in_range(&value, "limit", 1, MAX_SPACE_MESSAGE_LIMIT)?,
            "before" => {
                before = Some(SpaceMessageCursor::decode(&value).ok_or_else(|| {
                    ApiError::invalid_param(
                        "before",
                        "before is not a cursor this Hub issued",
                        "pass the opaque nextCursor from a previous page",
                    )
                })?)
            }
            _ => return Err(unknown_query_parameter(&name)),
        }
    }
    Ok((limit, before))
}

fn unique_pairs(query: Vec<(String, String)>) -> Result<Vec<(String, String)>, ApiError> {
    let mut seen = HashSet::new();
    for (name, _) in &query {
        if !seen.insert(name.as_str()) {
            return Err(ApiError::invalid_param(
                name,
                format!("duplicate query parameter: {name}"),
                "pass each query parameter at most once",
            ));
        }
    }
    Ok(query)
}

fn unknown_query_parameter(name: &str) -> ApiError {
    ApiError::invalid_param(
        name,
        format!("unknown query parameter: {name}"),
        "check the route documentation for accepted query parameters",
    )
}

/// Parse an `archived` filter into its include/exclude/only token.
fn parse_archive_filter(raw: &str) -> Result<TaskArchiveFilter, ApiError> {
    TaskArchiveFilter::parse(raw).ok_or_else(|| {
        ApiError::invalid_param(
            "archived",
            format!("archived must be include, exclude, or only, got {raw}"),
            "pass archived=include, archived=exclude, or archived=only",
        )
    })
}

/// Parse a `status` filter into one of the ten Task states.
fn parse_status(raw: &str) -> Result<TaskStatus, ApiError> {
    TaskStatus::parse(raw).ok_or_else(|| {
        ApiError::invalid_param(
            "status",
            format!(
                "status must be draft, held, queued, starting, running, idle, closing, \
                 finished, failed, or cancelled, got {raw}"
            ),
            "pass one of the ten Task states",
        )
    })
}

/// Require an integer in `min..=max`, naming the parameter when it is out of range.
fn bounded_in_range(raw: &str, param: &str, min: usize, max: usize) -> Result<usize, ApiError> {
    match raw.parse::<usize>() {
        Ok(value) if (min..=max).contains(&value) => Ok(value),
        _ => Err(ApiError::invalid_param(
            param,
            format!("{param} must be between {min} and {max}, got {raw}"),
            format!("pass {param} as an integer between {min} and {max}"),
        )),
    }
}

/// Parse the optional `revision` selector for `GET /v1/documents/{id}/revisions`.
pub(crate) fn document_revision(query: Vec<(String, String)>) -> Result<Option<u64>, ApiError> {
    let mut revision = None;
    for (name, value) in unique_pairs(query)? {
        match name.as_str() {
            "revision" => {
                let parsed = value.parse::<u64>().map_err(|_| {
                    ApiError::invalid_param(
                        "revision",
                        "revision must be a positive Document revision",
                        "pass revision as an integer starting at 1",
                    )
                })?;
                if parsed == 0 {
                    return Err(ApiError::invalid_param(
                        "revision",
                        "revision must be a positive Document revision",
                        "pass revision as an integer starting at 1",
                    ));
                }
                revision = Some(parsed);
            }
            _ => return Err(unknown_query_parameter(&name)),
        }
    }
    Ok(revision)
}
