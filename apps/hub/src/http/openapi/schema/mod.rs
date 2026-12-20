//! Schema helpers and registry for the generated OpenAPI components.

pub mod collab;
pub mod common;
pub mod reports;
pub mod tasks;
pub mod webhooks;
pub mod workers;

use super::yaml::{boolean, int, map, map_owned, seq, string, Node};

/// One named component schema.
pub type Schema = (String, Node);

pub fn named(name: &str, schema: Node) -> Schema {
    (name.to_owned(), schema)
}

pub fn schemas() -> Vec<Schema> {
    let mut all = Vec::new();
    all.extend(common::schemas());
    all.extend(tasks::schemas());
    all.extend(reports::schemas());
    all.extend(workers::schemas());
    all.extend(collab::schemas());
    all.extend(webhooks::schemas());
    all.sort_by(|left, right| left.0.cmp(&right.0));
    all
}

pub fn ref_(name: &str) -> Node {
    map(vec![(
        "$ref",
        string(format!("#/components/schemas/{name}")),
    )])
}

pub fn nullable_ref(name: &str) -> Node {
    nullable(ref_(name))
}

pub fn nullable(node: Node) -> Node {
    one_of(vec![node, null_type()])
}

pub fn null_type() -> Node {
    map(vec![("type", string("null"))])
}

pub fn string_schema() -> Node {
    map(vec![("type", string("string"))])
}

pub fn nullable_string() -> Node {
    typed(&["string", "null"], None)
}

pub fn string_enum(values: &[&str]) -> Node {
    map(vec![
        ("type", string("string")),
        (
            "enum",
            seq(values.iter().map(|value| string(*value)).collect()),
        ),
    ])
}

pub fn tagged_const(value: &str) -> Node {
    map(vec![("type", string("string")), ("const", string(value))])
}

pub fn patterned(pattern: &str, description: &str) -> Node {
    describe(
        map(vec![
            ("type", string("string")),
            ("pattern", string(pattern)),
        ]),
        description,
    )
}

pub fn int64() -> Node {
    typed(&["integer"], Some("int64"))
}

pub fn nullable_int64() -> Node {
    typed(&["integer", "null"], Some("int64"))
}

pub fn uint64() -> Node {
    map(vec![
        ("type", string("integer")),
        ("format", string("int64")),
        ("minimum", int(0)),
    ])
}

pub fn nullable_uint64() -> Node {
    map(vec![
        ("type", seq(vec![string("integer"), string("null")])),
        ("format", string("int64")),
        ("minimum", int(0)),
    ])
}

pub fn uint32() -> Node {
    map(vec![
        ("type", string("integer")),
        ("format", string("int32")),
        ("minimum", int(0)),
    ])
}

pub fn nullable_uint32() -> Node {
    map(vec![
        ("type", seq(vec![string("integer"), string("null")])),
        ("format", string("int32")),
        ("minimum", int(0)),
    ])
}

pub fn nullable_number() -> Node {
    typed(&["number", "null"], None)
}

pub fn boolean_schema() -> Node {
    map(vec![("type", string("boolean"))])
}

pub fn nullable_boolean() -> Node {
    typed(&["boolean", "null"], None)
}

fn typed(types: &[&str], format: Option<&str>) -> Node {
    let mut entries = vec![(
        "type",
        if types.len() == 1 {
            string(types[0])
        } else {
            seq(types.iter().map(|value| string(*value)).collect())
        },
    )];
    if let Some(format) = format {
        entries.push(("format", string(format)));
    }
    map(entries)
}

pub fn array_of(items: Node) -> Node {
    map(vec![("type", string("array")), ("items", items)])
}

pub fn nullable_array_of(items: Node) -> Node {
    map(vec![
        ("type", seq(vec![string("array"), string("null")])),
        ("items", items),
    ])
}

pub fn map_of(values: Node) -> Node {
    map(vec![
        ("type", string("object")),
        ("additionalProperties", values),
    ])
}

pub fn json_value() -> Node {
    describe(map(vec![]), "Any JSON value.")
}

/// Build a closed object schema in insertion order.
pub fn object(required: &[&str], properties: &[(&str, Node)]) -> Node {
    object_owned(
        required,
        properties
            .iter()
            .map(|(name, schema)| ((*name).to_owned(), schema.clone()))
            .collect(),
    )
}

pub fn object_owned(required: &[&str], properties: Vec<(String, Node)>) -> Node {
    let mut entries = vec![("type", string("object"))];
    if !required.is_empty() {
        entries.push((
            "required",
            seq(required.iter().map(|name| string(*name)).collect()),
        ));
    }
    entries.push(("properties", map_owned(properties)));
    map(entries)
}

pub fn all_of(parts: Vec<Node>) -> Node {
    map(vec![("allOf", seq(parts))])
}

pub fn one_of(parts: Vec<Node>) -> Node {
    map(vec![("oneOf", seq(parts))])
}

/// A `oneOf` of named component schemas selected by one discriminator property.
pub fn tagged_union(property: &str, variants: &[(&str, &str)]) -> Node {
    let references = variants.iter().map(|(_, schema)| ref_(schema)).collect();
    let mapping = variants
        .iter()
        .map(|(value, schema)| {
            (
                (*value).to_owned(),
                string(format!("#/components/schemas/{schema}")),
            )
        })
        .collect();
    map(vec![
        ("oneOf", seq(references)),
        (
            "discriminator",
            map(vec![
                ("propertyName", string(property)),
                ("mapping", map_owned(mapping)),
            ]),
        ),
    ])
}

/// Append `additionalProperties: false` to a generated object schema.
pub fn closed(node: Node) -> Node {
    match node {
        Node::Map(mut entries) => {
            entries.retain(|(key, _)| key != "additionalProperties");
            entries.push(("additionalProperties".to_owned(), boolean(false)));
            Node::Map(entries)
        }
        other => other,
    }
}

pub fn describe(node: Node, description: &str) -> Node {
    match node {
        Node::Map(mut entries) => {
            entries.retain(|(key, _)| key != "description");
            entries.push(("description".to_owned(), string(description)));
            Node::Map(entries)
        }
        other => other,
    }
}

pub fn with_minimum(node: Node, minimum: i64) -> Node {
    match node {
        Node::Map(mut entries) => {
            entries.retain(|(key, _)| key != "minimum");
            entries.push(("minimum".to_owned(), int(minimum)));
            Node::Map(entries)
        }
        other => other,
    }
}
