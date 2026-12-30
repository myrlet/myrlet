//! Cold-start orientation from existing global reads.

use std::io::Write;

use client::{Client, ClientError};
use protocol::{Document, Prompt, RoleListResponse, SpaceId, SpaceListResponse, StatsResponse};
use serde::Serialize;

use super::{render, runtime};
use crate::{output, CliError};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Brief {
    hub_prompt: Prompt,
    #[serde(skip_serializing_if = "Option::is_none")]
    owner_prompt: Option<Prompt>,
    #[serde(flatten)]
    spaces: SpaceListResponse,
    #[serde(flatten)]
    roles: RoleListResponse,
    stats: StatsResponse,
    #[serde(skip_serializing_if = "Option::is_none")]
    space_prompt: Option<Prompt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    memory: Option<Document>,
    #[serde(skip_serializing_if = "Option::is_none")]
    board: Option<Document>,
}

async fn optional_prompt(client: &Client, id: &str) -> Result<Option<Prompt>, ClientError> {
    match client.get_prompt(id).await {
        Ok(prompt) => Ok(Some(prompt)),
        Err(ClientError::Http { status: 404, .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

async fn document(client: &Client, id: String) -> Result<Option<Document>, ClientError> {
    match client.get_document(&id).await {
        Ok(doc) => Ok((doc.revision > 0).then_some(doc)),
        Err(ClientError::Http {
            status: 403 | 404, ..
        }) => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) async fn execute<W: Write>(
    client: &Client,
    space_id: Option<SpaceId>,
    owner: bool,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let (hub_prompt, spaces, roles, stats, owner_prompt) = tokio::try_join!(
        client.get_prompt("hub"),
        client.list_spaces(),
        client.list_roles(),
        client.stats(),
        async {
            if owner {
                optional_prompt(client, "owner").await
            } else {
                Ok(None)
            }
        },
    )
    .map_err(runtime)?;
    let mut brief = Brief {
        hub_prompt,
        owner_prompt,
        spaces,
        roles,
        stats,
        space_prompt: None,
        memory: None,
        board: None,
    };
    if let Some(space) = space_id {
        let id = format!("space:{space}");
        let (prompt, memory, board) = tokio::join!(
            optional_prompt(client, &id),
            document(client, format!("{id}:memory")),
            document(client, format!("{id}:board")),
        );
        brief.space_prompt = prompt.map_err(runtime)?;
        brief.memory = memory.map_err(runtime)?;
        brief.board = board.map_err(runtime)?;
    }
    render(stdout, &brief, json, |out| {
        writeln!(out, "# prompt:hub\n{}", brief.hub_prompt.text)?;
        if let Some(prompt) = &brief.owner_prompt {
            writeln!(out, "\n# prompt:owner\n{}", prompt.text)?;
        }
        writeln!(out, "\n# Spaces")?;
        output::space_list(out, &brief.spaces)?;
        writeln!(out, "\n# Roles")?;
        output::role_list(out, &brief.roles)?;
        if let Some(prompt) = &brief.space_prompt {
            writeln!(out, "\n# prompt:{}\n{}", prompt.id, prompt.text)?;
        }
        for doc in [&brief.memory, &brief.board].into_iter().flatten() {
            writeln!(out, "\n# doc:{}\n{}", doc.id, doc.markdown)?;
        }
        writeln!(out, "\n# Stats")?;
        output::stats(out, &brief.stats)
    })
}
