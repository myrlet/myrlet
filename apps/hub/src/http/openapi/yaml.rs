//! Deterministic YAML emission for the generated OpenAPI document.
//!
//! Mapping order is the caller's insertion order, and every string is emitted as a
//! JSON-compatible double-quoted scalar, so equal trees always yield identical bytes.

/// One YAML value in insertion order.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Bool(bool),
    Int(i64),
    Str(String),
    Seq(Vec<Node>),
    Map(Vec<(String, Node)>),
}

pub fn boolean(value: bool) -> Node {
    Node::Bool(value)
}

pub fn int(value: i64) -> Node {
    Node::Int(value)
}

pub fn string(value: impl Into<String>) -> Node {
    Node::Str(value.into())
}

pub fn seq(items: Vec<Node>) -> Node {
    Node::Seq(items)
}

pub fn map(entries: Vec<(&str, Node)>) -> Node {
    Node::Map(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

pub fn map_owned(entries: Vec<(String, Node)>) -> Node {
    Node::Map(entries)
}

/// Render a complete document tree as block YAML with a trailing newline.
pub fn render(node: &Node) -> String {
    let mut out = String::new();
    match node {
        Node::Map(entries) if !entries.is_empty() => write_map(entries, 0, &mut out),
        other => {
            out.push_str(&inline(other));
            out.push('\n');
        }
    }
    out
}

fn write_map(entries: &[(String, Node)], indent: usize, out: &mut String) {
    for (key, value) in entries {
        push_indent(indent, out);
        out.push_str(&mapping_key(key));
        out.push(':');
        write_after_key(value, indent, out);
    }
}

fn write_seq(items: &[Node], indent: usize, out: &mut String) {
    for item in items {
        push_indent(indent, out);
        out.push('-');
        write_after_key(item, indent, out);
    }
}

/// Write a value after `key:` or `-`, either inline or as an indented block.
fn write_after_key(value: &Node, indent: usize, out: &mut String) {
    match value {
        Node::Map(entries) if !entries.is_empty() => {
            out.push('\n');
            write_map(entries, indent + 2, out);
        }
        Node::Seq(items) if !items.is_empty() => {
            out.push('\n');
            write_seq(items, indent + 2, out);
        }
        other => {
            out.push(' ');
            out.push_str(&inline(other));
            out.push('\n');
        }
    }
}

fn push_indent(indent: usize, out: &mut String) {
    for _ in 0..indent {
        out.push(' ');
    }
}

fn inline(node: &Node) -> String {
    match node {
        Node::Bool(value) => value.to_string(),
        Node::Int(value) => value.to_string(),
        Node::Str(value) => quote(value),
        Node::Seq(items) if items.is_empty() => "[]".to_owned(),
        Node::Map(entries) if entries.is_empty() => "{}".to_owned(),
        _ => unreachable!("non-empty collections are always emitted as blocks"),
    }
}

fn mapping_key(key: &str) -> String {
    let simple = key
        .bytes()
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic())
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        && !matches!(key, "true" | "false" | "null" | "yes" | "no" | "on" | "off");
    if simple {
        key.to_owned()
    } else {
        quote(key)
    }
}

fn quote(value: &str) -> String {
    serde_json::to_string(value).expect("a string always serializes as JSON")
}
