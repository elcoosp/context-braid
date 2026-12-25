//! The M152 notes demo (`docs/milestones/M152.md`): the session-notes
//! service end-to-end over the in-memory store — save a note with the
//! derived T2 links, bookmark the conversation URL, search (A1) and
//! export the session (T2).
//!
//! Run: `cargo run -p braid-store --example notes_demo`

use braid_store::InMemoryStore;
use braid_store::notes::{BookmarkRequest, NoteService, SaveNoteRequest};
use std::sync::{Arc, Mutex};

fn main() -> anyhow::Result<()> {
    let service = NoteService::new(Arc::new(Mutex::new(Box::new(InMemoryStore::new()))));
    let saved = service.save(&SaveNoteRequest {
        id: None,
        session_id: Some("sess-demo".to_string()),
        repo: None,
        body: "The retry loop is fixed — landed in abc1234, review \
               https://github.com/elcoosp/context-braid/pull/42."
            .to_string(),
        now_ms: 1_000,
    })?;
    println!(
        "saved {} ({} derived link(s))",
        saved.note.id,
        saved.note.links.len()
    );
    let bookmark = service.bookmark(&BookmarkRequest {
        session_id: "sess-demo".to_string(),
        kind: "conversation_url".to_string(),
        target: "https://chat.example/conv/7".to_string(),
        label: Some("the thread".to_string()),
        now_ms: 2_000,
    })?;
    println!(
        "bookmarked {} → {}",
        bookmark.bookmark.id, bookmark.bookmark.target
    );
    let hits = service.search("retry loop", 10)?;
    println!("search: {} hit(s)", hits.len());
    let dir = std::env::temp_dir().join("braid-notes-demo");
    std::fs::create_dir_all(&dir)?;
    let path = service.export_session("sess-demo", &dir)?;
    println!("exported → {}", path.display());
    Ok(())
}
