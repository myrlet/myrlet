//! Human rendering for coordinator Document commands.

use std::io::{self, Write};

use protocol::{Document, DocumentAuthor, DocumentRevisionListResponse};

/// Print one saved Document record.
pub fn document_saved<W: Write>(out: &mut W, document: &Document) -> io::Result<()> {
    writeln!(out, "Document: {}", super::sanitize_terminal(&document.id))?;
    writeln!(
        out,
        "SpaceId: {}",
        document.space_id.as_ref().map_or_else(
            || "none".to_string(),
            |id| super::sanitize_terminal(id.as_str())
        )
    )?;
    writeln!(out, "Revision: {}", document.revision)?;
    if let Some(author) = &document.updated_by {
        writeln!(out, "UpdatedBy: {}", author_label(author))?;
    }
    if let Some(updated_at_ms) = document.updated_at_ms {
        writeln!(out, "UpdatedAtMs: {updated_at_ms}")?;
    }
    Ok(())
}

/// Print retained prior revisions, newest first, each with its Markdown.
pub fn document_revision_list<W: Write>(
    out: &mut W,
    list: &DocumentRevisionListResponse,
) -> io::Result<()> {
    if list.revisions.is_empty() {
        return writeln!(out, "Revisions: none");
    }
    for (index, revision) in list.revisions.iter().enumerate() {
        if index > 0 {
            writeln!(out)?;
        }
        writeln!(out, "Revision: {}", revision.revision)?;
        writeln!(out, "UpdatedBy: {}", author_label(&revision.updated_by))?;
        writeln!(out, "SavedAtMs: {}", revision.saved_at_ms)?;
        writeln!(out, "---")?;
        out.write_all(revision.markdown.as_bytes())?;
        if !revision.markdown.ends_with('\n') {
            writeln!(out)?;
        }
    }
    Ok(())
}

fn author_label(author: &DocumentAuthor) -> String {
    match author {
        DocumentAuthor::Admin => "admin".to_string(),
        DocumentAuthor::Worker { worker_id } => {
            format!("worker:{}", super::sanitize_terminal(worker_id.as_str()))
        }
    }
}
