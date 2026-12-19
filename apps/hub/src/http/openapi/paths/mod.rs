//! Operation table and deterministic OpenAPI object builders.

use std::collections::BTreeMap;

use super::schema::ref_;
use super::yaml::{boolean, int, map, map_owned, seq, string, Node};

mod collab;
mod core;
mod mcp;
mod tasks;
mod webhooks;
mod workers;

/// Build the deterministically ordered `paths` object from [`ROUTE_SPECS`].
///
/// Every registered route and method must have exactly one operation, and every operation
/// must belong to the registered route table. Any drift panics in the test suite.
pub(super) fn paths() -> Node {
    let mut operations: BTreeMap<(&'static str, &'static str), Node> = BTreeMap::new();
    for (route, method, operation) in all_operations() {
        if operations.insert((route, method), operation).is_some() {
            panic!("duplicate OpenAPI operation for {method} {route}");
        }
    }

    let mut by_path: BTreeMap<String, Vec<(u8, String, Node)>> = BTreeMap::new();
    for spec in crate::http::routes::ROUTE_SPECS {
        let template = template_path(spec.path);
        for (method, _) in spec.methods {
            let operation = operations
                .remove(&(spec.path, *method))
                .unwrap_or_else(|| panic!("missing OpenAPI operation for {method} {}", spec.path));
            by_path.entry(template.clone()).or_default().push((
                method_rank(method),
                method.to_ascii_lowercase(),
                operation,
            ));
        }
    }
    if !operations.is_empty() {
        let missing = operations
            .keys()
            .map(|(route, method)| format!("{method} {route}"))
            .collect::<Vec<_>>()
            .join(", ");
        panic!("OpenAPI operations without a registered route: {missing}");
    }

    map_owned(
        by_path
            .into_iter()
            .map(|(path, mut entries)| {
                entries.sort_by(|left, right| (left.0, &left.1).cmp(&(right.0, &right.1)));
                (
                    path,
                    map_owned(
                        entries
                            .into_iter()
                            .map(|(_, method, operation)| (method, operation))
                            .collect(),
                    ),
                )
            })
            .collect(),
    )
}

fn all_operations() -> Vec<(&'static str, &'static str, Node)> {
    let mut all = Vec::new();
    all.extend(core::operations());
    all.extend(tasks::operations());
    all.extend(collab::operations());
    all.extend(mcp::operations());
    all.extend(webhooks::operations());
    all.extend(workers::operations());
    all
}

/// Convert an Axum route path (`/v1/tasks/:id`) to an OpenAPI template (`/v1/tasks/{id}`).
pub(super) fn template_path(raw: &str) -> String {
    raw.split('/')
        .map(|segment| match segment.strip_prefix(':') {
            Some(name) => format!("{{{name}}}"),
            None => segment.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn method_rank(method: &str) -> u8 {
    match method {
        "GET" => 0,
        "POST" => 1,
        "PUT" => 2,
        "PATCH" => 3,
        "DELETE" => 4,
        other => panic!("unsupported route method {other}"),
    }
}

/// Build every reusable JSON error response that references the `ErrorResponse` schema.
pub(super) fn error_response_components() -> Node {
    let entries = [
        (
            "BadRequest",
            "Malformed JSON, invalid identifier, out-of-range query parameter, or rejected field (`InvalidInput` or `BadRequest`).",
        ),
        (
            "Unauthorized",
            "Missing, malformed, unknown, or revoked credential.",
        ),
        (
            "Forbidden",
            "Authenticated credential lacks the required permission tier, Space access, or same-origin `Origin`.",
        ),
        (
            "NotFound",
            "The resource does not exist or is concealed from the caller.",
        ),
        (
            "Conflict",
            "Idempotency conflict, stale write, invalid transition, or another resource conflict.",
        ),
        (
            "PayloadTooLarge",
            "The request body exceeds the configured ingress bound.",
        ),
        (
            "RequestTimeout",
            "The request exceeded the configured Hub timeout.",
        ),
        (
            "InternalServerError",
            "Internal Hub failure; `requestId` correlates the response with the Hub log.",
        ),
        (
            "ServiceUnavailable",
            "The Hub is shutting down or currently at command capacity.",
        ),
    ];
    map_owned(
        entries
            .into_iter()
            .map(|(name, description)| {
                (
                    name.to_owned(),
                    json_response(description, ref_("ErrorResponse")),
                )
            })
            .collect(),
    )
}

pub(super) fn error_component(status: u16) -> &'static str {
    match status {
        400 => "BadRequest",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "NotFound",
        408 => "RequestTimeout",
        409 => "Conflict",
        413 => "PayloadTooLarge",
        500 => "InternalServerError",
        503 => "ServiceUnavailable",
        other => panic!("no OpenAPI error response for status {other}"),
    }
}

pub(super) fn op(operation_id: &'static str, tag: &'static str, summary: &'static str) -> Op {
    Op::new(operation_id, tag, summary)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Security {
    Public,
    Bearer,
    CookieOrBearer,
}

pub(super) struct Op {
    operation_id: &'static str,
    tag: &'static str,
    summary: &'static str,
    description: &'static str,
    security: Security,
    parameters: Vec<(u8, String, Node)>,
    request_body: Option<Node>,
    responses: BTreeMap<u16, Node>,
}

impl Op {
    pub(super) fn new(
        operation_id: &'static str,
        tag: &'static str,
        summary: &'static str,
    ) -> Self {
        Self {
            operation_id,
            tag,
            summary,
            description: "",
            security: Security::CookieOrBearer,
            parameters: Vec::new(),
            request_body: None,
            responses: BTreeMap::new(),
        }
    }

    pub(super) fn description(mut self, description: &'static str) -> Self {
        self.description = description;
        self
    }

    pub(super) fn public(mut self) -> Self {
        self.security = Security::Public;
        self
    }

    pub(super) fn bearer(mut self) -> Self {
        self.security = Security::Bearer;
        self
    }

    pub(super) fn path(
        mut self,
        name: &'static str,
        description: &'static str,
        schema: Node,
    ) -> Self {
        self.parameters.push((
            0,
            name.to_owned(),
            parameter("path", name, description, true, schema),
        ));
        self
    }

    pub(super) fn query(
        mut self,
        name: &'static str,
        description: &'static str,
        schema: Node,
    ) -> Self {
        self.parameters.push((
            1,
            name.to_owned(),
            parameter("query", name, description, false, schema),
        ));
        self
    }

    pub(super) fn query_required(
        mut self,
        name: &'static str,
        description: &'static str,
        schema: Node,
    ) -> Self {
        self.parameters.push((
            1,
            name.to_owned(),
            parameter("query", name, description, true, schema),
        ));
        self
    }

    pub(super) fn header(
        mut self,
        name: &'static str,
        description: &'static str,
        schema: Node,
    ) -> Self {
        self.parameters.push((
            2,
            name.to_owned(),
            parameter("header", name, description, true, schema),
        ));
        self
    }

    pub(super) fn optional_header(
        mut self,
        name: &'static str,
        description: &'static str,
        schema: Node,
    ) -> Self {
        self.parameters.push((
            2,
            name.to_owned(),
            parameter("header", name, description, false, schema),
        ));
        self
    }

    pub(super) fn idempotency(self) -> Self {
        self.header(
            "Idempotency-Key",
            "Caller-scoped idempotency key, 1-200 bytes. Repeating the same key with the same request replays the original outcome; a different request returns `409 IdempotencyConflict`.",
            string_bounds(1, 200),
        )
    }

    pub(super) fn connection_id(self) -> Self {
        self.optional_header(
            "Myrlet-Connection-Id",
            "Connection token from the current `worker.hello` exchange, 1-200 bytes. Required when the Worker has a live WSS connection; omitted only by a direct pull Worker with no live connection.",
            string_bounds(1, 200),
        )
    }

    pub(super) fn origin(self) -> Self {
        self.header(
            "Origin",
            "Same-origin browser `Origin` header; a missing or mismatched origin is refused with `403 Forbidden`.",
            map(vec![("type", string("string")), ("format", string("uri"))]),
        )
    }

    pub(super) fn json_body(mut self, schema: &str) -> Self {
        self.request_body = Some(map(vec![
            ("required", boolean(true)),
            (
                "content",
                map(vec![(
                    "application/json",
                    map(vec![("schema", ref_(schema))]),
                )]),
            ),
        ]));
        self
    }

    pub(super) fn json_body_node(mut self, description: &'static str, schema: Node) -> Self {
        self.request_body = Some(map(vec![
            ("description", string(description)),
            ("required", boolean(true)),
            (
                "content",
                map(vec![("application/json", map(vec![("schema", schema)]))]),
            ),
        ]));
        self
    }

    pub(super) fn ok_json_node(mut self, description: &'static str, schema: Node) -> Self {
        self.responses
            .insert(200, json_response(description, schema));
        self
    }

    pub(super) fn accepted(mut self, description: &'static str) -> Self {
        self.responses
            .insert(202, map(vec![("description", string(description))]));
        self
    }

    pub(super) fn response_node(mut self, status: u16, description: &'static str) -> Self {
        self.responses
            .insert(status, map(vec![("description", string(description))]));
        self
    }

    pub(super) fn form_body(mut self, schema: Node) -> Self {
        self.request_body = Some(map(vec![
            ("required", boolean(true)),
            (
                "content",
                map(vec![(
                    "application/x-www-form-urlencoded",
                    map(vec![("schema", schema)]),
                )]),
            ),
        ]));
        self
    }

    pub(super) fn binary_body(mut self, description: &'static str) -> Self {
        self.request_body = Some(map(vec![
            ("description", string(description)),
            ("required", boolean(true)),
            (
                "content",
                map(vec![(
                    "application/octet-stream",
                    map(vec![("schema", binary_schema())]),
                )]),
            ),
        ]));
        self
    }

    pub(super) fn ok(mut self, schema: &str) -> Self {
        self.responses
            .insert(200, json_response("The request succeeded.", ref_(schema)));
        self
    }

    pub(super) fn created(mut self, schema: &str) -> Self {
        self.responses.insert(
            201,
            json_response("The resource was created.", ref_(schema)),
        );
        self
    }

    pub(super) fn no_content(mut self) -> Self {
        self.responses.insert(
            204,
            map(vec![(
                "description",
                string("The request succeeded with no response body."),
            )]),
        );
        self
    }

    pub(super) fn ok_binary(
        mut self,
        description: &'static str,
        headers: Vec<(&'static str, &'static str, Node)>,
    ) -> Self {
        let mut response = vec![
            ("description", string(description)),
            (
                "content",
                map(vec![(
                    "application/octet-stream",
                    map(vec![("schema", binary_schema())]),
                )]),
            ),
        ];
        if !headers.is_empty() {
            response.insert(
                1,
                (
                    "headers",
                    map_owned(
                        headers
                            .into_iter()
                            .map(|(name, description, schema)| {
                                (name.to_owned(), header_object(description, schema))
                            })
                            .collect(),
                    ),
                ),
            );
        }
        self.responses.insert(200, map(response));
        self
    }

    pub(super) fn ok_text(mut self, media_type: &'static str, description: &'static str) -> Self {
        self.responses.insert(
            200,
            map(vec![
                ("description", string(description)),
                (
                    "content",
                    map(vec![(
                        media_type,
                        map(vec![("schema", map(vec![("type", string("string"))]))]),
                    )]),
                ),
            ]),
        );
        self
    }

    pub(super) fn ok_event_stream(
        mut self,
        media_type: &'static str,
        description: &'static str,
    ) -> Self {
        self.responses.insert(
            200,
            map(vec![
                ("description", string(description)),
                (
                    "content",
                    map(vec![(
                        media_type,
                        map(vec![("schema", ref_("HubStreamEvent"))]),
                    )]),
                ),
            ]),
        );
        self
    }

    pub(super) fn redirect_with_cookie(mut self, description: &'static str) -> Self {
        self.responses.insert(
            303,
            map(vec![
                ("description", string(description)),
                (
                    "headers",
                    map(vec![
                        (
                            "Location",
                            header_object(
                                "Redirect destination: `/` on success or `/?sign-in=failed` on a rejected credential.",
                                map(vec![("type", string("string"))]),
                            ),
                        ),
                        (
                            "Set-Cookie",
                            header_object(
                                "Fresh `myrlet_admin` browser session cookie on success; omitted when the credential is rejected.",
                                map(vec![("type", string("string"))]),
                            ),
                        ),
                    ]),
                ),
            ]),
        );
        self
    }

    pub(super) fn no_content_with_cookie(mut self, description: &'static str) -> Self {
        self.responses.insert(
            204,
            map(vec![
                ("description", string(description)),
                (
                    "headers",
                    map(vec![(
                        "Set-Cookie",
                        header_object(
                            "Expired `myrlet_admin` cookie clearing the browser session.",
                            map(vec![("type", string("string"))]),
                        ),
                    )]),
                ),
            ]),
        );
        self
    }

    pub(super) fn switching_protocols(mut self, description: &'static str) -> Self {
        self.responses
            .insert(101, map(vec![("description", string(description))]));
        self
    }

    pub(super) fn errors(mut self, statuses: &[u16]) -> Self {
        for status in statuses {
            let component = error_component(*status);
            self.responses.insert(
                *status,
                map(vec![(
                    "$ref",
                    string(format!("#/components/responses/{component}")),
                )]),
            );
        }
        self
    }

    pub(super) fn build(
        self,
        route: &'static str,
        method: &'static str,
    ) -> (&'static str, &'static str, Node) {
        let security = match self.security {
            Security::Public => seq(vec![]),
            Security::Bearer => seq(vec![map(vec![("bearerAuth", seq(vec![]))])]),
            Security::CookieOrBearer => seq(vec![
                map(vec![("bearerAuth", seq(vec![]))]),
                map(vec![("adminCookie", seq(vec![]))]),
            ]),
        };
        let mut parameters = self.parameters;
        parameters.sort_by(|left, right| (left.0, &left.1).cmp(&(right.0, &right.1)));
        let mut entries = vec![
            ("tags".to_owned(), seq(vec![string(self.tag)])),
            ("summary".to_owned(), string(self.summary)),
            ("description".to_owned(), string(self.description)),
            ("operationId".to_owned(), string(self.operation_id)),
            ("security".to_owned(), security),
        ];
        if !parameters.is_empty() {
            entries.push((
                "parameters".to_owned(),
                seq(parameters.into_iter().map(|(_, _, node)| node).collect()),
            ));
        }
        if let Some(body) = self.request_body {
            entries.push(("requestBody".to_owned(), body));
        }
        entries.push((
            "responses".to_owned(),
            map_owned(
                self.responses
                    .into_iter()
                    .map(|(status, response)| (status.to_string(), response))
                    .collect(),
            ),
        ));
        (route, method, map_owned(entries))
    }
}

pub(super) fn route(
    route: &'static str,
    method: &'static str,
    operation: Op,
) -> (&'static str, &'static str, Node) {
    operation.build(route, method)
}

pub(super) fn parameter(
    location: &str,
    name: &str,
    description: &str,
    required: bool,
    schema: Node,
) -> Node {
    let mut entries = vec![
        ("name", string(name)),
        ("in", string(location)),
        ("description", string(description)),
    ];
    if required {
        entries.push(("required", boolean(true)));
    }
    entries.push(("schema", schema));
    map(entries)
}

fn header_object(description: &str, schema: Node) -> Node {
    map(vec![
        ("description", string(description)),
        ("schema", schema),
    ])
}

fn json_response(description: &str, schema: Node) -> Node {
    map(vec![
        ("description", string(description)),
        (
            "content",
            map(vec![("application/json", map(vec![("schema", schema)]))]),
        ),
    ])
}

fn binary_schema() -> Node {
    map(vec![
        ("type", string("string")),
        ("format", string("binary")),
    ])
}

pub(super) fn string_bounds(min: i64, max: i64) -> Node {
    map(vec![
        ("type", string("string")),
        ("minLength", int(min)),
        ("maxLength", int(max)),
    ])
}

pub(super) fn integer_bounds(min: i64, max: i64, default: Option<i64>) -> Node {
    let mut entries = vec![
        ("type", string("integer")),
        ("format", string("int64")),
        ("minimum", int(min)),
        ("maximum", int(max)),
    ];
    if let Some(default) = default {
        entries.push(("default", int(default)));
    }
    map(entries)
}
