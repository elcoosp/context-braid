//! The M152 note service (`docs/milestones/M152.md` T1/T2/T3): the
//! in-process surface for session notes and bookmarks — validation,
//! derived link metadata, events and the M189 index join — over any
//! [`BraidStore`]. The `note.*` / `bookmark.*` wire methods
//! (`crates/braid-daemon/src/notes_wire.rs`) and the `braid notes` verb
//! (`crates/braid-cli/src/cli_notes.rs`) both drive this service; the
//! `ArtifactService` shape is the convention (validate → store write →
//! event).
//!
//! > **T1.** Markdown notes per session/workspace; bookmarks linking to
//! > conversation URLs and turn markers (metadata only); search.
//! > **T2.** Auto-link to commits and PRs; export with the session.
//! > **T3.** Privacy: notes stay local and are excluded from diagnostic
//! > bundles.
//!
//! Privacy shape (T3): notes live only in the private (0700) run-dir
//! store — the service never writes anywhere except the store and the
//! explicit [`NoteService::export_session`] destination the local caller
//! names (the wire method uses the daemon's Downloads directory, never a
//! peer-supplied path, INV-10). Nothing here talks to the network.

use crate::search::{SearchDocument, SearchIndex, SearchSource};
use crate::store::{BraidStore, StoredSessionBookmark, StoredSessionNote};
use anyhow::{Context as _, Result, anyhow};
pub use braid_model::notes::MAX_NOTE_BODY_BYTES;
use braid_model::notes::{
    BookmarkKind, NoteLink, SessionBookmark, SessionNote, compose_bookmark_id, compose_note_id,
    extract_links,
};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The event the durable log records when a note is saved (the
/// `artifact.ingested` convention: a stable kind string, ids in the
/// subject — never content).
pub const EVENT_NOTE_SAVED: &str = "note.saved";
/// The event recorded when a note is deleted.
pub const EVENT_NOTE_DELETED: &str = "note.deleted";
/// The event recorded when a bookmark is recorded.
pub const EVENT_BOOKMARK_RECORDED: &str = "bookmark.recorded";
/// The event recorded when a bookmark is removed.
pub const EVENT_BOOKMARK_REMOVED: &str = "bookmark.removed";
/// The event recorded when a session's notes export to a file.
pub const EVENT_NOTE_EXPORTED: &str = "note.exported";

/// The page budget for the note/bookmark reads (INV-13: bounded
/// resources) — a caller past it is refused, never silently clamped.
pub const MAX_NOTE_LIST_LIMIT: usize = 200;
/// The page size used when a read omits `limit`.
pub const DEFAULT_NOTE_LIST_LIMIT: usize = 50;
/// The per-session bookmark cap (T1; INV-13: a session cannot grow the
/// bookmark table unbounded).
pub const MAX_BOOKMARKS_PER_SESSION: usize = 200;
/// The anchor-field budget (INV-10: session ids, repo labels and the note
/// id are bounded before any store touch).
pub const MAX_ANCHOR_LEN: usize = 256;
/// The bookmark-target budget (INV-10: a conversation URL stays within
/// the practical URL length).
pub const MAX_TARGET_LEN: usize = 2048;
/// The bookmark-label budget (INV-10).
pub const MAX_LABEL_LEN: usize = 256;

/// The request to save one note (T1). Exactly one anchor must be present
/// — a session id or a workspace label; the store refuses to guess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveNoteRequest {
    /// The note id to edit; `None` composes a fresh id (first save).
    pub id: Option<String>,
    /// The session anchor.
    pub session_id: Option<String>,
    /// The workspace anchor.
    pub repo: Option<String>,
    /// The Markdown body.
    pub body: String,
    /// The save clock (epoch ms; the caller's deterministic clock in
    /// tests, the wall clock in production).
    pub now_ms: u64,
}

/// The save answer: the document plus whether this call created the row
/// (the INV-14 honest report — an edit updates in place).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SavedNote {
    /// The saved note document.
    pub note: SessionNote,
    /// `true` exactly when this call created the row.
    pub created: bool,
}

/// The request to record one bookmark (T1): a metadata-only address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookmarkRequest {
    /// The session the bookmark belongs to.
    pub session_id: String,
    /// The kind wire token (`conversation_url`/`turn_marker`).
    pub kind: String,
    /// The conversation URL or turn id (stored as an address, INV-11).
    pub target: String,
    /// The optional user label.
    pub label: Option<String>,
    /// The record clock (epoch ms).
    pub now_ms: u64,
}

/// The bookmark answer: the row plus whether this call created it (the
/// INV-14 honest report — a re-bookmark is an update, never a duplicate).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SavedBookmark {
    /// The bookmark document.
    pub bookmark: SessionBookmark,
    /// `true` exactly when this call created the row.
    pub created: bool,
}

/// The session-notes service (T1/T2/T3) over any [`BraidStore`], with the
/// optional M189 search-index join (the `note` source — T3's "unless the
/// user saved it as notes" sanctioned path).
pub struct NoteService {
    store: Arc<Mutex<Box<dyn BraidStore>>>,
    index: Option<Arc<SearchIndex>>,
}

impl NoteService {
    /// Builds the service over any [`BraidStore`].
    #[must_use]
    pub fn new(store: Arc<Mutex<Box<dyn BraidStore>>>) -> Self {
        Self { store, index: None }
    }

    /// Joins the M189 search index: saved notes index under the `note`
    /// source and deletions remove their entries (T3's sanctioned path).
    #[must_use]
    pub fn with_search_index(mut self, index: Arc<SearchIndex>) -> Self {
        self.index = Some(index);
        self
    }

    /// Saves one note (T1): validates the anchor + body budgets, derives
    /// the T2 link metadata, composes the id on first save, upserts the
    /// row and records the durable `note.saved` event. Edits through the
    /// same id keep the created stamp (INV-14: an edit never duplicates).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the anchor is missing or oversized, the
    /// body is empty or over budget, or the store fails.
    pub fn save(&self, request: &SaveNoteRequest) -> Result<SavedNote> {
        validate_anchor(request.session_id.as_deref(), request.repo.as_deref())?;
        let body = request.body.trim();
        if body.is_empty() {
            return Err(anyhow!("a note body must not be empty"));
        }
        if body.len() > braid_model::notes::MAX_NOTE_BODY_BYTES {
            return Err(anyhow!(
                "the note body exceeds the budget (max {} bytes)",
                braid_model::notes::MAX_NOTE_BODY_BYTES
            ));
        }
        let links = extract_links(body);
        let id = match &request.id {
            Some(id) => {
                if id.is_empty() || id.len() > MAX_ANCHOR_LEN {
                    return Err(anyhow!("the note id is empty or over budget"));
                }
                id.clone()
            }
            None => compose_note_id(request.session_id.as_deref(), request.repo.as_deref(), body),
        };
        let store = self
            .store
            .lock()
            .map_err(|_| anyhow!("store lock poisoned"))?;
        // An edit keeps the first created stamp (the M131 upsert
        // discipline: retries never regress, INV-14).
        let created_ms = created_note(&store, &id)?.map_or(request.now_ms, |row| row.created_ms);
        let row = StoredSessionNote {
            id: id.clone(),
            session_id: request.session_id.clone(),
            repo: request.repo.clone(),
            body: body.to_string(),
            links_json: serde_json::to_string(&links).unwrap_or_else(|_| "[]".to_string()),
            created_ms,
            updated_ms: request.now_ms,
        };
        let created = store.upsert_note(&row)?;
        store.record_event(EVENT_NOTE_SAVED, &format!("note:{id}"), request.now_ms)?;
        let note = SessionNote {
            id,
            session_id: request.session_id.clone(),
            repo: request.repo.clone(),
            body: body.to_string(),
            links,
            created_ms,
            updated_ms: request.now_ms,
        };
        self.index_note(&note);
        Ok(SavedNote { note, created })
    }

    /// Deletes one note (T3's removal path): the row and its M189 index
    /// entry go together. Returns whether a row was removed.
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the store fails.
    pub fn delete_note(&self, id: &str) -> Result<bool> {
        let store = self
            .store
            .lock()
            .map_err(|_| anyhow!("store lock poisoned"))?;
        let removed = store.delete_note(id)?;
        if removed {
            store.record_event(EVENT_NOTE_DELETED, &format!("note:{id}"), now_ms())?;
            if let Some(index) = &self.index {
                index.delete_source(SearchSource::Note, id)?;
            }
        }
        Ok(removed)
    }

    /// Reads one note by id (the honest single-document read; `None` when
    /// the id is unknown — INV-15, a missing note is a result, not an
    /// error).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the store fails.
    pub fn get(&self, id: &str) -> Result<Option<SessionNote>> {
        let row = self
            .store
            .lock()
            .map_err(|_| anyhow!("store lock poisoned"))?
            .note(id)?;
        row.map(|row| from_row(&row)).transpose()
    }

    /// Lists one anchor's notes, newest first (T1). Exactly one anchor is
    /// required — the same rule `save` enforces.
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the anchor is missing/ambiguous, the limit
    /// is over budget, or the store fails.
    pub fn list(
        &self,
        session_id: Option<&str>,
        repo: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SessionNote>> {
        validate_anchor(session_id, repo)?;
        if limit > MAX_NOTE_LIST_LIMIT {
            return Err(anyhow!(
                "the note list limit exceeds the page budget (max {MAX_NOTE_LIST_LIMIT})"
            ));
        }
        let rows = self
            .store
            .lock()
            .map_err(|_| anyhow!("store lock poisoned"))?;
        let stored = if let Some(session_id) = session_id {
            rows.notes_for_session(session_id, limit)?
        } else {
            let repo = repo.unwrap_or_default();
            rows.notes_for_repo(repo, limit)?
        };
        stored.iter().map(from_row).collect()
    }

    /// Searches the notes (A1 "searchable"): a bounded substring match
    /// over the bodies. An empty query is refused — never an unbounded
    /// match-all.
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] for an empty query, an over-budget limit or a
    /// store failure.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<SessionNote>> {
        if query.trim().is_empty() {
            return Err(anyhow!("the note search query must not be empty"));
        }
        if limit > MAX_NOTE_LIST_LIMIT {
            return Err(anyhow!(
                "the note search limit exceeds the page budget (max {MAX_NOTE_LIST_LIMIT})"
            ));
        }
        let rows = self
            .store
            .lock()
            .map_err(|_| anyhow!("store lock poisoned"))?
            .search_notes(query, limit)?;
        rows.iter().map(from_row).collect()
    }

    /// Records one bookmark (T1): validates the kind/target/label budgets,
    /// composes the stable id from the `(session, kind, target)` triple and
    /// upserts — re-bookmarking the same target updates in place (INV-14).
    /// A session past [`MAX_BOOKMARKS_PER_SESSION`] refuses (INV-13).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] for unknown kinds, oversized fields, the
    /// per-session cap or a store failure.
    pub fn bookmark(&self, request: &BookmarkRequest) -> Result<SavedBookmark> {
        let kind = BookmarkKind::parse(&request.kind).ok_or_else(|| {
            anyhow!(
                "unknown bookmark kind {:?} — conversation_url|turn_marker",
                request.kind
            )
        })?;
        if request.session_id.is_empty() || request.session_id.len() > MAX_ANCHOR_LEN {
            return Err(anyhow!(
                "the bookmark session anchor is missing or oversized"
            ));
        }
        let target = request.target.trim();
        if target.is_empty() || target.len() > MAX_TARGET_LEN {
            return Err(anyhow!(
                "the bookmark target is empty or over budget (max {MAX_TARGET_LEN} chars)"
            ));
        }
        if let Some(label) = &request.label
            && label.len() > MAX_LABEL_LEN
        {
            return Err(anyhow!(
                "the bookmark label exceeds the budget (max {MAX_LABEL_LEN} chars)"
            ));
        }
        let store = self
            .store
            .lock()
            .map_err(|_| anyhow!("store lock poisoned"))?;
        let existing = store.bookmarks_for_session(&request.session_id, MAX_NOTE_LIST_LIMIT)?;
        let prior = existing
            .iter()
            .find(|row| row.kind == kind.as_str() && row.target == target);
        if prior.is_none() && existing.len() >= MAX_BOOKMARKS_PER_SESSION {
            return Err(anyhow!(
                "session {} holds the bookmark cap ({MAX_BOOKMARKS_PER_SESSION})",
                request.session_id
            ));
        }
        let created_ms = prior.map_or(request.now_ms, |row| row.created_ms);
        let row = StoredSessionBookmark {
            id: compose_bookmark_id(&request.session_id, kind.as_str(), target),
            session_id: request.session_id.clone(),
            kind: kind.as_str().to_string(),
            target: target.to_string(),
            label: request.label.clone(),
            created_ms,
            updated_ms: request.now_ms,
        };
        let created = store.upsert_bookmark(&row)?;
        store.record_event(
            EVENT_BOOKMARK_RECORDED,
            &format!("session:{}", request.session_id),
            request.now_ms,
        )?;
        Ok(SavedBookmark {
            bookmark: bookmark_document(&row),
            created,
        })
    }

    /// Deletes one bookmark (the un-bookmark action). Returns whether a
    /// row was removed.
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the store fails.
    pub fn delete_bookmark(&self, id: &str) -> Result<bool> {
        let store = self
            .store
            .lock()
            .map_err(|_| anyhow!("store lock poisoned"))?;
        let removed = store.delete_bookmark(id)?;
        if removed {
            store.record_event(EVENT_BOOKMARK_REMOVED, &format!("bookmark:{id}"), now_ms())?;
        }
        Ok(removed)
    }

    /// Lists one session's bookmarks, newest first (T1).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the limit is over budget or the store fails.
    pub fn list_bookmarks(&self, session_id: &str, limit: usize) -> Result<Vec<SessionBookmark>> {
        if limit > MAX_NOTE_LIST_LIMIT {
            return Err(anyhow!(
                "the bookmark list limit exceeds the page budget (max {MAX_NOTE_LIST_LIMIT})"
            ));
        }
        let rows = self
            .store
            .lock()
            .map_err(|_| anyhow!("store lock poisoned"))?
            .bookmarks_for_session(session_id, limit)?;
        Ok(rows.iter().map(bookmark_document).collect())
    }

    /// Exports one session's notes and bookmarks as one self-contained
    /// Markdown document (T2 "export with the session"), written
    /// atomically (`.part` → rename, the INV-06 staging discipline) into
    /// `dest` as `session-notes-<session>.md`. Returns the written path.
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] for an empty session id, a destination that is
    /// not a directory, or a store/filesystem failure.
    pub fn export_session(&self, session_id: &str, dest: &Path) -> Result<PathBuf> {
        if session_id.trim().is_empty() {
            return Err(anyhow!("the export session anchor must not be empty"));
        }
        if !dest.is_dir() {
            return Err(anyhow!(
                "the export destination {} is not a directory",
                dest.display()
            ));
        }
        let notes = self.list(Some(session_id), None, MAX_NOTE_LIST_LIMIT)?;
        let bookmarks = self.list_bookmarks(session_id, MAX_NOTE_LIST_LIMIT)?;
        let document = render_export(session_id, &notes, &bookmarks);
        let target = dest.join(format!("session-notes-{}.md", slug(session_id)));
        let part = target.with_extension("md.part");
        std::fs::write(&part, document.as_bytes())
            .with_context(|| format!("writing {}", part.display()))?;
        std::fs::rename(&part, &target)
            .with_context(|| format!("renaming the export into {}", target.display()))?;
        let store = self
            .store
            .lock()
            .map_err(|_| anyhow!("store lock poisoned"))?;
        store.record_event(
            EVENT_NOTE_EXPORTED,
            &format!("session:{session_id}"),
            now_ms(),
        )?;
        Ok(target)
    }

    /// Joins the M189 index (the T3 sanctioned `note` source): the note's
    /// first line is the title, the body is the searchable text — the
    /// user authored both (never conversation content, INV-11). A failed
    /// index write is absorbed: the store stays the source of truth and
    /// the FTS index is rebuildable from it.
    fn index_note(&self, note: &SessionNote) {
        let Some(index) = &self.index else {
            return;
        };
        // The index appends rows, so a re-index (an edit) replaces the
        // prior entry first — an edit never duplicates.
        let _ = index.delete_source(SearchSource::Note, &note.id);
        let title: String = note
            .body
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(80)
            .collect();
        let document = SearchDocument {
            source: SearchSource::Note,
            source_id: note.id.clone(),
            title,
            body: note.body.clone(),
        };
        let _ = index.index_document(&document);
    }
}

/// Reads one stored note by id through the store (the save path's
/// created-stamp lookup).
fn created_note(
    store: &std::sync::MutexGuard<'_, Box<dyn BraidStore>>,
    id: &str,
) -> Result<Option<StoredSessionNote>> {
    store.note(id)
}

/// Maps one stored row into the domain document (the `artifacts::from_row`
/// shape): the links JSON is derived, re-derivable metadata — a malformed
/// array degrades to no links, never a failure.
///
/// # Errors
///
/// [`anyhow::Error`] never (the links JSON parse is total); the signature
/// keeps the `iter().map(...).collect()` shape the callers share.
pub fn from_row(row: &StoredSessionNote) -> Result<SessionNote> {
    let links: Vec<NoteLink> = serde_json::from_str(&row.links_json).unwrap_or_default();
    Ok(SessionNote {
        id: row.id.clone(),
        session_id: row.session_id.clone(),
        repo: row.repo.clone(),
        body: row.body.clone(),
        links,
        created_ms: row.created_ms,
        updated_ms: row.updated_ms,
    })
}

/// Maps one stored bookmark row into the domain document. An unknown kind
/// token (a future catalogue version's stored row) surfaces honestly as
/// the parse fallback the [`BookmarkKind::parse`] contract defines.
#[must_use]
pub fn bookmark_document(row: &StoredSessionBookmark) -> SessionBookmark {
    SessionBookmark {
        id: row.id.clone(),
        session_id: row.session_id.clone(),
        kind: BookmarkKind::parse(&row.kind).unwrap_or(BookmarkKind::TurnMarker),
        target: row.target.clone(),
        label: row.label.clone(),
        created_ms: row.created_ms,
        updated_ms: row.updated_ms,
    }
}

/// Renders the export document (T2): one Markdown file with the notes
/// (each with its derived link metadata) and the bookmark list — the
/// whole session annotation set travels together.
#[must_use]
pub fn render_export(
    session_id: &str,
    notes: &[SessionNote],
    bookmarks: &[SessionBookmark],
) -> String {
    let mut out = String::new();
    out.push_str("# Session notes — ");
    use std::fmt::Write as _;
    write!(out, "# Session notes — {session_id}\n\n").ok();
    use std::fmt::Write as _;
    write!(out, "Exported {} note(s).\n\n", notes.len()).ok();
    for note in notes {
        use std::fmt::Write as _;
        write!(out, "## Note {}\n\n", note.id).ok();
        use std::fmt::Write as _;
        write!(out, 
            "_anchor {} — created {} ms, updated {} ms_\n\n",
            note.repo
                .as_deref()
                .or(note.session_id.as_deref())
                .unwrap_or("unanchored"),
            note.created_ms,
            note.updated_ms,
        ).ok();
        out.push_str(&note.body);
        out.push_str("\n\n");
        if !note.links.is_empty() {
            out.push_str("Links:\n");
            for link in &note.links {
                match link.kind {
                    braid_model::notes::NoteLinkKind::Commit => {
                        use std::fmt::Write as _;
                        write!(out, 
                            "- commit `{}`\n",
                            link.sha.as_deref().unwrap_or_default()
                        ).ok();
                    }
                    braid_model::notes::NoteLinkKind::PullRequest => {
                        let repo = link.repo.as_deref().unwrap_or("");
                        use std::fmt::Write as _;
                        write!(out, 
                            "- pull request {}#{}\n",
                            repo,
                            link.number.unwrap_or(0)
                        ).ok();
                    }
                }
            }
            out.push('\n');
        }
    }
    if !bookmarks.is_empty() {
        out.push_str("## Bookmarks\n\n");
        for bookmark in bookmarks {
            let label = bookmark.label.as_deref().unwrap_or("");
            use std::fmt::Write as _;
            write!(out, 
                "- {} `{}` ({label})\n",
                bookmark.kind.as_str(),
                bookmark.target,
            ).ok();
        }
    }
    out
}

/// Validates the note anchor rule (T1): exactly one of the two anchors,
/// each within the field budget.
fn validate_anchor(session_id: Option<&str>, repo: Option<&str>) -> Result<()> {
    match (session_id, repo) {
        (Some(session_id), None) => bounded(session_id, "session anchor"),
        (None, Some(repo)) => bounded(repo, "repo anchor"),
        (Some(_), Some(_)) => Err(anyhow!(
            "a note carries exactly one anchor — a session or a workspace, never both"
        )),
        (None, None) => Err(anyhow!(
            "a note needs an anchor — a session id or a workspace label"
        )),
    }
}

/// The INV-10 field-budget guard for the anchor fields.
fn bounded(value: &str, field: &str) -> Result<()> {
    if value.is_empty() || value.len() > MAX_ANCHOR_LEN {
        return Err(anyhow!("the {field} is empty or over budget"));
    }
    Ok(())
}

/// Slugs the session id for the export file name (the
/// `compose_artifact_id` hostility discipline: a hostile id slugs into a
/// bounded, harmless name).
fn slug(session_id: &str) -> String {
    session_id
        .chars()
        .take(48)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// The wall-clock stamp (the `artifacts::now_ms` convention).
#[must_use]
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::{NoteService, SaveNoteRequest};
    use crate::InMemoryStore;
    use std::sync::{Arc, Mutex};

    #[test]
    fn save_reports_derived_links_and_creation() -> anyhow::Result<()> {
        let service = NoteService::new(Arc::new(Mutex::new(Box::new(InMemoryStore::new()))));
        let first = service.save(&SaveNoteRequest {
            id: None,
            session_id: Some("s1".to_string()),
            repo: None,
            body: "see abc1234 and #12".to_string(),
            now_ms: 1,
        })?;
        assert!(first.created, "the first save creates");
        assert_eq!(first.note.links.len(), 2, "the T2 metadata derives");
        let edit = service.save(&SaveNoteRequest {
            id: Some(first.note.id.clone()),
            session_id: Some("s1".to_string()),
            repo: None,
            body: "see abc1234, #12 and https://github.com/o/r/pull/3".to_string(),
            now_ms: 2,
        })?;
        assert!(!edit.created, "INV-14: the edit updates in place");
        assert_eq!(edit.note.created_ms, 1, "the first stamp survives");
        Ok(())
    }
}
