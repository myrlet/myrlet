//! `Allow` advertisement for a `405 Method Not Allowed`.
//!
//! Matching is by segment count and position, mirroring `build_router`: a static segment
//! wins over a path parameter, exactly as the router's static routes take precedence.

/// The methods the matched API route accepts, or `None` when the path is not an API route.
pub(crate) fn allowed_methods(path: &str) -> Option<&'static str> {
    let segments: Vec<&str> = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    match segments.as_slice() {
        ["health"] | ["v1", "health"] => Some("GET, HEAD"),
        ["v1", "pair"] => Some("POST"),
        ["v1", "snapshot"] | ["v1", "stats"] | ["v1", "events"] => Some("GET, HEAD"),
        ["v1", "tasks"] => Some("GET, HEAD, POST"),
        ["v1", "tasks", _] => Some("GET, HEAD, POST"),
        ["v1", "tasks", _, "tree"]
        | ["v1", "tasks", _, "eligibility"]
        | ["v1", "tasks", _, "activity"]
        | ["v1", "tasks", _, "archive"] => Some("GET, HEAD"),
        ["v1", "tasks", _, "control"] => Some("POST"),
        ["v1", "tasks", _, "cancel"]
        | ["v1", "tasks", _, "finish"]
        | ["v1", "tasks", _, "owner"] => Some("POST"),
        ["v1", "tasks", _, "deliverable", "artifacts", _] => Some("GET, HEAD"),
        ["v1", "task-bundles", "import"] => Some("POST"),
        ["v1", "capabilities"] => Some("GET, HEAD, POST"),
        ["v1", "capabilities", _] => Some("DELETE"),
        ["v1", "prompts"] => Some("GET, HEAD"),
        ["v1", "prompts", _] => Some("GET, HEAD, PUT, DELETE"),
        ["v1", "spaces"] => Some("GET, HEAD, POST"),
        ["v1", "spaces", _] => Some("GET, HEAD, PATCH, DELETE"),
        ["v1", "enrollment-codes"] => Some("POST"),
        ["v1", "workers"] => Some("GET, HEAD"),
        ["v1", "workers", "connect"] => Some("GET, HEAD"),
        ["v1", "workers", "claim"] => Some("POST"),
        ["v1", "workers", _] => Some("GET, HEAD, PATCH"),
        ["v1", "workers", _, "rotate"]
        | ["v1", "workers", _, "revoke"]
        | ["v1", "workers", _, "approve"] => Some("POST"),
        ["v1", "workers", _, "metrics", "history"] => Some("GET, HEAD"),
        ["v1", "settings", "security-trust"] => Some("GET, HEAD, PATCH"),
        ["v1", "worker", "tasks", _, "progress"]
        | ["v1", "worker", "tasks", _, "finish"]
        | ["v1", "worker", "tasks", _, "activity"]
        | ["v1", "worker", "metrics"]
        | ["v1", "worker", "tasks", _, "archive", "chunks"]
        | ["v1", "worker", "tasks", _, "archive", "finalize"]
        | ["v1", "worker", "tasks", _, "deliverable", "artifacts", _, "chunks"]
        | ["v1", "worker", "tasks", _, "deliverable", "artifacts", _, "finalize"] => Some("POST"),
        ["v1", "worker", "tasks", _, "result"] => Some("GET, HEAD, POST"),
        ["v1", "worker", "tasks", _, "deliverable", "artifacts", _]
        | ["v1", "worker", "tasks", _, "deliverable", "links", _] => Some("PUT, DELETE"),
        _ => None,
    }
}
