//! The `note.*` / `bookmark.*` wire methods (M152, `docs/milestones/
//! M152.md`): the protocol surface for the session-notes store — the
//! honest reads and the user actions over the M152 [`NoteService`], the
//! `artifact.*` family shape (`artifacts_wire.rs`).
//!
//! - `note.list` — one bounded page over one anchor's notes plus the
//!   session's bookmarks (Read scope);
//! - `note.put` / `note.delete` — the save/edit and the removal (Act);
//! - `note.search` — the bounded substring search (Read, A1);
//! - `note.export` — the T2 session export into the daemon's Downloads
//!   directory (Act; the peer never names a path, INV-10/INV-12);
//! - `bookmark.put` / `bookmark.delete` — the T1 metadata-only address
//!   bookkeeping (Act).
//!
//! INV-01: every store touch runs inside `spawn_blocking` — the store is
//! sync SQLite. INV-10: the untrusted peer fields are validated before
//! any service is built (a rejected request never touches the
//! filesystem). The service provider is a seam: production resolves
//! [`default_service`] (the private run-dir store), tests wire a
//! temp-rooted service (M24 discipline).

use crate::protocol_v2::{RouteOutcome, V2Error, codes, params, result_envelope};
use anyhow::{Context as _, Result, anyhow};
use braid_proto::v2::{
    BookmarkDeleteParams, BookmarkDeleteResult, BookmarkPutParams, BookmarkPutResult,
    NoteDeleteParams, NoteDeleteResult, NoteExportParams, NoteExportResult, NoteListParams,
    NoteListResult, NotePutParams, NotePutResult, NoteSearchParams, NoteSearchResult,
};
use braid_store::notes::{
    BookmarkRequest, DEFAULT_NOTE_LIST_LIMIT, MAX_NOTE_LIST_LIMIT, NoteService, SaveNoteRequest,
};
use serde_json::Value;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// The production service provider (INV-01: the store opens off the async
/// runtime) — one second SQLite handle on the private run dir (the same
/// construction as the artifact wire's provider).
///
/// # Errors
///
/// [`anyhow::Error`] when the store fails to open.
pub async fn default_service() -> Result<Arc<NoteService>> {
    tokio::task::spawn_blocking(|| -> Result<Arc<NoteService>> {
        let (db, _notice) = braid_store::SqliteStore::open(&braid_store::default_db_path())?;
        Ok(Arc::new(NoteService::new(Arc::new(Mutex::new(Box::new(
            db,
        ))))))
    })
    .await
    .map_err(|err| anyhow!("note service task panicked: {err}"))?
}

/// The `note.*` / `bookmark.*` catalogue arm (M152): one place, like the
/// other catalogue groups. The provider seam resolves the service only
/// after the params validate (REQ-022: params validated before side
/// effects).
pub(crate) async fn route_notes(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &Value,
) -> Result<RouteOutcome, V2Error> {
    route_notes_with(v, id, method, raw_params, default_service).await
}

/// The routed arm over an injectable service provider (the test seam).
pub(crate) async fn route_notes_with<P, Fut>(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &Value,
    provider: P,
) -> Result<RouteOutcome, V2Error>
where
    P: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Arc<NoteService>>>,
{
    match method {
        "note.list" => {
            let p: NoteListParams = params(raw_params)?;
            if !p.anchored() {
                return Err(V2Error::new(
                    codes::PARAMS_INVALID,
                    "note.list needs exactly one anchor — session_id or repo",
                ));
            }
            if !p.limit_bounded() {
                return Err(V2Error::new(
                    codes::PARAMS_INVALID,
                    format!(
                        "note.list limit exceeds the page budget (max {})",
                        braid_proto::v2::MAX_NOTE_LIST_LIMIT
                    ),
                ));
            }
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_note_list(&service, &p).await?;
            result_envelope(v, id, &result)
        }
        "note.put" => {
            let p: NotePutParams = params(raw_params)?;
            if !p.fields_bounded() {
                return Err(V2Error::new(
                    codes::PARAMS_INVALID,
                    format!(
                        "note.put fields exceed the budgets (body max {} bytes)",
                        braid_proto::v2::MAX_NOTE_BODY_BYTES
                    ),
                ));
            }
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_note_put(&service, &p).await?;
            result_envelope(v, id, &result)
        }
        "note.delete" => {
            let p: NoteDeleteParams = params(raw_params)?;
            if !p.fields_bounded() {
                return Err(V2Error::new(
                    codes::PARAMS_INVALID,
                    "note.delete id exceeds the field budget",
                ));
            }
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_note_delete(&service, &p).await?;
            result_envelope(v, id, &result)
        }
        "note.search" => {
            let p: NoteSearchParams = params(raw_params)?;
            if !p.bounded() {
                return Err(V2Error::new(
                    codes::PARAMS_INVALID,
                    "note.search needs a non-empty query within the page budget",
                ));
            }
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_note_search(&service, &p).await?;
            result_envelope(v, id, &result)
        }
        "note.export" => {
            let p: NoteExportParams = params(raw_params)?;
            if !p.fields_bounded() {
                return Err(V2Error::new(
                    codes::PARAMS_INVALID,
                    "note.export session_id exceeds the field budget",
                ));
            }
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_note_export(&service, &p).await?;
            result_envelope(v, id, &result)
        }
        "bookmark.put" => {
            let p: BookmarkPutParams = params(raw_params)?;
            if !p.fields_bounded() {
                return Err(V2Error::new(
                    codes::PARAMS_INVALID,
                    "bookmark.put fields exceed the budgets",
                ));
            }
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_bookmark_put(&service, &p).await?;
            result_envelope(v, id, &result)
        }
        "bookmark.delete" => {
            let p: BookmarkDeleteParams = params(raw_params)?;
            if !p.fields_bounded() {
                return Err(V2Error::new(
                    codes::PARAMS_INVALID,
                    "bookmark.delete id exceeds the field budget",
                ));
            }
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_bookmark_delete(&service, &p).await?;
            result_envelope(v, id, &result)
        }
        // Unreachable: the router arm matches exactly these methods.
        _ => Ok(RouteOutcome::Reply(crate::protocol_v2::error_envelope(
            v,
            id,
            codes::UNKNOWN_METHOD,
            &format!("unknown method '{method}' (see docs/protocol/v2.md §5)"),
        ))),
    }
}

/// `note.list` (M152 T1): one anchor's notes (newest first, with the T2
/// link metadata) plus the session's bookmarks. Blocking store work
/// stays off the async runtime (INV-01).
///
/// # Errors
///
/// [`anyhow::Error`] for an over-budget limit or storage failures.
pub async fn handle_note_list(
    service: &Arc<NoteService>,
    p: &NoteListParams,
) -> Result<NoteListResult> {
    if !p.anchored() {
        return Err(anyhow!("note.list needs exactly one anchor"));
    }
    if !p.limit_bounded() {
        return Err(anyhow!(
            "note.list limit exceeds the page budget (max {})",
            braid_proto::v2::MAX_NOTE_LIST_LIMIT
        ));
    }
    let limit = p.limit.map_or(
        usize::try_from(DEFAULT_NOTE_LIST_LIMIT).unwrap_or(50),
        |value| usize::try_from(value).unwrap_or(50),
    );
    let session_id = p.session_id.clone();
    let repo = p.repo.clone();
    let service = Arc::clone(service);
    let result = tokio::task::spawn_blocking(move || -> Result<NoteListResult> {
        let notes = if let Some(session_id) = &session_id {
            service.list(Some(session_id), None, limit)?
        } else {
            let repo = repo.as_deref().unwrap_or_default();
            service.list(None, Some(repo), limit)?
        };
        let bookmarks = match &session_id {
            Some(session_id) => service.list_bookmarks(session_id, limit)?,
            None => Vec::new(),
        };
        Ok(NoteListResult { notes, bookmarks })
    })
    .await
    .map_err(|err| anyhow!("note.list task panicked: {err}"))??;
    Ok(result)
}

/// `note.put` (M152 T1): the save/edit — the derived T2 links ride the
/// answer, and the honest creation report (INV-14) rides `created`.
///
/// # Errors
///
/// [`anyhow::Error`] for validation or storage failures.
pub async fn handle_note_put(
    service: &Arc<NoteService>,
    p: &NotePutParams,
) -> Result<NotePutResult> {
    if !p.fields_bounded() {
        return Err(anyhow!("note.put fields exceed the budgets"));
    }
    let request = SaveNoteRequest {
        id: p.id.clone(),
        session_id: p.session_id.clone(),
        repo: p.repo.clone(),
        body: p.body.clone(),
        now_ms: braid_store::notes::now_ms(),
    };
    let service = Arc::clone(service);
    let saved = tokio::task::spawn_blocking(move || service.save(&request))
        .await
        .map_err(|err| anyhow!("note.put task panicked: {err}"))?
        .context("note.put failed")?;
    Ok(NotePutResult {
        note: saved.note,
        created: saved.created,
    })
}

/// `note.delete` (M152 T3): the removal — `false` when the id is unknown
/// (INV-15, the honest report).
///
/// # Errors
///
/// [`anyhow::Error`] for storage failures.
pub async fn handle_note_delete(
    service: &Arc<NoteService>,
    p: &NoteDeleteParams,
) -> Result<NoteDeleteResult> {
    if !p.fields_bounded() {
        return Err(anyhow!("note.delete id exceeds the field budget"));
    }
    let id = p.id.clone();
    let service = Arc::clone(service);
    let deleted = tokio::task::spawn_blocking(move || service.delete_note(&id))
        .await
        .map_err(|err| anyhow!("note.delete task panicked: {err}"))?
        .context("note.delete failed")?;
    Ok(NoteDeleteResult { deleted })
}

/// `note.search` (M152 A1): the bounded substring search over the note
/// bodies, newest first.
///
/// # Errors
///
/// [`anyhow::Error`] for an empty query or storage failures.
pub async fn handle_note_search(
    service: &Arc<NoteService>,
    p: &NoteSearchParams,
) -> Result<NoteSearchResult> {
    if !p.bounded() {
        return Err(anyhow!("note.search needs a non-empty query"));
    }
    let limit = p
        .limit
        .map_or(
            usize::try_from(DEFAULT_NOTE_LIST_LIMIT).unwrap_or(50),
            |value| usize::try_from(value).unwrap_or(50),
        )
        .min(MAX_NOTE_LIST_LIMIT);
    let query = p.query.clone();
    let service = Arc::clone(service);
    let notes = tokio::task::spawn_blocking(move || service.search(&query, limit))
        .await
        .map_err(|err| anyhow!("note.search task panicked: {err}"))?
        .context("note.search failed")?;
    Ok(NoteSearchResult { notes })
}

/// `note.export` (M152 T2): the session's notes and bookmarks render into
/// one Markdown file in the daemon's Downloads directory — the peer never
/// names a destination (INV-10/INV-12). Tests drive the dest-injected
/// seam.
///
/// # Errors
///
/// [`anyhow::Error`] for filesystem failures.
pub async fn handle_note_export(
    service: &Arc<NoteService>,
    p: &NoteExportParams,
) -> Result<NoteExportResult> {
    if !p.fields_bounded() {
        return Err(anyhow!("note.export session_id exceeds the field budget"));
    }
    let dest = dirs::download_dir()
        .ok_or_else(|| anyhow!("could not resolve the Downloads directory for the export"))?;
    handle_note_export_with_dest(service, p, &dest).await
}

/// The dest-injected export seam (the test deterministic path; M24).
///
/// # Errors
///
/// See [`handle_note_export`].
pub async fn handle_note_export_with_dest(
    service: &Arc<NoteService>,
    p: &NoteExportParams,
    dest: &Path,
) -> Result<NoteExportResult> {
    if !p.fields_bounded() {
        return Err(anyhow!("note.export session_id exceeds the field budget"));
    }
    let session_id = p.session_id.clone();
    let dest = dest.to_path_buf();
    let service = Arc::clone(service);
    let path = tokio::task::spawn_blocking(move || service.export_session(&session_id, &dest))
        .await
        .map_err(|err| anyhow!("note.export task panicked: {err}"))?
        .context("note.export failed")?;
    Ok(NoteExportResult {
        path: path.display().to_string(),
    })
}

/// `bookmark.put` (M152 T1): record one metadata-only address (INV-14's
/// idempotent upsert on the `(session, kind, target)` triple).
///
/// # Errors
///
/// [`anyhow::Error`] for validation or storage failures.
pub async fn handle_bookmark_put(
    service: &Arc<NoteService>,
    p: &BookmarkPutParams,
) -> Result<BookmarkPutResult> {
    if !p.fields_bounded() {
        return Err(anyhow!("bookmark.put fields exceed the budgets"));
    }
    let request = BookmarkRequest {
        session_id: p.session_id.clone(),
        kind: p.kind.clone(),
        target: p.target.clone(),
        label: p.label.clone(),
        now_ms: braid_store::notes::now_ms(),
    };
    let service = Arc::clone(service);
    let saved = tokio::task::spawn_blocking(move || service.bookmark(&request))
        .await
        .map_err(|err| anyhow!("bookmark.put task panicked: {err}"))?
        .context("bookmark.put failed")?;
    Ok(BookmarkPutResult {
        bookmark: saved.bookmark,
        created: saved.created,
    })
}

/// `bookmark.delete` (M152 T1): the un-bookmark action — `false` when the
/// id is unknown (INV-15).
///
/// # Errors
///
/// [`anyhow::Error`] for storage failures.
pub async fn handle_bookmark_delete(
    service: &Arc<NoteService>,
    p: &BookmarkDeleteParams,
) -> Result<BookmarkDeleteResult> {
    if !p.fields_bounded() {
        return Err(anyhow!("bookmark.delete id exceeds the field budget"));
    }
    let id = p.id.clone();
    let service = Arc::clone(service);
    let deleted = tokio::task::spawn_blocking(move || service.delete_bookmark(&id))
        .await
        .map_err(|err| anyhow!("bookmark.delete task panicked: {err}"))?
        .context("bookmark.delete failed")?;
    Ok(BookmarkDeleteResult { deleted })
}
