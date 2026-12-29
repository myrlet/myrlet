//! Offline `myrlet mcp config` snippet rendering.

use std::io::Write;

use serde_json::json;

use super::super::{render_result, Env};
use crate::CliError;

/// Print a ready-to-paste stdio MCP client configuration snippet without touching
/// credentials or the network.
pub(in crate::commands) fn config<W: Write>(
    env: &Env<'_>,
    client: crate::args::McpConfigClient,
    json_output: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let home = env.home.ok_or_else(|| {
        CliError::Usage(
            "MYRLET_HOME is required to render an MCP config snippet (or set HOME/XDG_CONFIG_HOME)"
                .to_owned(),
        )
    })?;
    let home = protocol::MyrletHome::resolve(Some(std::path::Path::new(home)))
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    let home = home.root().to_string_lossy();
    let hub_url = protocol::canonical_origin(env.hub_url).ok_or_else(|| {
        CliError::Usage(
            "the Hub URL (MYRLET_HUB_URL) must be an absolute http(s) Hub URL".to_owned(),
        )
    })?;
    let hub_json =
        serde_json::to_string(&hub_url).map_err(|error| CliError::Runtime(error.to_string()))?;
    let home_json = serde_json::to_string(home.as_ref())
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    let snippet = match client {
        crate::args::McpConfigClient::Claude | crate::args::McpConfigClient::Cursor => format!(
            "{{\n  \"mcpServers\": {{\n    \"myrlet\": {{\n      \"command\": \"myrlet\",\n      \"args\": [\"mcp\"],\n      \"env\": {{\n        \"MYRLET_HUB_URL\": {hub_json},\n        \"MYRLET_HOME\": {home_json}\n      }}\n    }}\n  }}\n}}\n"
        ),
        crate::args::McpConfigClient::Codex => format!(
            "[mcp_servers.myrlet]\ncommand = \"myrlet\"\nargs = [\"mcp\"]\nenv = {{ MYRLET_HUB_URL = {hub_json}, MYRLET_HOME = {home_json} }}\n"
        ),
    };
    if json_output {
        return render_result(crate::output::to_json(
            stdout,
            &json!({ "snippet": snippet }),
        ));
    }
    render_result(
        stdout
            .write_all(snippet.as_bytes())
            .and_then(|()| stdout.flush()),
    )
}
