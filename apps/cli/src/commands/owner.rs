//! Owner Task management primitives.

use std::io::Write;

use client::Client;

use super::{render, runtime};
use crate::output;
use crate::CliError;

/// `owner brief`: one compact cross-Space operational snapshot.
pub(super) async fn brief<W: Write>(
    client: &Client,
    inbox_cursor: Option<&str>,
    mentions_cursor: Option<&str>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let brief = client
        .owner_brief_with_cursors(inbox_cursor, mentions_cursor)
        .await
        .map_err(runtime)?;
    render(stdout, &brief, json, |out| output::owner_brief(out, &brief))
}
