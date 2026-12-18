//! Execution of coordinator Document operations: `show doc:<id>` and
//! `update doc:<id> --file <path> --expected-revision <n>`.

use std::io::Write;

use client::Client;
use protocol::PutDocumentRequest;

use super::{render, runtime};
use crate::args::UpdateCommand;
use crate::output;
use crate::CliError;

/// `show doc:<id>`: the Markdown text verbatim, `--json` document, `--revisions` history,
/// or `--revision <n>` for one retained prior revision.
pub(super) async fn show<W: Write>(
    client: &Client,
    id: String,
    revisions: bool,
    revision: Option<u64>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    if revisions {
        let list = client.list_document_revisions(&id).await.map_err(runtime)?;
        return render(stdout, &list, json, |out| {
            output::document_revision_list(out, &list)
        });
    }
    if let Some(number) = revision {
        let record = client
            .get_document_revision(&id, number)
            .await
            .map_err(runtime)?;
        return render(stdout, &record, json, |out| {
            out.write_all(record.markdown.as_bytes())
        });
    }
    let document = client.get_document(&id).await.map_err(runtime)?;
    render(stdout, &document, json, |out| {
        out.write_all(document.markdown.as_bytes())
    })
}

/// `update doc:<id> --file <path> --expected-revision <n>`.
pub(super) async fn update<W: Write>(
    client: &Client,
    command: UpdateCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let UpdateCommand::Document {
        id,
        file,
        expected_revision,
    } = command
    else {
        return Err(CliError::Runtime(
            "internal error: non-Document update routed to Document execution".into(),
        ));
    };
    let markdown = std::fs::read_to_string(&file).map_err(|error| {
        CliError::Runtime(format!("document file {file:?} could not be read: {error}"))
    })?;
    let document = client
        .put_document(
            &id,
            &PutDocumentRequest {
                markdown,
                expected_revision,
            },
        )
        .await
        .map_err(runtime)?;
    render(stdout, &document, json, |out| {
        output::document_saved(out, &document)
    })
}
