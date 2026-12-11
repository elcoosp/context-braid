//! M150 T3 — Link source and target sessions for provenance
//! (`docs/milestones/M150.md`).
//!
//! Acceptance criterion pinned here:
//! > **A2.** Linked sessions are visible in both timelines.
//!
//! ROADMAP §9 milestone-index row: `| M150 | Agent hand-off and conversation
//! export | ART | M | M145, M146, M72 | E |`. The first failing test below
//! encodes A2 against both [`BraidStore`] backends; it drove the v7
//! `handoff_links` migration and the `record_handoff_link` /
//! `handoff_links_for_session` trait arms.

use braid_store::store::{BraidStore, StoredHandoffLink};
use braid_store::{InMemoryStore, SqliteStore};
use tempfile::TempDir;

fn sample_link(source: &str, target: &str, sha: &str, created_ms: u64) -> StoredHandoffLink {
    StoredHandoffLink {
        source_session: source.to_string(),
        target_session: target.to_string(),
        handoff_artifact_id: Some(format!("art-{sha}")),
        handoff_sha256: sha.to_string(),
        created_ms,
    }
}

/// A2: a link recorded from `source` is visible from `target` too, and vice
/// versa — both timelines carry the edge.
#[test]
fn in_memory_link_is_visible_from_both_endpoints() {
    let store = InMemoryStore::new();
    let link = sample_link("sess-source", "sess-target", "abc123", 1_000);
    assert!(
        store.record_handoff_link(&link).expect("record"),
        "the first record inserts"
    );

    let from_source = store
        .handoff_links_for_session("sess-source")
        .expect("read source");
    let from_target = store
        .handoff_links_for_session("sess-target")
        .expect("read target");
    assert_eq!(
        from_source.len(),
        1,
        "A2: the source timeline sees the link"
    );
    assert_eq!(
        from_target.len(),
        1,
        "A2: the target timeline sees the link"
    );
    assert_eq!(from_source[0], link);
    assert_eq!(from_target[0], link);

    assert!(
        store
            .handoff_links_for_session("sess-unrelated")
            .expect("read unrelated")
            .is_empty(),
        "A2: an unrelated session sees no link"
    );
}

/// INV-14 (exactly-once): re-recording the same `(source, target, sha)`
/// triple is idempotent — one link row, not one per retry.
#[test]
fn in_memory_link_record_is_idempotent() {
    let store = InMemoryStore::new();
    let link = sample_link("s1", "s2", "deadbeef", 500);
    assert!(store.record_handoff_link(&link).expect("first"));
    assert!(
        !store.record_handoff_link(&link).expect("retry"),
        "INV-14: a retry inserts nothing"
    );
    let rows = store.handoff_links_for_session("s1").expect("read");
    assert_eq!(rows.len(), 1, "INV-14: exactly one link row");
}

/// A2 against the SQLite backend (the v7 migration): the link is visible
/// from both endpoints after a round-trip through the database.
#[test]
fn sqlite_link_is_visible_from_both_endpoints() {
    let dir = TempDir::new().expect("temp dir");
    let db_path = dir.path().join("handoff.sqlite");
    let (store, _notice) = SqliteStore::open(&db_path).expect("open sqlite store");
    let link = sample_link("sess-a", "sess-b", "cafef00d", 7_000);
    assert!(store.record_handoff_link(&link).expect("record sqlite"));

    let from_a = store.handoff_links_for_session("sess-a").expect("read a");
    let from_b = store.handoff_links_for_session("sess-b").expect("read b");
    assert_eq!(from_a.len(), 1, "A2: sqlite source timeline");
    assert_eq!(from_b.len(), 1, "A2: sqlite target timeline");
    assert_eq!(from_a[0], link);
    assert_eq!(from_b[0], link);
}

/// A2: multiple links to the same session list newest-first from either
/// direction (both timelines stay ordered).
#[test]
fn sqlite_links_list_newest_first_from_either_endpoint() {
    let dir = TempDir::new().expect("temp dir");
    let db_path = dir.path().join("handoff-ordered.sqlite");
    let (store, _notice) = SqliteStore::open(&db_path).expect("open sqlite store");
    let older = sample_link("hub", "spoke-1", "sha-old", 1_000);
    let newer = sample_link("spoke-2", "hub", "sha-new", 2_000);
    assert!(store.record_handoff_link(&older).expect("record old"));
    assert!(store.record_handoff_link(&newer).expect("record new"));

    let from_hub = store.handoff_links_for_session("hub").expect("read hub");
    assert_eq!(from_hub.len(), 2, "A2: both links visible from the hub");
    assert_eq!(from_hub[0].handoff_sha256, "sha-new", "newest first");
    assert_eq!(from_hub[1].handoff_sha256, "sha-old");
}
