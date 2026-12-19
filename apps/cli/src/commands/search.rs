//! Execution of the read-only `myrlet search` command.

use std::io::Write;

use client::Client;
use protocol::{SearchKind, SpaceId};

use super::{render, runtime};
use crate::output::sanitize_terminal;
use crate::CliError;

pub(super) async fn execute<W: Write>(
    client: &Client,
    query: String,
    space_id: Option<SpaceId>,
    kind: Option<SearchKind>,
    limit: Option<u8>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let response = client
        .search(&query, space_id.as_ref(), kind, limit)
        .await
        .map_err(runtime)?;
    render(stdout, &response, json, |out| {
        if response.results.is_empty() {
            return writeln!(out, "No matches.");
        }
        for result in &response.results {
            let space = result.space_id.as_ref().map_or_else(
                || "-".to_string(),
                |space| sanitize_terminal(space.as_str()),
            );
            writeln!(
                out,
                "{}  {}  space={}  time={}",
                result.kind.as_str(),
                sanitize_terminal(&result.id),
                space,
                result.timestamp_ms
            )?;
            writeln!(out, "  {}", sanitize_terminal(&result.snippet))?;
        }
        Ok(())
    })
}
