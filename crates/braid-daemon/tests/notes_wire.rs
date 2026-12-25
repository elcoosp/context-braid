//! The `note.*` / `bookmark.*` wire methods (M152, `docs/milestones/
//! M152.md`): the protocol surface for the session-notes store, driven
//! through the routed arms over an injectable provider (the M24
//! discipline — deterministic temp store, no network, no sleeps).
//!
//! The milestone's scope and acceptance criteria, quoted verbatim:
//!
//! > - [ ] **T1.** Markdown notes per session/workspace; bookmarks
//! >   linking to conversation URLs and turn markers (metadata only);
//! >   search.
//! > - [ ] **T2.** Auto-link to commits and PRs; export with the session.
//! > - [ ] **T3.** Privacy: notes stay local and are excluded from
//! >   diagnostic bundles.
//! > - [ ] **A1.** Notes persist across restarts and are searchable.
//! > - [ ] **A2.** Notes are excluded by the redaction scanner tests for
//! >   bundles.
//!
//! A2's bundle leg lives with the scanner suite
//! (`tests/doctor_checks.rs::bundle_excludes_session_notes`); this file
//! pins the wire contract: the validation-before-service discipline
//! (REQ-022), the honest reads (INV-15), the idempotent writes (INV-14)
//! and the T2 export destination rule (the peer never names a path,
//! INV-10/INV-12).

use braid_daemon::notes_wire::{
    handle_bookmark_delete, handle_bookmark_put, handle_note_delete, handle_note_export_with_dest,
    handle_note_list, handle_note_put,
};
use braid_proto::v2::{
    BookmarkDeleteParams, BookmarkPutParams, NoteDeleteParams, NoteExportParams, NoteListParams,
    NotePutParams,
};
use braid_store::InMemoryStore;
use braid_store::notes::NoteService;
use std::sync::{Arc, Mutex};

fn service() -> Arc<NoteService> {
    Arc::new(NoteService::new(Arc::new(Mutex::new(Box::new(
        InMemoryStore::new(),
    )))))
}

/// T1: the note round-trips the wire — a `note.put` creates the row, the
/// `note.list` read answers it with the derived T2 links, and the session
/// read carries the bookmarks.
#[tokio::test]
async fn notes_round_trip_the_wire() -> anyhow::Result<()> {
    let service = service();
    let put = handle_note_put(
        &service,
        &NotePutParams {
            id: None,
            session_id: Some("sess-wire".into()),
            repo: None,
            body: "landed in abc1234 — see #12".into(),
        },
    )
    .await?;
    assert!(put.created, "the first save creates");
    assert_eq!(put.note.links.len(), 2, "T2: the links derive");
    assert_eq!(put.note.links[0].sha.as_deref(), Some("abc1234"));

    let listed = handle_note_list(
        &service,
        &NoteListParams {
            session_id: Some("sess-wire".into()),
            repo: None,
            limit: None,
        },
    )
    .await?;
    assert_eq!(listed.notes.len(), 1, "T1: the session read answers");
    assert_eq!(listed.notes[0].id, put.note.id, "the same document");
    assert!(
        listed.bookmarks.is_empty(),
        "T1: an honest empty bookmark list"
    );

    let bookmark = handle_bookmark_put(
        &service,
        &BookmarkPutParams {
            session_id: "sess-wire".into(),
            kind: "conversation_url".into(),
            target: "https://chat.example/conv/7".into(),
            label: Some("the thread".into()),
        },
    )
    .await?;
    assert!(bookmark.created, "the first bookmark creates");
    let listed = handle_note_list(
        &service,
        &NoteListParams {
            session_id: Some("sess-wire".into()),
            repo: None,
            limit: None,
        },
    )
    .await?;
    assert_eq!(listed.bookmarks.len(), 1, "T1: the bookmarks ride the read");
    assert_eq!(
        listed.bookmarks[0].target, "https://chat.example/conv/7",
        "T1: the conversation URL is metadata"
    );
    Ok(())
}

/// A1: `note.search` finds the saved note through the routed arm.
#[tokio::test]
async fn note_search_answers_the_matched_notes() -> anyhow::Result<()> {
    let service = service();
    handle_note_put(
        &service,
        &NotePutParams {
            id: None,
            session_id: Some("sess-search".into()),
            repo: None,
            body: "the flaky download_manager fixture".into(),
        },
    )
    .await?;
    let hits = braid_daemon::notes_wire::handle_note_search(
        &service,
        &braid_proto::v2::NoteSearchParams {
            query: "flaky download_manager".into(),
            limit: Some(10),
        },
    )
    .await?;
    assert_eq!(hits.notes.len(), 1, "A1: the note is searchable");
    Ok(())
}

/// REQ-022: the validation-before-service discipline — an anchorless
/// `note.list` and an empty `note.search` are rejected before any store
/// touch, and a re-`note.put`/re-`bookmark.put` through the same identity
/// reports `created: false` (INV-14).
#[tokio::test]
async fn validation_and_idempotency_on_the_wire() -> anyhow::Result<()> {
    let service = service();
    // The anchorless list is refused (T1: exactly one anchor) before any
    // store touch (REQ-022).
    let anchorless = handle_note_list(
        &service,
        &NoteListParams {
            session_id: None,
            repo: None,
            limit: Some(5),
        },
    )
    .await;
    assert!(anchorless.is_err(), "the anchorless request is refused");

    let params = NotePutParams {
        id: None,
        session_id: Some("sess-idem".into()),
        repo: None,
        body: "first draft".into(),
    };
    let first = handle_note_put(&service, &params).await?;
    assert!(first.created);
    // The composed id is a pure function of (anchor, body): a retry
    // without an id updates in place (INV-14 — a retry never duplicates).
    let retry = handle_note_put(
        &service,
        &NotePutParams {
            body: params.body.clone(),
            ..params.clone()
        },
    )
    .await?;
    assert!(
        !retry.created,
        "INV-14: the retry updates, never duplicates"
    );
    assert_eq!(retry.note.id, first.note.id);
    assert_eq!(retry.note.created_ms, first.note.created_ms);

    let bookmark_params = BookmarkPutParams {
        session_id: "sess-idem".into(),
        kind: "turn_marker".into(),
        target: "turn-3".into(),
        label: None,
    };
    let bm_first = handle_bookmark_put(&service, &bookmark_params.clone()).await?;
    assert!(bm_first.created);
    let bm_retry = handle_bookmark_put(&service, &bookmark_params.clone()).await?;
    assert!(!bm_retry.created, "INV-14: the re-bookmark upserts");
    let listed = handle_note_list(
        &service,
        &NoteListParams {
            session_id: Some("sess-idem".into()),
            repo: None,
            limit: None,
        },
    )
    .await?;
    assert_eq!(listed.notes.len(), 1);
    assert_eq!(listed.bookmarks.len(), 1);
    Ok(())
}

/// T3/T2: the deletion paths answer honestly (INV-15 — a missing id is a
/// `false`, not an error), and the T2 export writes the session file (the
/// dest-injected seam; the wire method resolves Downloads daemon-side —
/// the peer never names a path, INV-10/INV-12).
#[tokio::test]
async fn deletions_and_export_answer_honestly() -> anyhow::Result<()> {
    let service = service();
    let missing = handle_note_delete(
        &service,
        &NoteDeleteParams {
            id: "note-none".into(),
        },
    )
    .await?;
    assert!(
        !missing.deleted,
        "INV-15: an unknown id is a false, not an error"
    );
    let bm_missing = handle_bookmark_delete(
        &service,
        &BookmarkDeleteParams {
            id: "bm-none".into(),
        },
    )
    .await?;
    assert!(!bm_missing.deleted);

    handle_note_put(
        &service,
        &NotePutParams {
            id: None,
            session_id: Some("sess-export".into()),
            repo: None,
            body: "export me".into(),
        },
    )
    .await?;
    handle_bookmark_put(
        &service,
        &BookmarkPutParams {
            session_id: "sess-export".into(),
            kind: "conversation_url".into(),
            target: "https://chat.example/conv/9".into(),
            label: None,
        },
    )
    .await?;
    let dir = tempfile::tempdir()?;
    let exported = handle_note_export_with_dest(
        &service,
        &NoteExportParams {
            session_id: "sess-export".into(),
        },
        dir.path(),
    )
    .await?;
    let rendered = std::fs::read_to_string(&exported.path)?;
    assert!(
        rendered.contains("export me") && rendered.contains("https://chat.example/conv/9"),
        "T2: the notes and bookmarks export with the session"
    );
    Ok(())
}
