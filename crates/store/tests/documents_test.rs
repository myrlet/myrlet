//! Coordinator-only Documents: authorization, optimistic locking, revision pruning, and
//! Space cascade deletion.

use protocol::{
    Document, DocumentAuthor, DocumentRevision, DocumentSlot, PermissionTier, PutDocumentRequest,
    SpaceId, WorkerUpdateRequest, DOCUMENT_ID_RULE, MAX_DOCUMENT_BYTES, MAX_DOCUMENT_REVISIONS,
};
use store::access::Coordinator;
use store::{HubStore, StoreError};

#[path = "common/mod.rs"]
mod common;

use common::space::create_space;
use common::worker::enrolled;
use common::T0;

fn request(markdown: &str, expected_revision: u64) -> PutDocumentRequest {
    PutDocumentRequest {
        markdown: markdown.to_string(),
        expected_revision,
    }
}

fn promoted() -> WorkerUpdateRequest {
    WorkerUpdateRequest {
        permission_tier: Some(PermissionTier::Owner),
        name: None,
        ..Default::default()
    }
}

#[tokio::test]
async fn documents_require_admin_or_owner_tier_for_reads_and_writes() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, credential) = enrolled(&store).await;
    let admin = Coordinator::admin();
    let worker = Coordinator::worker(worker_id.clone(), &credential);

    // Ordinary execution Workers are denied before any Document or Space lookup.
    assert!(matches!(
        store
            .get_document("hub:memory".into(), worker.clone())
            .await
            .unwrap_err(),
        StoreError::OwnerTierRequired
    ));
    assert!(matches!(
        store
            .put_document("hub:memory".into(), request("x", 0), worker.clone(), T0)
            .await
            .unwrap_err(),
        StoreError::OwnerTierRequired
    ));
    assert!(matches!(
        store
            .list_document_revisions("space:missing:board".into(), worker.clone(), None)
            .await
            .unwrap_err(),
        StoreError::OwnerTierRequired
    ));

    // Admin may read and write every slot.
    let saved = store
        .put_document(
            "hub:memory".into(),
            request("# Hub\n", 0),
            admin.clone(),
            T0,
        )
        .await
        .unwrap();
    assert_eq!(saved.revision, 1);
    assert_eq!(saved.updated_by, Some(DocumentAuthor::Admin));

    // An Owner-tier Worker may read and write too, attributed to that Worker.
    store
        .update_worker_attributes(worker_id.clone(), promoted(), T0)
        .await
        .unwrap();
    let read = store
        .get_document("hub:memory".into(), worker.clone())
        .await
        .unwrap();
    assert_eq!(read.markdown, "# Hub\n");
    let owner_write = store
        .put_document("hub:memory".into(), request("# Owner\n", 1), worker, T0 + 1)
        .await
        .unwrap();
    assert_eq!(owner_write.revision, 2);
    assert_eq!(
        owner_write.updated_by,
        Some(DocumentAuthor::Worker {
            worker_id: worker_id.clone()
        })
    );
}

#[tokio::test]
async fn uninitialized_and_missing_spaces_have_distinct_results() {
    let store = HubStore::open_in_memory().unwrap();
    let admin = Coordinator::admin();

    let hub = store
        .get_document("hub:memory".into(), admin.clone())
        .await
        .unwrap();
    assert_eq!(
        hub,
        Document {
            id: "hub:memory".into(),
            space_id: None,
            markdown: String::new(),
            revision: 0,
            updated_by: None,
            updated_at_ms: None,
        }
    );

    assert!(matches!(
        store
            .get_document("space:missing:board".into(), admin.clone())
            .await
            .unwrap_err(),
        StoreError::NotFound
    ));
    assert!(matches!(
        store
            .put_document(
                "space:missing:memory".into(),
                request("x", 0),
                admin.clone(),
                T0
            )
            .await
            .unwrap_err(),
        StoreError::NotFound
    ));
    assert!(matches!(
        store
            .list_document_revisions("space:missing:board".into(), admin.clone(), None)
            .await
            .unwrap_err(),
        StoreError::NotFound
    ));
    assert!(matches!(
        store
            .get_document("space:not valid:board".into(), admin.clone())
            .await
            .unwrap_err(),
        StoreError::InvalidInput(message) if message == DOCUMENT_ID_RULE
    ));

    create_space(&store, "ops").await;
    let board = store
        .get_document("space:ops:board".into(), admin.clone())
        .await
        .unwrap();
    assert_eq!(board.id, "space:ops:board");
    assert_eq!(board.space_id, Some(SpaceId::new("ops")));
    assert_eq!(board.revision, 0);
    assert_eq!(board.markdown, "");
    assert!(store
        .list_document_revisions("space:ops:board".into(), admin, None)
        .await
        .unwrap()
        .revisions
        .is_empty());
}

#[tokio::test]
async fn metadata_reads_preserve_revision_fields_without_loading_markdown() {
    let store = HubStore::open_in_memory().unwrap();
    let admin = Coordinator::admin();
    create_space(&store, "ops").await;
    store
        .put_document(
            "space:ops:board".into(),
            request("# Private board body", 0),
            admin.clone(),
            T0,
        )
        .await
        .unwrap();

    let metadata = store
        .get_document_metadata("space:ops:board".into(), admin.clone())
        .await
        .unwrap();
    assert_eq!(
        metadata,
        protocol::DocumentMetadata {
            id: "space:ops:board".into(),
            space_id: Some(SpaceId::new("ops")),
            revision: 1,
            updated_by: Some(DocumentAuthor::Admin),
            updated_at_ms: Some(T0),
        }
    );
    assert_eq!(
        store
            .get_document("space:ops:board".into(), admin)
            .await
            .unwrap()
            .markdown,
        "# Private board body"
    );
}

#[tokio::test]
async fn optimistic_locking_rejects_stale_writes_and_archives_prior_revisions() {
    let store = HubStore::open_in_memory().unwrap();
    let admin = Coordinator::admin();

    let too_large = "a".repeat(MAX_DOCUMENT_BYTES + 1);
    assert!(matches!(
        store
            .put_document(
                "hub:memory".into(),
                request(&too_large, 0),
                admin.clone(),
                T0
            )
            .await
            .unwrap_err(),
        StoreError::InvalidInput(_)
    ));
    assert_eq!(
        store
            .get_document("hub:memory".into(), admin.clone())
            .await
            .unwrap()
            .revision,
        0
    );

    let first = store
        .put_document("hub:memory".into(), request("v1", 0), admin.clone(), T0)
        .await
        .unwrap();
    assert_eq!(first.revision, 1);
    assert_eq!(first.updated_at_ms, Some(T0));

    let stale = store
        .put_document(
            "hub:memory".into(),
            request("stale", 0),
            admin.clone(),
            T0 + 1,
        )
        .await
        .unwrap_err();
    assert!(matches!(
        stale,
        StoreError::DocumentConflict {
            current_revision: 1
        }
    ));
    assert_eq!(
        store
            .get_document("hub:memory".into(), admin.clone())
            .await
            .unwrap()
            .markdown,
        "v1"
    );
    assert!(store
        .list_document_revisions("hub:memory".into(), admin.clone(), None)
        .await
        .unwrap()
        .revisions
        .is_empty());

    let second = store
        .put_document("hub:memory".into(), request("v2", 1), admin.clone(), T0 + 2)
        .await
        .unwrap();
    assert_eq!(second.revision, 2);
    let history = store
        .list_document_revisions("hub:memory".into(), admin.clone(), None)
        .await
        .unwrap();
    assert_eq!(history.revisions.len(), 1);
    assert_eq!(history.revisions[0].revision, 1);
    assert_eq!(history.revisions[0].markdown, "v1");
    assert_eq!(history.revisions[0].updated_by, DocumentAuthor::Admin);
    assert_eq!(history.revisions[0].saved_at_ms, T0);

    let exact = store
        .list_document_revisions("hub:memory".into(), admin.clone(), Some(1))
        .await
        .unwrap();
    assert_eq!(exact.revisions, history.revisions);
    assert!(matches!(
        store
            .list_document_revisions("hub:memory".into(), admin.clone(), Some(99))
            .await
            .unwrap_err(),
        StoreError::NotFound
    ));
    assert!(matches!(
        store
            .list_document_revisions("hub:memory".into(), admin, Some(0))
            .await
            .unwrap_err(),
        StoreError::InvalidInput(_)
    ));
}

#[tokio::test]
async fn history_prunes_strictly_to_the_five_most_recent_prior_revisions() {
    let store = HubStore::open_in_memory().unwrap();
    let admin = Coordinator::admin();
    for revision in 0..8 {
        store
            .put_document(
                "hub:memory".into(),
                request(&format!("v{}", revision + 1), revision),
                admin.clone(),
                T0 + revision as i64 + 1,
            )
            .await
            .unwrap();
    }
    let current = store
        .get_document("hub:memory".into(), admin.clone())
        .await
        .unwrap();
    assert_eq!(current.revision, 8);
    assert_eq!(current.markdown, "v8");

    let history = store
        .list_document_revisions("hub:memory".into(), admin.clone(), None)
        .await
        .unwrap();
    assert_eq!(history.revisions.len(), MAX_DOCUMENT_REVISIONS);
    let revisions: Vec<u64> = history
        .revisions
        .iter()
        .map(|revision| revision.revision)
        .collect();
    assert_eq!(revisions, vec![7, 6, 5, 4, 3]);
    assert_eq!(history.revisions[0].markdown, "v7");
    assert_eq!(history.revisions[4].markdown, "v3");
    assert!(matches!(
        store
            .list_document_revisions("hub:memory".into(), admin, Some(2))
            .await
            .unwrap_err(),
        StoreError::NotFound
    ));
}

#[tokio::test]
async fn revision_history_attributes_each_snapshot_to_its_writer_and_excludes_current() {
    let store = HubStore::open_in_memory().unwrap();
    let admin = Coordinator::admin();
    let (worker_id, credential) = enrolled(&store).await;

    store
        .put_document("hub:memory".into(), request("v1", 0), admin.clone(), T0)
        .await
        .unwrap();
    store
        .update_worker_attributes(worker_id.clone(), promoted(), T0)
        .await
        .unwrap();
    let worker = Coordinator::worker(worker_id.clone(), &credential);
    store
        .put_document("hub:memory".into(), request("v2", 1), worker, T0 + 1)
        .await
        .unwrap();
    store
        .put_document("hub:memory".into(), request("v3", 2), admin.clone(), T0 + 2)
        .await
        .unwrap();

    let history = store
        .list_document_revisions("hub:memory".into(), admin.clone(), None)
        .await
        .unwrap();
    assert_eq!(history.revisions.len(), 2);
    assert_eq!(history.revisions[0].revision, 2);
    assert_eq!(history.revisions[0].markdown, "v2");
    assert_eq!(
        history.revisions[0].updated_by,
        DocumentAuthor::Worker {
            worker_id: worker_id.clone()
        }
    );
    assert_eq!(history.revisions[0].saved_at_ms, T0 + 1);
    assert_eq!(history.revisions[1].revision, 1);
    assert_eq!(history.revisions[1].markdown, "v1");
    assert_eq!(history.revisions[1].updated_by, DocumentAuthor::Admin);
    assert_eq!(history.revisions[1].saved_at_ms, T0);

    let exact = store
        .list_document_revisions("hub:memory".into(), admin.clone(), Some(2))
        .await
        .unwrap();
    assert_eq!(exact.revisions, vec![history.revisions[0].clone()]);
    assert!(matches!(
        store
            .list_document_revisions("hub:memory".into(), admin, Some(3))
            .await
            .unwrap_err(),
        StoreError::NotFound
    ));
}

#[tokio::test]
async fn markdown_limit_is_utf8_bytes_and_empty_write_clears_content() {
    let store = HubStore::open_in_memory().unwrap();
    let admin = Coordinator::admin();
    let exact = "é".repeat(MAX_DOCUMENT_BYTES / 2);
    assert_eq!(exact.len(), MAX_DOCUMENT_BYTES);
    assert_eq!(exact.chars().count(), MAX_DOCUMENT_BYTES / 2);

    let saved = store
        .put_document("hub:memory".into(), request(&exact, 0), admin.clone(), T0)
        .await
        .unwrap();
    assert_eq!(saved.revision, 1);
    assert!(saved.markdown == exact);

    let oversized = format!("{exact}a");
    assert_eq!(oversized.len(), MAX_DOCUMENT_BYTES + 1);
    assert!(matches!(
        store
            .put_document(
                "hub:memory".into(),
                request(&oversized, 1),
                admin.clone(),
                T0 + 1
            )
            .await
            .unwrap_err(),
        StoreError::InvalidInput(_)
    ));
    assert_eq!(
        store
            .get_document("hub:memory".into(), admin.clone())
            .await
            .unwrap()
            .revision,
        1
    );

    let cleared = store
        .put_document("hub:memory".into(), request("", 1), admin.clone(), T0 + 2)
        .await
        .unwrap();
    assert_eq!(cleared.revision, 2);
    assert_eq!(cleared.markdown, "");
    assert_eq!(cleared.updated_by, Some(DocumentAuthor::Admin));
    assert_eq!(cleared.updated_at_ms, Some(T0 + 2));

    let history = store
        .list_document_revisions("hub:memory".into(), admin, None)
        .await
        .unwrap();
    assert_eq!(history.revisions.len(), 1);
    assert_eq!(history.revisions[0].revision, 1);
    assert!(history.revisions[0].markdown == exact);
    assert_eq!(history.revisions[0].saved_at_ms, T0);
}

#[tokio::test]
async fn history_pruning_is_scoped_per_document() {
    let store = HubStore::open_in_memory().unwrap();
    let admin = Coordinator::admin();
    create_space(&store, "ops").await;

    for revision in 0..6 {
        store
            .put_document(
                "hub:memory".into(),
                request(&format!("hub v{}", revision + 1), revision),
                admin.clone(),
                T0 + revision as i64,
            )
            .await
            .unwrap();
    }
    for revision in 0..9 {
        store
            .put_document(
                "space:ops:board".into(),
                request(&format!("board v{}", revision + 1), revision),
                admin.clone(),
                T0 + 10 + revision as i64,
            )
            .await
            .unwrap();
    }

    let hub_history = store
        .list_document_revisions("hub:memory".into(), admin.clone(), None)
        .await
        .unwrap();
    let hub_revisions: Vec<u64> = hub_history
        .revisions
        .iter()
        .map(|revision| revision.revision)
        .collect();
    assert_eq!(hub_revisions, vec![5, 4, 3, 2, 1]);

    let board_history = store
        .list_document_revisions("space:ops:board".into(), admin.clone(), None)
        .await
        .unwrap();
    let board_revisions: Vec<u64> = board_history
        .revisions
        .iter()
        .map(|revision| revision.revision)
        .collect();
    assert_eq!(board_revisions, vec![8, 7, 6, 5, 4]);

    assert_eq!(
        store
            .list_document_revisions("hub:memory".into(), admin.clone(), Some(1))
            .await
            .unwrap()
            .revisions
            .len(),
        1
    );
    assert_eq!(
        store
            .list_document_revisions("space:ops:board".into(), admin, Some(8))
            .await
            .unwrap()
            .revisions[0]
            .markdown,
        "board v8"
    );
}

#[tokio::test]
async fn deleting_a_space_cascades_its_documents_and_revisions() {
    let store = HubStore::open_in_memory().unwrap();
    let admin = Coordinator::admin();
    create_space(&store, "ops").await;
    create_space(&store, "keep").await;
    store
        .put_document(
            "space:ops:board".into(),
            request("board v1", 0),
            admin.clone(),
            T0,
        )
        .await
        .unwrap();
    store
        .put_document(
            "space:ops:board".into(),
            request("board v2", 1),
            admin.clone(),
            T0 + 1,
        )
        .await
        .unwrap();
    store
        .put_document(
            "space:ops:memory".into(),
            request("memory v1", 0),
            admin.clone(),
            T0 + 2,
        )
        .await
        .unwrap();
    store
        .put_document(
            "space:keep:board".into(),
            request("keep v1", 0),
            admin.clone(),
            T0 + 2,
        )
        .await
        .unwrap();
    store
        .put_document(
            "space:keep:board".into(),
            request("keep v2", 1),
            admin.clone(),
            T0 + 3,
        )
        .await
        .unwrap();
    store
        .put_document(
            "hub:memory".into(),
            request("hub stays", 0),
            admin.clone(),
            T0 + 4,
        )
        .await
        .unwrap();
    store
        .put_document(
            "hub:memory".into(),
            request("hub stays v2", 1),
            admin.clone(),
            T0 + 5,
        )
        .await
        .unwrap();

    store
        .remove_space(SpaceId::new("ops"), T0 + 6)
        .await
        .unwrap();
    assert!(matches!(
        store
            .get_document("space:ops:board".into(), admin.clone())
            .await
            .unwrap_err(),
        StoreError::NotFound
    ));
    assert!(matches!(
        store
            .list_document_revisions("space:ops:board".into(), admin.clone(), None)
            .await
            .unwrap_err(),
        StoreError::NotFound
    ));

    let kept = store
        .get_document("space:keep:board".into(), admin.clone())
        .await
        .unwrap();
    assert_eq!(kept.revision, 2);
    assert_eq!(kept.markdown, "keep v2");
    assert_eq!(
        store
            .list_document_revisions("space:keep:board".into(), admin.clone(), None)
            .await
            .unwrap()
            .revisions,
        vec![DocumentRevision {
            revision: 1,
            markdown: "keep v1".into(),
            updated_by: DocumentAuthor::Admin,
            saved_at_ms: T0 + 2,
        }]
    );

    create_space(&store, "ops").await;
    let board = store
        .get_document("space:ops:board".into(), admin.clone())
        .await
        .unwrap();
    assert_eq!(board.revision, 0);
    assert_eq!(board.markdown, "");
    assert!(store
        .list_document_revisions("space:ops:board".into(), admin.clone(), None)
        .await
        .unwrap()
        .revisions
        .is_empty());
    let memory = store
        .get_document("space:ops:memory".into(), admin.clone())
        .await
        .unwrap();
    assert_eq!(memory.revision, 0);
    assert_eq!(memory.markdown, "");
    // The Hub-wide document is independent of any Space.
    let hub = store
        .get_document("hub:memory".into(), admin.clone())
        .await
        .unwrap();
    assert_eq!(hub.revision, 2);
    assert_eq!(hub.markdown, "hub stays v2");
    assert_eq!(
        store
            .list_document_revisions("hub:memory".into(), admin, None)
            .await
            .unwrap()
            .revisions
            .len(),
        1
    );
}

#[test]
fn document_slot_ids_are_canonical() {
    for raw in ["hub:memory", "space:ops:board", "space:ops:memory"] {
        let slot = DocumentSlot::parse(raw).unwrap();
        assert_eq!(slot.id(), raw);
    }
}
