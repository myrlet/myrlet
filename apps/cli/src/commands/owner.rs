//! Owner coordination primitives.

use std::io::Write;

use client::Client;

use super::{render, runtime};
use crate::output;
use crate::CliError;

/// `owner brief`: one compact cross-Space operational snapshot.
pub(super) async fn brief<W: Write>(
    client: &Client,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let brief = client.owner_brief().await.map_err(runtime)?;
    render(stdout, &brief, json, |out| output::owner_brief(out, &brief))
}
