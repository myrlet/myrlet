//! Shared output rendering and JSON input helpers for command domains.

use std::fs;
use std::io::{self, Write};

use crate::CliError;

/// Render either the serialized JSON value or the domain's human text.
pub(crate) fn render<W: Write, T: serde::Serialize>(
    out: &mut W,
    value: &T,
    json: bool,
    text: impl FnOnce(&mut W) -> io::Result<()>,
) -> Result<(), CliError> {
    let result = if json {
        crate::output::to_json(out, value)
    } else {
        text(out)
    };
    result.map_err(|error| CliError::Runtime(error.to_string()))
}

pub(crate) fn render_result(result: io::Result<()>) -> Result<(), CliError> {
    result.map_err(|error| CliError::Runtime(error.to_string()))
}

pub(crate) fn read_json<T: serde::de::DeserializeOwned>(path: &str) -> Result<T, CliError> {
    let text = fs::read_to_string(path)
        .map_err(|error| CliError::Runtime(format!("failed to read {path}: {error}")))?;
    serde_json::from_str(&text)
        .map_err(|error| CliError::Runtime(format!("failed to decode {path}: {error}")))
}
