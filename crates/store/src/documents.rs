//! Coordinator-only Hub Memory, Space Board, and Space Memory documents.
//!
//! Every read and write rechecks Admin or Owner-tier authority before touching stored rows.
//! Writes update one Document and archive/prune its prior revision in one transaction.

use rusqlite::{params, Connection, OptionalExtension};

use protocol::{
    Document, DocumentAuthor, DocumentMetadata, DocumentRevision, DocumentRevisionListResponse,
    DocumentSlot, PutDocumentRequest, SpaceId, WorkerId, DOCUMENT_ID_RULE, MAX_DOCUMENT_REVISIONS,
};

use crate::access::Coordinator;
use crate::error::{stored_id, StoreError};

pub fn get_document(
    conn: &Connection,
    caller: &Coordinator,
    id: &str,
) -> Result<Document, StoreError> {
    caller.authenticate(conn)?;
    let slot = parse_slot(id)?;
    require_slot_target(conn, &slot)?;
    match load_document(conn, id)? {
        Some(document) => Ok(document),
        None => Ok(Document {
            id: slot.id(),
            space_id: slot.space_id().cloned(),
            markdown: String::new(),
            revision: 0,
            updated_by: None,
            updated_at_ms: None,
        }),
    }
}

/// Read revision metadata without loading the Document's Markdown body.
pub fn get_document_metadata(
    conn: &Connection,
    caller: &Coordinator,
    id: &str,
) -> Result<DocumentMetadata, StoreError> {
    caller.authenticate(conn)?;
    let slot = parse_slot(id)?;
    require_slot_target(conn, &slot)?;
    let row = conn
        .query_row(
            "SELECT revision, updated_by_kind, updated_by_worker_id, updated_at_ms \
             FROM documents WHERE id = ?1",
            params![id],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            },
        )
        .optional()?;
    let Some((revision, kind, worker_id, updated_at_ms)) = row else {
        return Ok(DocumentMetadata {
            id: slot.id(),
            space_id: slot.space_id().cloned(),
            revision: 0,
            updated_by: None,
            updated_at_ms: None,
        });
    };
    Ok(DocumentMetadata {
        id: slot.id(),
        space_id: slot.space_id().cloned(),
        revision: revision_from_i64(revision)?,
        updated_by: Some(author_from_columns(kind, worker_id)?),
        updated_at_ms: Some(updated_at_ms),
    })
}

pub fn put_document(
    conn: &mut Connection,
    caller: &Coordinator,
    id: &str,
    request: &PutDocumentRequest,
    now_ms: i64,
) -> Result<Document, StoreError> {
    let tx = conn.transaction()?;
    caller.authenticate(&tx)?;
    let slot = parse_slot(id)?;
    request
        .validate()
        .map_err(|error| StoreError::invalid(error.to_string()))?;
    require_slot_target(&tx, &slot)?;

    let current = load_document(&tx, id)?;
    let current_revision = current.as_ref().map_or(0, |document| document.revision);
    if current_revision != request.expected_revision {
        return Err(StoreError::DocumentConflict { current_revision });
    }
    if let Some(previous) = &current {
        let (kind, worker_id) =
            author_columns(previous.updated_by.as_ref().ok_or_else(|| {
                StoreError::corrupt("stored document has no updatedBy attribution")
            })?);
        tx.execute(
            "INSERT INTO document_revisions \
             (doc_id, revision, markdown, updated_by_kind, updated_by_worker_id, saved_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                id,
                revision_to_i64(previous.revision)?,
                previous.markdown,
                kind,
                worker_id,
                previous.updated_at_ms,
            ],
        )?;
        // Strictly retain the five most recent prior revisions for this Document.
        tx.execute(
            "DELETE FROM document_revisions WHERE doc_id = ?1 AND revision NOT IN (\
                 SELECT revision FROM document_revisions WHERE doc_id = ?1 \
                 ORDER BY revision DESC LIMIT ?2)",
            params![id, MAX_DOCUMENT_REVISIONS as i64],
        )?;
    }

    let revision = current_revision
        .checked_add(1)
        .ok_or_else(|| StoreError::internal("document revision counter overflowed"))?;
    let author = document_author(caller);
    let (kind, worker_id) = author_columns(&author);
    tx.execute(
        "INSERT INTO documents \
         (id, space_id, markdown, revision, updated_by_kind, updated_by_worker_id, updated_at_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
         ON CONFLICT(id) DO UPDATE SET markdown = excluded.markdown, revision = excluded.revision, \
         updated_by_kind = excluded.updated_by_kind, \
         updated_by_worker_id = excluded.updated_by_worker_id, \
         updated_at_ms = excluded.updated_at_ms",
        params![
            id,
            slot.space_id().map(SpaceId::as_str),
            request.markdown,
            revision_to_i64(revision)?,
            kind,
            worker_id,
            now_ms,
        ],
    )?;
    tx.commit()?;
    Ok(Document {
        id: id.to_string(),
        space_id: slot.space_id().cloned(),
        markdown: request.markdown.clone(),
        revision,
        updated_by: Some(author),
        updated_at_ms: Some(now_ms),
    })
}

pub fn list_document_revisions(
    conn: &Connection,
    caller: &Coordinator,
    id: &str,
    revision: Option<u64>,
) -> Result<DocumentRevisionListResponse, StoreError> {
    caller.authenticate(conn)?;
    let slot = parse_slot(id)?;
    require_slot_target(conn, &slot)?;
    if let Some(revision) = revision {
        if revision == 0 {
            return Err(StoreError::invalid(
                "revision must be a positive Document revision",
            ));
        }
        let Ok(revision) = i64::try_from(revision) else {
            return Err(StoreError::NotFound);
        };
        let row = conn
            .query_row(
                "SELECT revision, markdown, updated_by_kind, updated_by_worker_id, saved_at_ms \
                 FROM document_revisions WHERE doc_id = ?1 AND revision = ?2",
                params![id, revision],
                revision_from_row,
            )
            .optional()?
            .ok_or(StoreError::NotFound)?;
        return Ok(DocumentRevisionListResponse {
            revisions: vec![row],
        });
    }

    let mut stmt = conn.prepare(
        "SELECT revision, markdown, updated_by_kind, updated_by_worker_id, saved_at_ms \
         FROM document_revisions WHERE doc_id = ?1 ORDER BY revision DESC LIMIT ?2",
    )?;
    let rows = stmt.query_map(
        params![id, MAX_DOCUMENT_REVISIONS as i64],
        revision_from_row,
    )?;
    let mut revisions = Vec::new();
    for row in rows {
        revisions.push(row?);
    }
    Ok(DocumentRevisionListResponse { revisions })
}

fn parse_slot(id: &str) -> Result<DocumentSlot, StoreError> {
    DocumentSlot::parse(id).ok_or_else(|| StoreError::invalid(DOCUMENT_ID_RULE))
}

/// A Space-scoped slot requires its referenced Space to exist; `hub:memory` has no target.
fn require_slot_target(conn: &Connection, slot: &DocumentSlot) -> Result<(), StoreError> {
    let Some(space_id) = slot.space_id() else {
        return Ok(());
    };
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM spaces WHERE id = ?1",
            params![space_id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_none() {
        return Err(StoreError::NotFound);
    }
    Ok(())
}

fn load_document(conn: &Connection, id: &str) -> Result<Option<Document>, StoreError> {
    let row = conn
        .query_row(
            "SELECT markdown, revision, updated_by_kind, updated_by_worker_id, updated_at_ms \
             FROM documents WHERE id = ?1",
            params![id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((markdown, revision, kind, worker_id, updated_at_ms)) = row else {
        return Ok(None);
    };
    let Some(slot) = DocumentSlot::parse(id) else {
        return Err(StoreError::corrupt(
            "stored document id is not a valid slot",
        ));
    };
    Ok(Some(Document {
        id: id.to_string(),
        space_id: slot.space_id().cloned(),
        markdown,
        revision: revision_from_i64(revision)?,
        updated_by: Some(author_from_columns(kind, worker_id)?),
        updated_at_ms: Some(updated_at_ms),
    }))
}

fn revision_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<DocumentRevision> {
    let revision = row.get::<_, i64>(0)?;
    let revision = u64::try_from(revision).map_err(|_| {
        rusqlite::Error::InvalidParameterName("stored document revision is negative".into())
    })?;
    let kind: String = row.get(2)?;
    let worker_id: Option<String> = row.get(3)?;
    let updated_by = author_from_columns(kind, worker_id)?;
    Ok(DocumentRevision {
        revision,
        markdown: row.get(1)?,
        updated_by,
        saved_at_ms: row.get(4)?,
    })
}

fn document_author(caller: &Coordinator) -> DocumentAuthor {
    match caller {
        Coordinator::Admin(_) => DocumentAuthor::Admin,
        Coordinator::Worker(_) => DocumentAuthor::Worker {
            worker_id: caller
                .owner()
                .expect("a Worker coordinator always carries its workerId")
                .clone(),
        },
    }
}

fn author_columns(author: &DocumentAuthor) -> (&'static str, Option<&str>) {
    match author {
        DocumentAuthor::Admin => ("admin", None),
        DocumentAuthor::Worker { worker_id } => ("worker", Some(worker_id.as_str())),
    }
}

fn author_from_columns(
    kind: String,
    worker_id: Option<String>,
) -> rusqlite::Result<DocumentAuthor> {
    match kind.as_str() {
        "admin" => Ok(DocumentAuthor::Admin),
        "worker" => {
            let raw = worker_id.ok_or_else(|| {
                rusqlite::Error::InvalidParameterName(
                    "stored document author is a worker without worker_id".into(),
                )
            })?;
            let worker_id: WorkerId = stored_id("updated_by_worker_id", raw)?;
            Ok(DocumentAuthor::Worker { worker_id })
        }
        other => Err(rusqlite::Error::InvalidParameterName(format!(
            "stored document author kind {other:?} is invalid"
        ))),
    }
}

fn revision_to_i64(revision: u64) -> Result<i64, StoreError> {
    i64::try_from(revision)
        .map_err(|_| StoreError::internal("document revision exceeds SQLite integer range"))
}

fn revision_from_i64(revision: i64) -> Result<u64, StoreError> {
    u64::try_from(revision).map_err(|_| StoreError::corrupt("stored document revision is negative"))
}
