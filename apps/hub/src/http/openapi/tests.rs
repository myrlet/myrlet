use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use serde_json::Value;

use super::generate;
use super::paths::template_path;
use super::schema::schemas;
use crate::http::routes::ROUTE_SPECS;

mod examples;

const HTTP_METHODS: &[&str] = &["get", "post", "put", "patch", "delete"];
const UPDATE_HINT: &str = "UPDATE_OPENAPI=1 cargo test -p hub --lib openapi";

#[test]
fn generated_document_is_deterministic() {
    let first = generate();
    let second = generate();
    assert_eq!(first, second, "OpenAPI generation must be deterministic");
    assert!(
        first.ends_with('\n'),
        "generated YAML must end with a newline"
    );
}

#[test]
fn generated_document_has_the_openapi_3_1_structure() {
    let raw = generate();
    let document: Value =
        serde_saphyr::from_str(&raw).expect("generated OpenAPI document must be valid YAML");
    assert_eq!(document["openapi"], "3.1.0");
    assert_eq!(document["info"]["title"], "Myrlet Hub HTTP API");
    assert!(document["info"]["version"].is_string());
    assert!(document["tags"]
        .as_array()
        .is_some_and(|tags| !tags.is_empty()));

    let components = document["components"]
        .as_object()
        .expect("components must be an object");
    for key in ["securitySchemes", "responses", "schemas"] {
        assert!(
            components.get(key).is_some_and(Value::is_object),
            "components.{key} must be an object"
        );
    }
    assert!(components["schemas"].get("ErrorResponse").is_some());

    assert_refs_resolve(&document, &document, "$");
}

#[test]
fn generated_paths_match_the_registered_route_table() {
    let document = parse_generated();
    let paths = document["paths"]
        .as_object()
        .expect("paths must be an object");

    let mut actual = BTreeSet::new();
    for (path, item) in paths {
        let item = item
            .as_object()
            .unwrap_or_else(|| panic!("path item for {path} must be an object"));
        for (key, operation) in item {
            assert!(
                HTTP_METHODS.contains(&key.as_str()),
                "unexpected path-item field `{key}` under {path}"
            );
            assert!(
                operation.is_object(),
                "operation {key} {path} must be an object"
            );
            assert!(
                actual.insert((path.clone(), key.clone())),
                "duplicate operation {key} {path}"
            );
        }
    }

    let mut expected = BTreeSet::new();
    let mut expected_count = 0usize;
    for spec in ROUTE_SPECS {
        let template = template_path(spec.path);
        for (method, _) in spec.methods {
            expected_count += 1;
            assert!(
                expected.insert((template.clone(), method.to_ascii_lowercase())),
                "route table registers {} {method} more than once",
                spec.path
            );
        }
    }
    assert_eq!(actual.len(), expected_count);
    assert_eq!(actual, expected, "generated paths drifted from ROUTE_SPECS");
}

#[test]
fn generated_operations_are_complete_and_unique() {
    let document = parse_generated();
    let paths = document["paths"]
        .as_object()
        .expect("paths must be an object");
    let schemes = document["components"]["securitySchemes"]
        .as_object()
        .expect("securitySchemes must be an object");
    let mut operation_ids = BTreeSet::new();

    for (path, item) in paths {
        let placeholders = path_placeholders(path);
        for method in HTTP_METHODS {
            let Some(operation) = item.get(*method) else {
                continue;
            };
            let label = format!("{} {}", method.to_ascii_uppercase(), path);

            let operation_id = operation["operationId"]
                .as_str()
                .unwrap_or_else(|| panic!("{label} needs an operationId"));
            assert!(
                operation_ids.insert(operation_id.to_owned()),
                "duplicate operationId `{operation_id}`"
            );
            assert!(
                operation["tags"]
                    .as_array()
                    .is_some_and(|tags| !tags.is_empty() && tags.iter().all(Value::is_string)),
                "{label} needs at least one string tag"
            );
            assert!(
                operation["summary"]
                    .as_str()
                    .is_some_and(|text| !text.trim().is_empty()),
                "{label} needs a summary"
            );
            assert!(
                operation["description"]
                    .as_str()
                    .is_some_and(|text| !text.trim().is_empty()),
                "{label} needs a description"
            );

            let responses = operation["responses"]
                .as_object()
                .unwrap_or_else(|| panic!("{label} needs a responses object"));
            assert!(!responses.is_empty(), "{label} needs at least one response");
            for (status, response) in responses {
                assert!(
                    status == "default" || status.parse::<u16>().is_ok(),
                    "{label} has invalid response status `{status}`"
                );
                assert!(
                    response.is_object(),
                    "{label} response {status} must be an object"
                );
                assert!(
                    response.get("$ref").is_some() || response.get("description").is_some(),
                    "{label} response {status} needs a $ref or description"
                );
            }

            let security = operation["security"]
                .as_array()
                .unwrap_or_else(|| panic!("{label} needs a security array"));
            for requirement in security {
                let requirement = requirement
                    .as_object()
                    .unwrap_or_else(|| panic!("{label} security entries must be objects"));
                for scheme in requirement.keys() {
                    assert!(
                        schemes.contains_key(scheme),
                        "{label} references unknown security scheme `{scheme}`"
                    );
                }
            }

            let mut path_parameters = BTreeSet::new();
            let mut seen_parameters = BTreeSet::new();
            for parameter in operation
                .get("parameters")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let name = parameter["name"]
                    .as_str()
                    .unwrap_or_else(|| panic!("{label} parameter needs a name"));
                let location = parameter["in"]
                    .as_str()
                    .unwrap_or_else(|| panic!("{label} parameter `{name}` needs an `in`"));
                assert!(
                    seen_parameters.insert((location.to_owned(), name.to_owned())),
                    "{label} repeats {location} parameter `{name}`"
                );
                if location == "path" {
                    assert_eq!(
                        parameter["required"], true,
                        "{label} path parameter `{name}` must be required"
                    );
                    assert!(
                        placeholders.contains(name),
                        "{label} declares path parameter `{name}` not present in the template"
                    );
                    path_parameters.insert(name.to_owned());
                }
            }
            assert_eq!(
                path_parameters, placeholders,
                "{label} must declare every and only template path parameter"
            );
        }
    }
}

#[test]
fn component_schemas_match_protocol_dto_wire_shapes() {
    super::dto::assert_coupling(&parse_generated());
}

#[test]
fn schema_registry_is_unique_and_sorted() {
    let all = schemas();
    let names = all
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>();
    assert!(
        names.windows(2).all(|pair| pair[0] < pair[1]),
        "component schemas must be unique and lexicographically sorted"
    );
}

#[test]
fn every_component_schema_is_reachable_from_the_api_surface() {
    let document = parse_generated();
    let schemas = document["components"]["schemas"]
        .as_object()
        .expect("components.schemas must be an object");

    let mut pending = Vec::new();
    collect_refs(&document["paths"], &mut pending);
    collect_refs(&document["components"]["responses"], &mut pending);

    let mut reachable = BTreeSet::new();
    while let Some(reference) = pending.pop() {
        let Some(name) = reference.strip_prefix("#/components/schemas/") else {
            continue;
        };
        if reachable.insert(name.to_owned()) {
            if let Some(schema) = schemas.get(name) {
                collect_refs(schema, &mut pending);
            }
        }
    }

    let unreachable = schemas
        .keys()
        .filter(|name| !reachable.contains(name.as_str()))
        .collect::<Vec<_>>();
    assert!(
        unreachable.is_empty(),
        "components.schemas has entries unreachable from paths and error responses: {unreachable:?}"
    );
}

fn collect_refs(value: &Value, refs: &mut Vec<String>) {
    match value {
        Value::Object(entries) => {
            if let Some(reference) = entries.get("$ref").and_then(Value::as_str) {
                refs.push(reference.to_owned());
            }
            for child in entries.values() {
                collect_refs(child, refs);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_refs(item, refs);
            }
        }
        _ => {}
    }
}

#[test]
fn manual_operation_contracts_match_claim_and_error_semantics() {
    let document = parse_generated();
    let claim = &document["paths"]["/v1/worker/claim"]["post"];

    let request = &claim["requestBody"]["content"]["application/json"]["schema"];
    let variants = request["oneOf"]
        .as_array()
        .expect("claim request must be a oneOf");
    let refs: Vec<_> = variants
        .iter()
        .map(|branch| branch["$ref"].as_str().unwrap())
        .collect();
    assert_eq!(
        refs,
        vec![
            "#/components/schemas/ClaimTaskRequest",
            "#/components/schemas/ClaimNextRequest",
        ]
    );

    let response = &claim["responses"]["200"]["content"]["application/json"]["schema"];
    let branches = response["oneOf"]
        .as_array()
        .expect("claim response must be a oneOf");
    assert_eq!(
        branches[0]["$ref"],
        "#/components/schemas/ClaimTaskResponse"
    );
    assert_eq!(branches[1]["required"], serde_json::json!(["claimed"]));
    assert_eq!(branches[1]["properties"]["claimed"]["type"], "null");
    assert_eq!(branches[1]["additionalProperties"], false);
    let claim_next_response = &document["paths"]["/v1/worker/claim-next"]["post"]["responses"]
        ["200"]["content"]["application/json"]["schema"];
    assert_eq!(claim_next_response, response);

    let claim_task = &document["components"]["schemas"]["ClaimTaskRequest"];
    assert_eq!(claim_task["required"], serde_json::json!(["taskId"]));
    assert_eq!(claim_task["additionalProperties"], false);
    assert!(claim_task["properties"].get("capabilities").is_some());
    let claim_next = &document["components"]["schemas"]["ClaimNextRequest"];
    assert_eq!(claim_next["additionalProperties"], false);

    for (path, method) in [("/v1/inbox", "post"), ("/v1/prompts/{id}", "put")] {
        let responses = &document["paths"][path][method]["responses"];
        assert!(
            responses.get("404").is_some(),
            "{method} {path} must document 404"
        );
    }

    let lifecycle = document["paths"]["/v1/worker/tasks/{task_id}/lifecycle"]["post"]
        ["description"]
        .as_str()
        .unwrap();
    assert!(lifecycle.contains("409 StaleObservation"));
    assert!(lifecycle.contains("409 InvalidTransition"));
    let update_worker = document["paths"]["/v1/workers/{id}"]["patch"]["description"]
        .as_str()
        .unwrap();
    assert!(update_worker.contains("draining"));
}

#[test]
fn checked_in_spec_matches_the_generator() {
    let generated = generate();
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/api/openapi.yaml");
    if std::env::var_os("UPDATE_OPENAPI").is_some() {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create docs/api directory");
        }
        fs::write(&path, generated.as_bytes()).expect("write docs/api/openapi.yaml");
        return;
    }

    let checked_in = fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!(
            "cannot read {}: {error}\nregenerate with: {UPDATE_HINT}",
            path.display()
        )
    });
    assert_eq!(
        checked_in, generated,
        "docs/api/openapi.yaml is stale; regenerate with: {UPDATE_HINT}"
    );
}

fn parse_generated() -> Value {
    serde_saphyr::from_str(&generate()).expect("generated OpenAPI document must be valid YAML")
}

fn path_placeholders(path: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for segment in path.split('/') {
        if let Some(name) = segment
            .strip_prefix('{')
            .and_then(|rest| rest.strip_suffix('}'))
        {
            assert!(
                names.insert(name.to_owned()),
                "path `{path}` repeats parameter `{name}`"
            );
        }
    }
    names
}

fn assert_refs_resolve(value: &Value, root: &Value, location: &str) {
    match value {
        Value::Object(entries) => {
            if let Some(reference) = entries.get("$ref").and_then(Value::as_str) {
                let pointer = reference
                    .strip_prefix('#')
                    .unwrap_or_else(|| panic!("non-local $ref `{reference}` at {location}"));
                assert!(
                    root.pointer(pointer).is_some(),
                    "unresolved $ref `{reference}` at {location}"
                );
            }
            for (key, child) in entries {
                assert_refs_resolve(child, root, &format!("{location}/{key}"));
            }
        }
        Value::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                assert_refs_resolve(child, root, &format!("{location}/{index}"));
            }
        }
        _ => {}
    }
}
