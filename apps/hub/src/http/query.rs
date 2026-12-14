//! Query-parameter parsing for the Task read routes.
//!
//! One place owns the accepted names, their bounds, and the rejection shape, so a handler
//! cannot silently ignore a typo or clamp an out-of-range value.

use std::collections::HashSet;

use protocol::{
    InboxCursor, TaskArchiveFilter, TaskCursor, TaskListQuery, TaskStatus, TaskTreeDirection,
    DEFAULT_INBOX_LIMIT, DEFAULT_METRIC_HISTORY_LIMIT, DEFAULT_METRIC_HISTORY_RANGE_MS,
    DEFAULT_ROUNDS_LIMIT, MAX_INBOX_LIMIT, MAX_METRIC_HISTORY_LIMIT, MAX_METRIC_HISTORY_RANGE_MS,
    MAX_ROUNDS_LIMIT, MAX_TREE_DEPTH,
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

/// The bounded time-range page a `GET /v1/workers/{id}/metrics/history` request selects.
pub(crate) struct MetricHistoryQuery {
    pub from_ms: i64,
    pub to_ms: i64,
    pub after_seq: Option<u64>,
    pub limit: usize,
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

/// Parse `fromMs`, `toMs`, `afterSeq`, and `limit` for the Worker metric history route.
///
/// The range is always bounded: `fromMs` defaults to one hour before `toMs`, `toMs` defaults
/// to the Hub's current time, and neither a reversed range nor one wider than the raw
/// retention window is clamped.
pub(crate) fn metric_history(
    query: Vec<(String, String)>,
    now_ms: i64,
) -> Result<MetricHistoryQuery, ApiError> {
    let mut from_ms = None;
    let mut to_ms = None;
    let mut after_seq = None;
    let mut limit = DEFAULT_METRIC_HISTORY_LIMIT;
    for (name, value) in unique_pairs(query)? {
        match name.as_str() {
            "fromMs" => from_ms = Some(nonnegative_i64(&value, "fromMs")?),
            "toMs" => to_ms = Some(nonnegative_i64(&value, "toMs")?),
            "afterSeq" => {
                after_seq = Some(value.parse::<u64>().map_err(|_| {
                    ApiError::invalid_param(
                        "afterSeq",
                        "afterSeq must be a sample sequence number",
                        "pass afterSeq as a nonnegative integer",
                    )
                })?)
            }
            "limit" => limit = bounded_in_range(&value, "limit", 1, MAX_METRIC_HISTORY_LIMIT)?,
            _ => return Err(unknown_query_parameter(&name)),
        }
    }
    let to_ms = to_ms.unwrap_or(now_ms);
    let from_ms = from_ms.unwrap_or_else(|| to_ms.saturating_sub(DEFAULT_METRIC_HISTORY_RANGE_MS));
    if from_ms > to_ms {
        return Err(ApiError::invalid_param(
            "fromMs",
            "fromMs must not be after toMs",
            "pass an observation range with fromMs <= toMs",
        ));
    }
    if to_ms.saturating_sub(from_ms) > MAX_METRIC_HISTORY_RANGE_MS {
        return Err(ApiError::invalid_param(
            "fromMs",
            format!("the metric history range must be at most {MAX_METRIC_HISTORY_RANGE_MS} ms"),
            "narrow fromMs or toMs",
        ));
    }
    Ok(MetricHistoryQuery {
        from_ms,
        to_ms,
        after_seq,
        limit,
    })
}

fn nonnegative_i64(raw: &str, param: &str) -> Result<i64, ApiError> {
    match raw.parse::<i64>() {
        Ok(value) if value >= 0 => Ok(value),
        _ => Err(ApiError::invalid_param(
            param,
            format!("{param} must be a nonnegative Unix millisecond timestamp, got {raw}"),
            format!("pass {param} as a nonnegative integer"),
        )),
    }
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

/// Parse a `status` filter into one of the nine Task states.
fn parse_status(raw: &str) -> Result<TaskStatus, ApiError> {
    TaskStatus::parse(raw).ok_or_else(|| {
        ApiError::invalid_param(
            "status",
            format!(
                "status must be draft, held, queued, starting, running, idle, closing, \
                 finished, or cancelled, got {raw}"
            ),
            "pass one of the nine Task states",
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
