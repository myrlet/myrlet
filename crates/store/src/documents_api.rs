//! Async `HubStore` facade for coordinator Documents.

use protocol::{Document, DocumentMetadata, DocumentRevisionListResponse, PutDocumentRequest};

use crate::access::Coordinator;
use crate::documents;

store_facade! {
    conn,
    get_document(id: String, caller: Coordinator) -> Document {
        documents::get_document(conn, &caller, &id)
    }
    get_document_metadata(id: String, caller: Coordinator) -> DocumentMetadata {
        documents::get_document_metadata(conn, &caller, &id)
    }
    put_document(id: String, request: PutDocumentRequest, caller: Coordinator, now_ms: i64)
        -> Document
    {
        documents::put_document(conn, &caller, &id, &request, now_ms)
    }
    list_document_revisions(id: String, caller: Coordinator, revision: Option<u64>)
        -> DocumentRevisionListResponse
    {
        documents::list_document_revisions(conn, &caller, &id, revision)
    }
}
