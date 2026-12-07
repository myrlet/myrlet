//! Execution of scoped Prompt management: `list prompts`, `show prompt:<scope>`,
//! `update prompt:<scope> --file`, and `delete prompt:<scope>`.

use std::io::Write;

use myrlet_client::Client;
use myrlet_protocol::PutPromptRequest;

use super::{render, runtime};
use crate::args::UpdateCommand;
use crate::output;
use crate::CliError;

pub(super) async fn list<W: Write>(
    client: &Client,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let list = client.list_prompts().await.map_err(runtime)?;
    render(stdout, &list, json, |out| output::prompt_list(out, &list))
}

/// `show prompt:<scope>`: the Markdown text verbatim, or the full record with `--json`.
pub(super) async fn show<W: Write>(
    client: &Client,
    id: String,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let prompt = client.get_prompt(&id).await.map_err(runtime)?;
    render(stdout, &prompt, json, |out| {
        out.write_all(prompt.text.as_bytes())
    })
}

pub(super) async fn update<W: Write>(
    client: &Client,
    command: UpdateCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let UpdateCommand::Prompt { id, file } = command else {
        return Err(CliError::Runtime(
            "internal error: non-Prompt update routed to Prompt execution".into(),
        ));
    };
    let text = std::fs::read_to_string(&file).map_err(|error| {
        CliError::Runtime(format!("prompt file {file:?} could not be read: {error}"))
    })?;
    let prompt = client
        .put_prompt(&id, &PutPromptRequest { text })
        .await
        .map_err(runtime)?;
    render(stdout, &prompt, json, |out| {
        output::prompt_saved(out, &prompt)
    })
}

pub(super) async fn delete<W: Write>(
    client: &Client,
    id: String,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let response = client.delete_prompt(&id).await.map_err(runtime)?;
    render(stdout, &response, json, |out| {
        output::prompt_removed(out, &response)
    })
}
