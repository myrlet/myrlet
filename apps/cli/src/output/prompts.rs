//! Human rendering for scoped Prompt commands.

use std::io::{self, Write};

use myrlet_protocol::{DeletePromptResponse, Prompt, PromptListResponse};

/// Print the configured Prompts as `ID | NAME | BYTES | SOURCE | UPDATED`.
pub fn prompt_list<W: Write>(out: &mut W, list: &PromptListResponse) -> io::Result<()> {
    if list.prompts.is_empty() {
        return writeln!(out, "Prompts: none");
    }
    writeln!(out, "ID | NAME | BYTES | SOURCE | UPDATED")?;
    for prompt in &list.prompts {
        writeln!(
            out,
            "{:<28} {:<16} {:>6} {:<15} {:>14}",
            super::sanitize_terminal(&prompt.id),
            super::sanitize_terminal(&prompt.name),
            prompt.byte_length,
            if prompt.is_default {
                "Myrlet default"
            } else {
                "custom"
            },
            prompt.updated_at_ms
        )?;
    }
    Ok(())
}

/// Print one created or replaced Prompt record.
pub fn prompt_saved<W: Write>(out: &mut W, prompt: &Prompt) -> io::Result<()> {
    writeln!(out, "Prompt: {}", super::sanitize_terminal(&prompt.id))?;
    writeln!(out, "Name: {}", super::sanitize_terminal(&prompt.name))?;
    writeln!(out, "Bytes: {}", prompt.text.len())?;
    writeln!(out, "CreatedAtMs: {}", prompt.created_at_ms)?;
    writeln!(out, "UpdatedAtMs: {}", prompt.updated_at_ms)
}

/// Print one deleted Prompt acknowledgement.
pub fn prompt_removed<W: Write>(out: &mut W, response: &DeletePromptResponse) -> io::Result<()> {
    writeln!(
        out,
        "Removed prompt {} (removed: {})",
        super::sanitize_terminal(&response.id),
        response.removed
    )
}
