//! The `note.*` / `bookmark.*` catalogue methods (M152,
//! `docs/milestones/M152.md`): the wire surface for the session-notes
//! store — own file for the M1 A3 source budget, re-exported through
//! `v2` so the schema projection and the wire stay in one namespace
//! (the `v2_artifacts` shape).
//!
//! M152 T1: markdown notes per session/workspace, bookmarks to
//! conversation URLs and turn markers (metadata only) and search; T2
//! adds the derived commit/PR link metadata (rids on the note document)
//! and the session export; T3 keeps the notes local (the export
//! destination is the daemon's Downloads directory — the peer never
//! names a path, INV-10/INV-12).
//!
//! INV-10: the untrusted peer fields are size-bounded and rejected
//! wholesale with the coded validation error. INV-13: every read is a
//! bounded page, refused past the budget — never silently clamped.

use braid_model::notes::{SessionBookmark, SessionNote};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Field-length budget for one untrusted peer field (INV-10): note ids,
/// session ids and repo labels; anything longer is rejected with the
/// coded validation error before any store touch.
pub const MAX_NOTE_FIELD_LEN: usize = 256;

/// The wire mirror of the note-body budget (INV-13/T3: notes are
/// annotations, not paste bins) — a request past it is rejected before
/// any store touch.
pub const MAX_NOTE_BODY_BYTES: usize = 64 * 1024;

/// The bookmark-target budget (INV-10: a conversation URL stays within
/// the practical URL length).
pub const MAX_BOOKMARK_TARGET_LEN: usize = 2048;

/// The bookmark-label budget (INV-10).
pub const MAX_BOOKMARK_LABEL_LEN: usize = 256;

/// The page-size budget for the note reads (INV-13: bounded resources) —
/// a request past it is rejected, never silently clamped.
pub const MAX_NOTE_LIST_LIMIT: u32 = 200;

/// The page size used when a note read omits `limit`.
pub const DEFAULT_NOTE_LIST_LIMIT: u32 = 50;

/// `note.list` params (M152 T1): one bounded page over one anchor's
/// notes — exactly one of `session_id` / `repo` must be present (the
/// store refuses to guess the anchor), newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NoteListParams {
    /// The session anchor (`None` for a workspace read).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The workspace anchor (`None` for a session read).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// The page size (INV-13 bound; defaults to
    /// [`DEFAULT_NOTE_LIST_LIMIT`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

impl NoteListParams {
    /// Whether the request names exactly one anchor within the field
    /// budget (INV-10/T1).
    #[must_use]
    pub fn anchored(&self) -> bool {
        match (&self.session_id, &self.repo) {
            (Some(session_id), None) | (None, Some(session_id)) => {
                !session_id.is_empty() && session_id.len() <= MAX_NOTE_FIELD_LEN
            }
            _ => false,
        }
    }

    /// Whether the request respects the page budget (INV-13); the handler
    /// rejects the whole request otherwise (REQ-022).
    #[must_use]
    pub fn limit_bounded(&self) -> bool {
        self.limit.is_none_or(|limit| limit <= MAX_NOTE_LIST_LIMIT)
    }
}

/// `note.list` result (M152 T1): the anchor's notes (newest first) with
/// the derived T2 link metadata, plus the session's bookmarks (the T1
/// metadata-only addresses — conversation URLs and turn markers).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NoteListResult {
    /// The notes on this page (newest first, the store's order).
    pub notes: Vec<SessionNote>,
    /// The session's bookmarks (session reads only; empty for a
    /// workspace read — bookmarks are session-scoped, T1).
    pub bookmarks: Vec<SessionBookmark>,
}

/// `note.put` params (M152 T1): save one note — create with `id: None`,
/// edit through the existing id. Exactly one anchor must be present (the
/// same rule the store enforces).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NotePutParams {
    /// The note id to edit; `None` composes a fresh id (INV-14: the
    /// composed id is a pure function of the anchor and body, so a
    /// client retry without an id updates nothing twice).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The session anchor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The workspace anchor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// The Markdown body (INV-13 budget: [`MAX_NOTE_BODY_BYTES`]).
    pub body: String,
}

impl NotePutParams {
    /// Whether the untrusted fields respect the budgets (INV-10/INV-13).
    #[must_use]
    pub fn fields_bounded(&self) -> bool {
        let anchors_bounded = [&self.session_id, &self.repo].iter().all(|anchor| {
            anchor
                .as_ref()
                .is_none_or(|value| value.len() <= MAX_NOTE_FIELD_LEN)
        });
        let id_bounded = self
            .id
            .as_ref()
            .is_none_or(|id| !id.is_empty() && id.len() <= MAX_NOTE_FIELD_LEN);
        anchors_bounded && id_bounded && self.body.len() <= MAX_NOTE_BODY_BYTES
    }
}

/// `note.put` result (M152 T1): the saved document (with the derived T2
/// links) and the honest creation report (INV-14).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NotePutResult {
    /// The saved note.
    pub note: SessionNote,
    /// `true` exactly when this call created the row (an edit reports
    /// `false`).
    pub created: bool,
}

/// `note.delete` params (M152 T3): the note id to remove.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NoteDeleteParams {
    /// The stable note id.
    pub id: String,
}

impl NoteDeleteParams {
    /// Whether the untrusted id respects the field budget (INV-10).
    #[must_use]
    pub fn fields_bounded(&self) -> bool {
        !self.id.is_empty() && self.id.len() <= MAX_NOTE_FIELD_LEN
    }
}

/// `note.delete` result (M152 T3): `true` when a row was removed,
/// `false` when the id was unknown — the honest report (INV-15).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NoteDeleteResult {
    /// `true` exactly when a row was removed.
    pub deleted: bool,
}

/// `note.search` params (M152 A1): the bounded substring search over the
/// note bodies. The raw query is data (INV-11) — `%`/`_` are literalized
/// by the store, never wildcards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NoteSearchParams {
    /// The query text (A1; empty is the coded validation error).
    pub query: String,
    /// The maximum hits (INV-13 bound; defaults to the list default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

impl NoteSearchParams {
    /// Whether the query is non-empty and the page budget holds
    /// (INV-13/INV-10).
    #[must_use]
    pub fn bounded(&self) -> bool {
        !self.query.trim().is_empty() && self.limit.is_none_or(|limit| limit <= MAX_NOTE_LIST_LIMIT)
    }
}

/// `note.search` result (M152 A1): the matched notes, newest first,
/// with their derived link metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NoteSearchResult {
    /// The matched notes (newest first, the store's order).
    pub notes: Vec<SessionNote>,
}

/// `note.export` params (M152 T2): export one session's notes and
/// bookmarks. The destination is the daemon's Downloads directory — the
/// peer never names a path (INV-10/INV-12, the `artifact.export`
/// convention).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NoteExportParams {
    /// The session whose annotations export.
    pub session_id: String,
}

impl NoteExportParams {
    /// Whether the untrusted id respects the field budget (INV-10).
    #[must_use]
    pub fn fields_bounded(&self) -> bool {
        !self.session_id.is_empty() && self.session_id.len() <= MAX_NOTE_FIELD_LEN
    }
}

/// `note.export` result (M152 T2): the exported Markdown file's path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NoteExportResult {
    /// The exported file path (inside the daemon's Downloads directory).
    pub path: String,
}

/// `bookmark.put` params (M152 T1): record one metadata-only address —
/// a conversation URL or a turn marker. The `(session, kind, target)`
/// triple is the store's primary key, so a re-bookmark updates in place
/// (INV-14).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BookmarkPutParams {
    /// The session the bookmark belongs to.
    pub session_id: String,
    /// The kind wire token (`conversation_url`/`turn_marker`).
    pub kind: String,
    /// The addressed conversation URL or turn id (metadata only, INV-11:
    /// stored as an address, never fetched).
    pub target: String,
    /// The optional user label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

impl BookmarkPutParams {
    /// Whether the untrusted fields respect the budgets (INV-10).
    #[must_use]
    pub fn fields_bounded(&self) -> bool {
        !self.session_id.is_empty()
            && self.session_id.len() <= MAX_NOTE_FIELD_LEN
            && !self.kind.is_empty()
            && self.kind.len() <= MAX_NOTE_FIELD_LEN
            && !self.target.trim().is_empty()
            && self.target.len() <= MAX_BOOKMARK_TARGET_LEN
            && self
                .label
                .as_ref()
                .is_none_or(|label| label.len() <= MAX_BOOKMARK_LABEL_LEN)
    }
}

/// `bookmark.put` result (M152 T1): the recorded bookmark and the honest
/// creation report (INV-14).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BookmarkPutResult {
    /// The recorded bookmark.
    pub bookmark: SessionBookmark,
    /// `true` exactly when this call created the row (a re-bookmark
    /// reports `false`).
    pub created: bool,
}

/// `bookmark.delete` params (M152 T1): the bookmark id to remove.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BookmarkDeleteParams {
    /// The stable bookmark id.
    pub id: String,
}

impl BookmarkDeleteParams {
    /// Whether the untrusted id respects the field budget (INV-10).
    #[must_use]
    pub fn fields_bounded(&self) -> bool {
        !self.id.is_empty() && self.id.len() <= MAX_NOTE_FIELD_LEN
    }
}

/// `bookmark.delete` result (M152 T1): `true` when a row was removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BookmarkDeleteResult {
    /// `true` exactly when a row was removed.
    pub deleted: bool,
}

#[cfg(test)]
mod tests {
    use super::{
        BookmarkDeleteParams, BookmarkPutParams, DEFAULT_NOTE_LIST_LIMIT, MAX_BOOKMARK_LABEL_LEN,
        MAX_BOOKMARK_TARGET_LEN, MAX_NOTE_BODY_BYTES, MAX_NOTE_FIELD_LEN, MAX_NOTE_LIST_LIMIT,
        NoteDeleteParams, NoteExportParams, NoteListParams, NotePutParams, NoteSearchParams,
    };

    /// INV-13: the page budget rejects oversized limits (the handler
    /// turns a `false` budget into the coded validation error).
    #[test]
    fn list_limits_past_the_budget_are_rejected() {
        let ok = NoteListParams {
            session_id: Some("s1".into()),
            repo: None,
            limit: Some(MAX_NOTE_LIST_LIMIT),
        };
        assert!(ok.anchored());
        assert!(ok.limit_bounded());
        let oversized = NoteListParams {
            session_id: Some("s1".into()),
            repo: None,
            limit: Some(MAX_NOTE_LIST_LIMIT + 1),
        };
        assert!(!oversized.limit_bounded());
        let default = NoteListParams {
            session_id: Some("s1".into()),
            repo: None,
            limit: None,
        };
        assert!(default.limit_bounded());
        assert_eq!(DEFAULT_NOTE_LIST_LIMIT, 50);
    }

    /// T1: the anchor rule rides the wire too — exactly one anchor, never
    /// both, never neither, never oversized (INV-10).
    #[test]
    fn the_anchor_rule_is_wire_enforced() {
        let session = NoteListParams {
            session_id: Some("sess-a".into()),
            repo: None,
            limit: None,
        };
        let repo = NoteListParams {
            session_id: None,
            repo: Some("braid".into()),
            limit: None,
        };
        assert!(session.anchored() && repo.anchored());
        let neither = NoteListParams {
            session_id: None,
            repo: None,
            limit: None,
        };
        let both = NoteListParams {
            session_id: Some("sess-a".into()),
            repo: Some("braid".into()),
            limit: None,
        };
        assert!(!neither.anchored());
        assert!(!both.anchored(), "T1: a note carries exactly one anchor");
        let oversized = NoteListParams {
            session_id: Some("s".repeat(MAX_NOTE_FIELD_LEN + 1)),
            repo: None,
            limit: None,
        };
        assert!(!oversized.anchored());
    }

    /// INV-10/INV-13: the note/bookmark field budgets reject the whole
    /// request before any store touch.
    #[test]
    fn field_budgets_are_enforced_on_the_wire() {
        let ok_body = "a reasonable note".to_string();
        assert!(
            NotePutParams {
                id: None,
                session_id: Some("s1".into()),
                repo: None,
                body: ok_body,
            }
            .fields_bounded()
        );
        assert!(
            !NotePutParams {
                id: None,
                session_id: Some("s1".into()),
                repo: None,
                body: "x".repeat(MAX_NOTE_BODY_BYTES + 1),
            }
            .fields_bounded()
        );
        assert!(
            !NotePutParams {
                id: Some("a".repeat(MAX_NOTE_FIELD_LEN + 1)),
                session_id: Some("s1".into()),
                repo: None,
                body: "body".into(),
            }
            .fields_bounded()
        );
        assert!(
            NotePutParams {
                id: None,
                session_id: Some("s1".into()),
                repo: None,
                body: "body".into(),
            }
            .fields_bounded()
        );
        let bookmark = BookmarkPutParams {
            session_id: "s1".into(),
            kind: "conversation_url".into(),
            target: "https://chat.example/conv/1".into(),
            label: Some("the thread".into()),
        };
        assert!(bookmark.fields_bounded());
        let oversized_target = BookmarkPutParams {
            target: "u".repeat(MAX_BOOKMARK_TARGET_LEN + 1),
            ..bookmark.clone()
        };
        assert!(!oversized_target.fields_bounded());
        let oversized_label = BookmarkPutParams {
            label: Some("l".repeat(MAX_BOOKMARK_LABEL_LEN + 1)),
            ..bookmark
        };
        assert!(!oversized_label.fields_bounded());
        assert!(
            NoteDeleteParams {
                id: "note-0123456789ab".into(),
            }
            .fields_bounded()
        );
        assert!(
            NoteExportParams {
                session_id: "sess-a".into(),
            }
            .fields_bounded()
        );
        assert!(
            BookmarkDeleteParams {
                id: "bm-01234567".into(),
            }
            .fields_bounded()
        );
        assert!(
            !NoteSearchParams {
                query: "   ".into(),
                limit: None,
            }
            .bounded(),
            "A1: an empty query is refused, never a match-all"
        );
    }
}
