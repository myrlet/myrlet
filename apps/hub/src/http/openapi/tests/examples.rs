use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::parse_generated;

const FIXTURES: &[(&str, &str)] = &[
    ("activity-page.json", "ActivityPage"),
    ("capabilities.json", "CapabilityListResponse"),
    ("error.json", "ErrorResponse"),
    ("hub-event.json", "array:HubEventEnvelope"),
    ("inbox-page.json", "InboxPage"),
    ("prompt-record.json", "Prompt"),
    ("prompts.json", "PromptListResponse"),
    ("round-detail.json", "RoundDetail"),
    ("round-page.json", "RoundPage"),
    ("security-trust.json", "SecurityTrustSettings"),
    ("snapshot-task-summary.json", "SnapshotTaskSummary"),
    ("snapshot.json", "GlobalSnapshot"),
    ("space-grants.json", "SpaceGrantListResponse"),
    ("space-list.json", "SpaceListResponse"),
    ("task-eligibility.json", "TaskEligibility"),
    ("task-list.json", "TaskListResponse"),
    ("task-read.json", "array:TaskReadResponse"),
    ("task-record-coordination.json", "TaskRecord"),
    ("task-record.json", "TaskRecord"),
    ("worker-detail.json", "WorkerDetailView"),
    ("worker-inventory.json", "WorkerInventory"),
];

#[test]
fn shared_protocol_fixtures_match_component_schemas() {
    let document = parse_generated();
    let fixtures = fixture_dir("../../apps/web/src/test/fixtures/protocol");

    for (name, schema_name) in FIXTURES {
        let fixture = load_fixture(&fixtures, name);
        assert_matches(&document, &fixture, schema_name, name);
    }
}

#[test]
fn protocol_command_and_reply_fixtures_match_component_schemas() {
    let document = parse_generated();
    let fixtures = fixture_dir("../../crates/protocol/tests/fixtures");

    let requests = load_fixture(&fixtures, "requests.json");
    for (member, schema_name) in [
        ("submitCoordination", "TaskDefinition"),
        ("submitExecution", "TaskDefinition"),
        ("draft", "TaskDefinition"),
        ("patch", "array:PendingTaskUpdate"),
        ("cancel", "CancelTaskRequest"),
        ("bundleImport", "TaskBundleImportRequest"),
        ("control", "array:TaskControlRequest"),
    ] {
        assert_matches(
            &document,
            &requests[member],
            schema_name,
            &format!("requests.json:{member}"),
        );
    }

    let receipts = load_fixture(&fixtures, "receipts.json");
    for (member, schema_name) in [
        ("submit", "SubmitTaskResponse"),
        ("submitCoordination", "SubmitTaskResponse"),
        ("draft", "TaskReceipt"),
        ("patch", "TaskReceipt"),
        ("cancel", "TaskReceipt"),
        ("takeOwnership", "TaskReceipt"),
        ("trigger", "TriggerTaskResponse"),
        ("bundleImport", "TaskBundleImportResponse"),
    ] {
        assert_matches(
            &document,
            &receipts[member],
            schema_name,
            &format!("receipts.json:{member}"),
        );
    }

    let replies = load_fixture(&fixtures, "control-replies.json");
    assert_matches(
        &document,
        &replies,
        "array:TaskControlReply",
        "control-replies.json",
    );

    let errors = load_fixture(&fixtures, "errors.json");
    for (index, entry) in errors
        .as_array()
        .expect("errors fixture must be an array")
        .iter()
        .enumerate()
    {
        assert_matches(
            &document,
            &entry["body"],
            "ErrorResponse",
            &format!("errors.json[{index}].body"),
        );
    }
}

fn fixture_dir(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn load_fixture(dir: &Path, name: &str) -> Value {
    let raw = fs::read_to_string(dir.join(name))
        .unwrap_or_else(|error| panic!("read fixture {name}: {error}"));
    serde_json::from_str(&raw).unwrap_or_else(|error| panic!("parse fixture {name}: {error}"))
}

fn assert_matches(document: &Value, fixture: &Value, schema_name: &str, label: &str) {
    let schema = if let Some(item) = schema_name.strip_prefix("array:") {
        json!({
            "type": "array",
            "items": { "$ref": format!("#/components/schemas/{item}") }
        })
    } else {
        json!({ "$ref": format!("#/components/schemas/{schema_name}") })
    };
    validate(&schema, fixture, document, label)
        .unwrap_or_else(|error| panic!("fixture {label} does not match {schema_name}: {error}"));
}

fn validate(schema: &Value, value: &Value, root: &Value, path: &str) -> Result<(), String> {
    validate_composed(schema, value, root, path, false)
}

fn validate_composed(
    schema: &Value,
    value: &Value,
    root: &Value,
    path: &str,
    defer_closed: bool,
) -> Result<(), String> {
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        let pointer = reference
            .strip_prefix('#')
            .ok_or_else(|| format!("{path}: non-local $ref `{reference}`"))?;
        let target = root
            .pointer(pointer)
            .ok_or_else(|| format!("{path}: unresolved $ref `{reference}`"))?;
        return validate_composed(target, value, root, path, defer_closed);
    }

    if let Some(types) = schema.get("type") {
        let matches = match types {
            Value::String(expected) => matches_type(expected, value),
            Value::Array(expected) => expected
                .iter()
                .filter_map(Value::as_str)
                .any(|expected| matches_type(expected, value)),
            _ => false,
        };
        if !matches {
            return Err(format!("{path}: expected type {types}, got {value}"));
        }
    }

    if let Some(expected) = schema.get("const") {
        if value != expected {
            return Err(format!("{path}: expected const {expected}, got {value}"));
        }
    }

    if let Some(values) = schema.get("enum").and_then(Value::as_array) {
        if !values.contains(value) {
            return Err(format!("{path}: {value} is not one of {values:?}"));
        }
    }

    if let Some(variants) = schema.get("oneOf").and_then(Value::as_array) {
        let results = variants
            .iter()
            .map(|variant| validate_composed(variant, value, root, path, defer_closed))
            .collect::<Vec<_>>();
        let matches = results.iter().filter(|result| result.is_ok()).count();
        if matches != 1 {
            let errors = results
                .iter()
                .filter_map(|result| result.as_ref().err())
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("; ");
            return Err(format!(
                "{path}: expected exactly one oneOf match, got {matches} ({errors})"
            ));
        }
    }

    if let Some(parts) = schema.get("allOf").and_then(Value::as_array) {
        for part in parts {
            validate_composed(part, value, root, path, true)?;
        }
    }

    if let Some(number) = value.as_i64() {
        if let Some(minimum) = schema.get("minimum").and_then(Value::as_i64) {
            if number < minimum {
                return Err(format!("{path}: {number} is below minimum {minimum}"));
            }
        }
        if let Some(maximum) = schema.get("maximum").and_then(Value::as_i64) {
            if number > maximum {
                return Err(format!("{path}: {number} is above maximum {maximum}"));
            }
        }
    }

    if let Some(text) = value.as_str() {
        let length = text.chars().count() as u64;
        if let Some(minimum) = schema.get("minLength").and_then(Value::as_u64) {
            if length < minimum {
                return Err(format!("{path}: string length {length} is below {minimum}"));
            }
        }
        if let Some(maximum) = schema.get("maxLength").and_then(Value::as_u64) {
            if length > maximum {
                return Err(format!("{path}: string length {length} is above {maximum}"));
            }
        }
    }

    if let Some(array) = value.as_array() {
        if let Some(items) = schema.get("items") {
            for (index, item) in array.iter().enumerate() {
                validate_composed(items, item, root, &format!("{path}/{index}"), false)?;
            }
        }
    }

    if let Some(object) = value.as_object() {
        if let Some(required) = schema.get("required").and_then(Value::as_array) {
            for name in required.iter().filter_map(Value::as_str) {
                if !object.contains_key(name) {
                    return Err(format!("{path}: missing required property `{name}`"));
                }
            }
        }
        if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
            for (name, child) in object {
                if let Some(child_schema) = properties.get(name) {
                    validate_composed(child_schema, child, root, &format!("{path}/{name}"), false)?;
                } else if let Some(additional) = schema.get("additionalProperties") {
                    if additional == false && !defer_closed {
                        return Err(format!("{path}: unexpected property `{name}`"));
                    }
                    if additional.is_object() {
                        validate_composed(
                            additional,
                            child,
                            root,
                            &format!("{path}/{name}"),
                            false,
                        )?;
                    }
                }
            }
        }
        if !defer_closed {
            if let ObjectShape::Closed(allowed) = object_shape(schema, root) {
                for name in object.keys() {
                    if !allowed.contains(name) {
                        return Err(format!(
                            "{path}: unexpected property `{name}` not declared by a closed object schema"
                        ));
                    }
                }
            }
        }
    }

    Ok(())
}

enum ObjectShape {
    NotObject,
    Closed(BTreeSet<String>),
    Open,
}

fn object_shape(schema: &Value, root: &Value) -> ObjectShape {
    object_shape_inner(schema, root, &mut BTreeSet::new())
}

fn object_shape_inner(
    schema: &Value,
    root: &Value,
    visiting: &mut BTreeSet<String>,
) -> ObjectShape {
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        let Some(pointer) = reference.strip_prefix('#') else {
            return ObjectShape::Open;
        };
        if !visiting.insert(reference.to_owned()) {
            return ObjectShape::Open;
        }
        let shape = root
            .pointer(pointer)
            .map(|target| object_shape_inner(target, root, visiting))
            .unwrap_or(ObjectShape::Open);
        visiting.remove(reference);
        return shape;
    }

    if schema.get("additionalProperties").is_some() {
        return ObjectShape::Open;
    }

    if let Some(types) = schema.get("type") {
        let allows_object = match types {
            Value::String(expected) => expected == "object",
            Value::Array(expected) => expected.iter().any(|value| value == "object"),
            _ => false,
        };
        if !allows_object {
            return ObjectShape::NotObject;
        }
    }

    let mut closed = None;
    if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
        closed = Some(properties.keys().cloned().collect::<BTreeSet<_>>());
    }

    if let Some(parts) = schema.get("allOf").and_then(Value::as_array) {
        let mut merged = BTreeSet::new();
        let mut saw_object = false;
        for part in parts {
            match object_shape_inner(part, root, visiting) {
                ObjectShape::Open => return ObjectShape::Open,
                ObjectShape::Closed(properties) => {
                    saw_object = true;
                    merged.extend(properties);
                }
                ObjectShape::NotObject => {}
            }
        }
        if saw_object {
            closed = Some(
                closed
                    .unwrap_or_default()
                    .into_iter()
                    .chain(merged)
                    .collect(),
            );
        }
    }

    if let Some(variants) = schema.get("oneOf").and_then(Value::as_array) {
        let mut merged = BTreeSet::new();
        let mut saw_object = false;
        for variant in variants {
            match object_shape_inner(variant, root, visiting) {
                ObjectShape::Open => return ObjectShape::Open,
                ObjectShape::Closed(properties) => {
                    saw_object = true;
                    merged.extend(properties);
                }
                ObjectShape::NotObject => {}
            }
        }
        if saw_object {
            closed = Some(
                closed
                    .unwrap_or_default()
                    .into_iter()
                    .chain(merged)
                    .collect(),
            );
        }
    }

    match closed {
        Some(properties) => ObjectShape::Closed(properties),
        None => ObjectShape::Open,
    }
}

fn matches_type(expected: &str, value: &Value) -> bool {
    match expected {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        _ => false,
    }
}
