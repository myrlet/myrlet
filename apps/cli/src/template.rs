//! Variable assignment parsing and recursive JSON string expansion for Bundle templates.

use std::collections::BTreeMap;

use serde_json::Value;

/// Split one `KEY=VALUE` assignment and validate its template-name shape.
pub(crate) fn parse_assignment(raw: &str) -> Result<(String, String), String> {
    let Some((key, value)) = raw.split_once('=') else {
        return Err(format!("--var {raw:?} must use KEY=VALUE"));
    };
    if !valid_key(key) {
        return Err(format!(
            "--var key {key:?} must start with an ASCII letter, digit, or underscore and contain only letters, digits, '_', '-', or '.'"
        ));
    }
    Ok((key.to_owned(), value.to_owned()))
}

/// Parse repeatable `--var KEY=VALUE` assignments into one lookup map.
pub(crate) fn parse_assignments<'a>(
    raw: impl IntoIterator<Item = &'a str>,
) -> Result<BTreeMap<String, String>, String> {
    let mut variables = BTreeMap::new();
    for raw in raw {
        let (key, value) = parse_assignment(raw)?;
        if variables.insert(key.clone(), value).is_some() {
            return Err(format!("--var {key:?} was supplied more than once"));
        }
    }
    Ok(variables)
}

/// Expand `{key}` and `{{key}}` placeholders in every string value of a parsed Bundle.
pub(crate) fn expand_value(
    value: &mut Value,
    variables: &BTreeMap<String, String>,
) -> Result<(), String> {
    match value {
        Value::String(text) => {
            *text = expand_string(text, variables)?;
        }
        Value::Array(items) => {
            for item in items {
                expand_value(item, variables)?;
            }
        }
        Value::Object(object) => {
            for item in object.values_mut() {
                expand_value(item, variables)?;
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
    Ok(())
}

fn expand_string(input: &str, variables: &BTreeMap<String, String>) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut output = String::with_capacity(input.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'{' {
            if bytes.get(index + 1) == Some(&b'{') {
                if let Some(offset) = input[index + 2..].find("}}") {
                    let key = &input[index + 2..index + 2 + offset];
                    if valid_key(key) {
                        let value = variables.get(key).ok_or_else(|| missing(key))?;
                        output.push_str(value);
                        index += 2 + offset + 2;
                        continue;
                    }
                }
            }
            if let Some(offset) = input[index + 1..].find('}') {
                let key = &input[index + 1..index + 1 + offset];
                if valid_key(key) {
                    let value = variables.get(key).ok_or_else(|| missing(key))?;
                    output.push_str(value);
                    index += 1 + offset + 1;
                    continue;
                }
            }
        }
        let character = input[index..]
            .chars()
            .next()
            .expect("index is at a UTF-8 boundary");
        output.push(character);
        index += character.len_utf8();
    }
    Ok(output)
}

fn missing(key: &str) -> String {
    format!("missing bundle variable {key:?}; pass --var {key}=<value>")
}

fn valid_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphanumeric() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn assignments_split_on_the_first_equals_and_reject_bad_keys() {
        assert_eq!(
            parse_assignment("version=1.2=rc1").unwrap(),
            ("version".into(), "1.2=rc1".into())
        );
        assert_eq!(
            parse_assignment("empty=").unwrap(),
            ("empty".into(), String::new())
        );
        assert!(parse_assignment("version").is_err());
        assert!(parse_assignment("=value").is_err());
        assert!(parse_assignment("bad key=value").is_err());
        assert!(parse_assignment("bad{key}=value").is_err());
    }

    #[test]
    fn assignments_reject_duplicate_keys() {
        let error = parse_assignments(["version=1", "version=2"]).unwrap_err();
        assert!(error.contains("version"), "{error}");
    }

    #[test]
    fn expands_single_and_double_braced_placeholders_in_nested_strings() {
        let variables = BTreeMap::from([
            ("version".to_string(), "1.2.0".to_string()),
            ("arch".to_string(), "linux-amd64".to_string()),
        ]);
        let mut value = json!({
            "tasks": [{
                "title": "Build {version}",
                "prompt": "Ship {{version}} for {arch}",
                "metadata": { "nested": ["{version}", 7, true, null] }
            }]
        });
        expand_value(&mut value, &variables).unwrap();
        assert_eq!(value["tasks"][0]["title"], "Build 1.2.0");
        assert_eq!(value["tasks"][0]["prompt"], "Ship 1.2.0 for linux-amd64");
        assert_eq!(value["tasks"][0]["metadata"]["nested"][0], "1.2.0");
        assert_eq!(value["tasks"][0]["metadata"]["nested"][1], 7);
    }

    #[test]
    fn missing_variables_fail_and_json_like_braces_stay_literal() {
        let mut missing = json!("release {version}");
        let error = expand_value(&mut missing, &BTreeMap::new()).unwrap_err();
        assert!(error.contains("version"), "{error}");

        let mut literal = json!(r#"{"version": 1}"#);
        expand_value(&mut literal, &BTreeMap::new()).unwrap();
        assert_eq!(literal, r#"{"version": 1}"#);
    }
}
