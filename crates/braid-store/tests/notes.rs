//! M152 — Session notes and bookmarks (`docs/milestones/M152.md`), driven
//! through the real [`BraidStore`] seams (both backends, the M12 T3 rule).
//!
//! The milestone's scope and acceptance criteria, quoted verbatim:
//!
//! > - [ ] **T1.** Markdown notes per session/workspace; bookmarks linking
//! >   to conversation URLs and turn markers (metadata only); search.
//! > - [ ] **T2.** Auto-link to commits and PRs; export with the session.
//! > - [ ] **T3.** Privacy: notes stay local and are excluded from
//! >   diagnostic bundles.
//! > - [ ] **A1.** Notes persist across restarts and are searchable.
//! > - [ ] **A2.** Notes are excluded by the redaction scanner tests for
//! >   bundles.
//!
//! The first failing tests below encoded A1 and T1 against both store
//! backends; they drove the v15 `session_notes` / `session_bookmarks`
//! migrations and the note/bookmark trait arms. The bundle-exclusion leg of
//! A2 lives with the scanner suite
//! (`crates/braid-daemon/tests/doctor_checks.rs::bundle_excludes_session_notes`).

use braid_store::notes::{BookmarkRequest, NoteService, SaveNoteRequest};
use braid_store::search::{SearchDocument, SearchIndex, SearchQuery, SearchSource};
use braid_store::store::BraidStore;
use braid_store::{InMemoryStore, SqliteStore};
use std::sync::{Arc, Mutex};

const T1: &str = "T1: Markdown notes per session/workspace; bookmarks linking \
                  to conversation URLs and turn markers (metadata only); search";

fn service() -> NoteService {
    NoteService::new(Arc::new(Mutex::new(Box::new(InMemoryStore::new()))))
}

fn sqlite_service(path: &std::path::Path) -> NoteService {
    let (store, _notice) = SqliteStore::open(path).expect("open sqlite store");
    NoteService::new(Arc::new(Mutex::new(Box::new(store))))
}

/// T1/A1 (in-memory backend): a note saved against a session anchor
/// round-trips with its markdown body, anchor and stamps intact.
#[test]
fn in_memory_note_round_trips_per_session() {
    let service = service();
    let saved = service
        .save(&SaveNoteRequest {
            id: None,
            session_id: Some("sess-alpha".to_string()),
            repo: None,
            body: "# Retry loop\n\nThe agent kept rewriting `match_v2`.\n".to_string(),
            now_ms: 1_000,
        })
        .expect("save");
    assert_eq!(saved.note.session_id.as_deref(), Some("sess-alpha"));
    assert!(saved.note.repo.is_none());
    assert_eq!(saved.note.created_ms, 1_000);
    assert_eq!(saved.note.updated_ms, 1_000);
    assert!(
        saved.note.id.starts_with("note-"),
        "the id is server-composed"
    );

    let listed = service
        .list(Some("sess-alpha"), None, 50)
        .expect("list session");
    assert_eq!(listed.len(), 1, "{T1}");
    assert_eq!(listed[0].body, saved.note.body);
}

/// T1 (workspace anchor): a note anchored to a repo (no session) lists from
/// the repo seam and from no other session.
#[test]
fn in_memory_note_round_trips_per_workspace() {
    let service = service();
    let saved = service
        .save(&SaveNoteRequest {
            id: None,
            session_id: None,
            repo: Some("braid".to_string()),
            body: "Workspace note: the flaky test is `download_manager`.".to_string(),
            now_ms: 2_000,
        })
        .expect("save");
    let listed = service.list(None, Some("braid"), 50).expect("list repo");
    assert_eq!(listed.len(), 1, "{T1}");
    assert_eq!(listed[0].id, saved.note.id);
    assert!(
        service
            .list(Some("sess-other"), None, 50)
            .expect("list other session")
            .is_empty(),
        "a workspace note never appears in a session list"
    );
}

/// T1: every note carries exactly one anchor — a request with neither a
/// session nor a repo is refused (the store refuses to guess the anchor).
#[test]
fn note_without_an_anchor_is_refused() {
    let service = service();
    let refused = service.save(&SaveNoteRequest {
        id: None,
        session_id: None,
        repo: None,
        body: "orphan".to_string(),
        now_ms: 1,
    });
    assert!(refused.is_err(), "an anchorless note is refused");
}

/// A1 (in-memory): an edit through the same id updates the row in place —
/// the created stamp survives and the updated stamp advances.
#[test]
fn in_memory_note_edit_updates_in_place() {
    let service = service();
    let saved = service
        .save(&SaveNoteRequest {
            id: None,
            session_id: Some("s1".to_string()),
            repo: None,
            body: "first draft".to_string(),
            now_ms: 1_000,
        })
        .expect("save");
    let edited = service
        .save(&SaveNoteRequest {
            id: Some(saved.note.id.clone()),
            session_id: Some("s1".to_string()),
            repo: None,
            body: "second draft".to_string(),
            now_ms: 2_000,
        })
        .expect("edit");
    assert_eq!(edited.note.id, saved.note.id, "the edit keeps the identity");
    assert_eq!(edited.note.created_ms, 1_000, "the first stamp survives");
    assert_eq!(edited.note.updated_ms, 2_000, "the edit advances the stamp");
    let listed = service.list(Some("s1"), None, 50).expect("list");
    assert_eq!(listed.len(), 1, "INV-14: an edit never duplicates");
    assert_eq!(listed[0].body, "second draft");
}

/// A1 (SQLite backend, the v15 migration): notes persist across a full
/// store close/reopen — the restart durability the acceptance criterion
/// names.
#[test]
fn sqlite_notes_persist_across_restart() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let db_path = dir.path().join("notes.sqlite");
    {
        let service = sqlite_service(&db_path);
        service
            .save(&SaveNoteRequest {
                id: None,
                session_id: Some("sess-persist".to_string()),
                repo: None,
                body: "survives the restart".to_string(),
                now_ms: 5_000,
            })
            .expect("save");
    }
    // The first handle is dropped — a fresh open re-reads from disk.
    let service = sqlite_service(&db_path);
    let listed = service
        .list(Some("sess-persist"), None, 50)
        .expect("list after restart");
    assert_eq!(listed.len(), 1, "A1: the note survives the restart");
    assert_eq!(listed[0].body, "survives the restart");
}

/// T1: bookmarks link a conversation URL or a turn marker — metadata only —
/// and re-bookmarking the same target is idempotent (INV-14).
#[test]
fn bookmarks_round_trip_and_are_idempotent() {
    let service = service();
    let url = service
        .bookmark(&BookmarkRequest {
            session_id: "sess-bm".to_string(),
            kind: "conversation_url".to_string(),
            target: "https://chat.example/conv/42".to_string(),
            label: Some("the retry-loop thread".to_string()),
            now_ms: 1_000,
        })
        .expect("bookmark url");
    assert_eq!(url.bookmark.kind.as_str(), "conversation_url");
    let turn = service
        .bookmark(&BookmarkRequest {
            session_id: "sess-bm".to_string(),
            kind: "turn_marker".to_string(),
            target: "turn-7".to_string(),
            label: None,
            now_ms: 2_000,
        })
        .expect("bookmark turn");
    assert_eq!(turn.bookmark.kind.as_str(), "turn_marker");

    let listed = service
        .list_bookmarks("sess-bm", 50)
        .expect("list bookmarks");
    assert_eq!(listed.len(), 2, "{T1}");

    // INV-14: the same (session, kind, target) triple upserts in place.
    let again = service
        .bookmark(&BookmarkRequest {
            session_id: "sess-bm".to_string(),
            kind: "conversation_url".to_string(),
            target: "https://chat.example/conv/42".to_string(),
            label: Some("renamed".to_string()),
            now_ms: 3_000,
        })
        .expect("re-bookmark");
    assert!(!again.created, "the re-bookmark reports no new row");
    assert_eq!(again.bookmark.id, url.bookmark.id);
    assert_eq!(
        service.list_bookmarks("sess-bm", 50).expect("list").len(),
        2,
        "INV-14: exactly one row per linked target"
    );

    // The deletion path (the un-bookmark action).
    assert!(
        service
            .delete_bookmark(&turn.bookmark.id)
            .expect("delete bookmark"),
        "deleting a live bookmark reports the removal"
    );
    assert_eq!(
        service.list_bookmarks("sess-bm", 50).expect("list").len(),
        1,
        "the deleted bookmark is gone"
    );
}

/// T2: the auto-linker derives commit and PR metadata from the note body —
/// the links ride the saved document without ever touching the content.
#[test]
fn notes_autolink_commits_and_pull_requests() {
    let service = service();
    let saved = service
        .save(&SaveNoteRequest {
            id: None,
            session_id: Some("sess-links".to_string()),
            repo: None,
            body: "Landed in abc1234; review at https://github.com/elcoosp/context-braid/pull/42 \
                   and elcoosp/context-braid#7, plus the bare #9 reference."
                .to_string(),
            now_ms: 1_000,
        })
        .expect("save");
    let links = &saved.note.links;
    assert!(
        links
            .iter()
            .any(|link| link.kind.as_str() == "commit" && link.sha.as_deref() == Some("abc1234")),
        "T2: the commit sha is derived: {links:?}"
    );
    assert!(
        links.iter().any(|link| link.kind.as_str() == "pull_request"
            && link.repo.as_deref() == Some("elcoosp/context-braid")
            && link.number == Some(42)),
        "T2: the PR URL is derived: {links:?}"
    );
    assert!(
        links.iter().any(|link| link.kind.as_str() == "pull_request"
            && link.repo.as_deref() == Some("elcoosp/context-braid")
            && link.number == Some(7)),
        "T2: the owner/repo#n shorthand is derived: {links:?}"
    );
    assert!(
        links.iter().any(|link| link.kind.as_str() == "pull_request"
            && link.repo.is_none()
            && link.number == Some(9)),
        "T2: the bare #n reference is derived: {links:?}"
    );
}

/// T2: `export` renders the session's notes and bookmarks into one
/// self-contained Markdown file — "export with the session".
#[test]
fn export_renders_the_session_notes_and_bookmarks() {
    let service = service();
    service
        .save(&SaveNoteRequest {
            id: None,
            session_id: Some("sess-export".to_string()),
            repo: None,
            body: "fix landed in abc1234".to_string(),
            now_ms: 1_000,
        })
        .expect("save note");
    service
        .bookmark(&BookmarkRequest {
            session_id: "sess-export".to_string(),
            kind: "conversation_url".to_string(),
            target: "https://chat.example/conv/9".to_string(),
            label: Some("the thread".to_string()),
            now_ms: 2_000,
        })
        .expect("bookmark");
    let dir = tempfile::TempDir::new().expect("temp dir");
    let path = service
        .export_session("sess-export", dir.path())
        .expect("export");
    let rendered = std::fs::read_to_string(&path).expect("read export");
    assert!(
        rendered.contains("fix landed in abc1234"),
        "T2: the notes export with the session: {rendered}"
    );
    assert!(
        rendered.contains("https://chat.example/conv/9"),
        "T2: the bookmarks export with the session: {rendered}"
    );
    assert!(
        rendered.contains("abc1234") && rendered.contains("commit"),
        "T2: the derived links render as metadata: {rendered}"
    );
}

/// A1: notes are searchable — a `search` over the body finds the session
/// note; an empty query is refused (never an unbounded match-all).
#[test]
fn notes_are_searchable() {
    let sqlite_dir = tempfile::TempDir::new().expect("temp dir");
    let service = sqlite_service(&sqlite_dir.path().join("search.sqlite"));
    service
        .save(&SaveNoteRequest {
            id: None,
            session_id: Some("sess-search".to_string()),
            repo: None,
            body: "the flaky download_manager fixture".to_string(),
            now_ms: 1_000,
        })
        .expect("save");
    let hits = service
        .search("flaky download_manager", 20)
        .expect("search");
    assert_eq!(hits.len(), 1, "A1: the note is searchable");
    assert_eq!(hits[0].session_id.as_deref(), Some("sess-search"));
    let miss = service.search("nothing-matches-this", 20).expect("search");
    assert!(miss.is_empty(), "A1: a miss answers an honest empty page");
    assert!(
        service.search("   ", 20).is_err(),
        "A1: an empty query is refused, never a match-all"
    );
}

/// T3/INV-13: the note body is size-bounded and the anchor fields are
/// length-bounded — the service refuses oversized content before any store
/// touch (the store's INV-10 discipline at the service edge).
#[test]
fn oversized_note_bodies_are_refused() {
    let service = service();
    let refused = service.save(&SaveNoteRequest {
        id: None,
        session_id: Some("s1".to_string()),
        repo: None,
        body: "x".repeat(braid_store::notes::MAX_NOTE_BODY_BYTES + 1),
        now_ms: 1,
    });
    assert!(refused.is_err(), "INV-13: the body budget is enforced");
}

/// T3 (the M189 index leg): saving a note indexes it under the `note`
/// source and deleting it removes the entry — the M189 T3 sanctioned
/// "user saved it as notes" path.
#[test]
fn saved_notes_join_the_search_index() {
    let index = Arc::new(SearchIndex::open_in_memory().expect("open index"));
    let service = service().with_search_index(Arc::clone(&index));
    let saved = service
        .save(&SaveNoteRequest {
            id: None,
            session_id: Some("sess-idx".to_string()),
            repo: None,
            body: "the retry loop needs a backoff".to_string(),
            now_ms: 1_000,
        })
        .expect("save");
    let hits = index
        .query(&SearchQuery {
            text: "backoff".to_string(),
            source: Some(SearchSource::Note),
            limit: 10,
        })
        .expect("query");
    assert_eq!(hits.len(), 1, "T3: the note joined the index");
    assert_eq!(hits[0].source_id, saved.note.id);
    assert!(
        service.delete_note(&saved.note.id).expect("delete"),
        "the delete reports the removal"
    );
    // A2's index hygiene: the deleted note's entry is gone too.
    let documents: Vec<SearchDocument> = Vec::new();
    let _ = documents;
    let after = index
        .query(&SearchQuery {
            text: "backoff".to_string(),
            source: Some(SearchSource::Note),
            limit: 10,
        })
        .expect("query after delete");
    assert!(after.is_empty(), "A2: the deleted note left the index");
}
