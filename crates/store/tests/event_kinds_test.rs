//! Canonical emitted event kinds vs the shared Web wire fixture.
//!
//! The store's [`EMITTED_EVENT_KINDS`] is built from the constants each emitting module
//! owns. The checked-in Web fixture must cover exactly that set, so adding an event kind
//! without updating the shared contract sample fails here instead of drifting silently.

use std::collections::BTreeSet;
use std::path::PathBuf;

use myrlet_store::events::EMITTED_EVENT_KINDS;

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/web/src/test/fixtures/protocol/hub-event.json")
}

#[test]
fn the_canonical_event_kind_list_is_unique_and_non_empty() {
    let unique: BTreeSet<&str> = EMITTED_EVENT_KINDS.iter().copied().collect();
    assert_eq!(unique.len(), EMITTED_EVENT_KINDS.len());
    assert!(!EMITTED_EVENT_KINDS.is_empty());
    assert!(EMITTED_EVENT_KINDS.iter().all(|kind| !kind.is_empty()));
}

#[test]
fn the_web_fixture_covers_every_emitted_event_kind_exactly_once() {
    let raw = std::fs::read_to_string(fixture_path()).expect("read the shared event fixture");
    let events: Vec<serde_json::Value> =
        serde_json::from_str(&raw).expect("parse the shared event fixture");
    let fixture: Vec<&str> = events
        .iter()
        .map(|event| {
            event["kind"]
                .as_str()
                .expect("every fixture event carries a string kind")
        })
        .collect();

    let unique: BTreeSet<&str> = fixture.iter().copied().collect();
    assert_eq!(
        unique.len(),
        fixture.len(),
        "the fixture carries a duplicate event kind"
    );

    let canonical: BTreeSet<&str> = EMITTED_EVENT_KINDS.iter().copied().collect();
    assert_eq!(
        unique, canonical,
        "the shared fixture and the canonical emitted event kinds diverged"
    );
}
