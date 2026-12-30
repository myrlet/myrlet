//! Shared output rendering and JSON input helpers for command domains.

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
    let text = crate::input::read_file_text(
        path,
        protocol::MAX_REQUEST_BODY_BYTES,
        &format!("JSON file {path:?}"),
    )?;
    serde_json::from_str(&text)
        .map_err(|error| CliError::Runtime(format!("failed to decode {path}: {error}")))
}
