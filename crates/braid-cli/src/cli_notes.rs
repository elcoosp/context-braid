//! The `braid notes` subcommand (M152 T1/T2/T3, `docs/milestones/M152.md`):
//! the local CLI over the session-notes service — put (create/edit),
//! list, show, search, delete, the bookmark bookkeeping and the T2
//! session export. Every verb runs against the private run directory's
//! store; nothing scans, uploads or deletes without the explicit
//! invocation (INV-12), and the notes never leave the machine except
//! through the explicit `export` (T3: local-only).

use anyhow::{Context as _, Result};
use braid_model::notes::{SessionBookmark, SessionNote};
use braid_store::notes::{
    BookmarkRequest, DEFAULT_NOTE_LIST_LIMIT, MAX_NOTE_LIST_LIMIT, NoteService, SaveNoteRequest,
};
use braid_store::{SqliteStore, default_db_path};
use clap::{Parser, Subcommand};
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// The `braid notes` argument surface (T1/T2): one verb per invocation,
/// so the destructive one carries its own explicit id.
#[derive(Debug, Parser)]
#[command(name = "braid notes", about = "Manage the session notes and bookmarks")]
pub struct NotesArgs {
    /// The verb to run.
    #[command(subcommand)]
    pub command: NotesCommand,
    /// Emit machine-readable JSON instead of a human table.
    #[arg(long, global = true)]
    pub json: bool,
}

/// The `braid notes` verbs (T1 `put/list/search` + the bookmark
/// bookkeeping + the T2 `export`).
#[derive(Debug, Subcommand)]
pub enum NotesCommand {
    /// Save one note (create with a composed id, edit through `--id`).
    /// Exactly one anchor is required: `--session` or `--repo`.
    Put {
        /// The note id to edit (omit to create a fresh note).
        #[arg(long, value_name = "ID")]
        id: Option<String>,
        /// The session anchor.
        #[arg(long, value_name = "SESSION")]
        session: Option<String>,
        /// The workspace anchor.
        #[arg(long, value_name = "REPO")]
        repo: Option<String>,
        /// The Markdown body inline (use `-` to read stdin).
        #[arg(long, value_name = "MARKDOWN")]
        body: Option<String>,
        /// The Markdown body from this file (`-` reads stdin).
        #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
        body_file: Option<PathBuf>,
    },
    /// List one anchor's notes (newest first) with its bookmarks.
    List {
        /// The session anchor.
        #[arg(long, value_name = "SESSION")]
        session: Option<String>,
        /// The workspace anchor.
        #[arg(long, value_name = "REPO")]
        repo: Option<String>,
        /// The page size (default 50, max 200).
        #[arg(long, value_name = "N")]
        limit: Option<usize>,
    },
    /// Show one note's full Markdown body.
    Show {
        /// The note id.
        #[arg(value_name = "ID")]
        id: String,
    },
    /// Search the note bodies (A1; the query is data — never a wildcard).
    Search {
        /// The query text.
        #[arg(value_name = "QUERY")]
        query: Vec<String>,
        /// The maximum hits (default 50, max 200).
        #[arg(long, value_name = "N")]
        limit: Option<usize>,
    },
    /// Delete one note.
    Delete {
        /// The note id.
        #[arg(value_name = "ID")]
        id: String,
    },
    /// Record one bookmark (a metadata-only address: a conversation URL
    /// or a turn marker).
    Bookmark {
        /// The bookmark subcommand.
        #[command(subcommand)]
        command: BookmarkCommand,
    },
    /// Export one session's notes and bookmarks as Markdown (T2 "export
    /// with the session").
    Export {
        /// The session whose annotations export.
        #[arg(long, value_name = "SESSION")]
        session: String,
        /// The destination directory (default: the Downloads directory).
        #[arg(long, value_name = "DIR", value_hint = clap::ValueHint::AnyPath)]
        out: Option<PathBuf>,
    },
}

/// The bookmark verbs (T1: the metadata-only address book).
#[derive(Debug, Subcommand)]
pub enum BookmarkCommand {
    /// Record one bookmark; the `(session, kind, target)` triple is the
    /// identity, so re-recording updates the label in place.
    Put {
        /// The session the bookmark belongs to.
        #[arg(long, value_name = "SESSION")]
        session: String,
        /// The kind: `conversation_url` or `turn_marker`.
        #[arg(long, value_name = "KIND")]
        kind: String,
        /// The addressed conversation URL or turn id.
        #[arg(long, value_name = "TARGET")]
        target: String,
        /// The optional user label.
        #[arg(long, value_name = "LABEL")]
        label: Option<String>,
    },
    /// List one session's bookmarks.
    List {
        /// The session.
        #[arg(long, value_name = "SESSION")]
        session: String,
        /// The page size (default 50, max 200).
        #[arg(long, value_name = "N")]
        limit: Option<usize>,
    },
    /// Delete one bookmark.
    Delete {
        /// The bookmark id.
        #[arg(value_name = "ID")]
        id: String,
    },
}

/// The shipped entry point: opens the default run-dir store (INV-01:
/// blocking work stays outside the daemon's runtime — the CLI is its own
/// process).
///
/// # Errors
///
/// [`anyhow::Error`] for usage problems and any storage failure.
pub fn run_notes_command(args: &[String]) -> Result<()> {
    let parsed: Vec<String> = std::iter::once("notes".to_string())
        .chain(args.iter().cloned())
        .collect();
    let args = NotesArgs::try_parse_from(&parsed)
        .map_err(|err| anyhow::anyhow!("{}", err.render().ansi()))?;
    let (db, _notice) = SqliteStore::open(&default_db_path())?;
    let service = NoteService::new(Arc::new(Mutex::new(Box::new(db))));
    run_notes(&args, &service)
}

/// The injectable handler (tests run it against a temp-rooted store).
///
/// # Errors
///
/// [`anyhow::Error`] for usage problems and any storage failure.
pub fn run_notes(args: &NotesArgs, service: &NoteService) -> Result<()> {
    match &args.command {
        NotesCommand::Put {
            id,
            session,
            repo,
            body,
            body_file,
        } => {
            let markdown = read_body(body.as_deref(), body_file.as_deref())?;
            if session.is_none() && repo.is_none() {
                return Err(anyhow::anyhow!(
                    "a note needs exactly one anchor — pass --session or --repo"
                ));
            }
            let saved = service.save(&SaveNoteRequest {
                id: id.clone(),
                session_id: session.clone(),
                repo: repo.clone(),
                body: markdown,
                now_ms: braid_store::notes::now_ms(),
            })?;
            if args.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&saved).unwrap_or_else(|_| "{}".to_string())
                );
            } else {
                let action = if saved.created { "saved" } else { "updated" };
                let links = render_links(&saved.note);
                let shown = if links.is_empty() {
                    String::new()
                } else {
                    format!(": {}", links.join(", "))
                };
                println!(
                    "{} {action} ({} anchor, {} link(s){shown})",
                    saved.note.id,
                    saved
                        .note
                        .session_id
                        .as_deref()
                        .map(|s| format!("session {s}"))
                        .or(saved.note.repo.as_deref().map(|r| format!("repo {r}")))
                        .unwrap_or_default(),
                    saved.note.links.len(),
                );
            }
        }
        NotesCommand::List {
            session,
            repo,
            limit,
        } => {
            let limit = page_limit(*limit)?;
            let notes = service.list(session.as_deref(), repo.as_deref(), limit)?;
            let bookmarks = session
                .as_deref()
                .map(|anchor| service.list_bookmarks(anchor, limit))
                .transpose()?
                .unwrap_or_default();
            if args.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "notes": notes,
                        "bookmarks": bookmarks,
                    }))
                    .unwrap_or_else(|_| "{}".to_string())
                );
            } else {
                if notes.is_empty() && bookmarks.is_empty() {
                    println!("no notes yet — `braid notes put --session <id>` starts one");
                    return Ok(());
                }
                for note in &notes {
                    print_note_row(note);
                }
                for bookmark in &bookmarks {
                    print_bookmark_row(bookmark);
                }
            }
        }
        NotesCommand::Show { id } => {
            let Some(note) = service.get(id)? else {
                return Err(anyhow::anyhow!("no note {id}"));
            };
            if args.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&note).unwrap_or_else(|_| "{}".to_string())
                );
            } else {
                println!("{}", note.body);
            }
        }
        NotesCommand::Search { query, limit } => {
            let query = query.join(" ");
            let hits = service.search(&query, page_limit(*limit)?)?;
            if args.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&hits).unwrap_or_else(|_| "[]".to_string())
                );
            } else if hits.is_empty() {
                println!("no notes match {query:?}");
            } else {
                for note in &hits {
                    print_note_row(note);
                }
            }
        }
        NotesCommand::Delete { id } => {
            let removed = service.delete_note(id)?;
            println!(
                "{}",
                if removed {
                    "note removed"
                } else {
                    "no such note"
                }
            );
        }
        NotesCommand::Bookmark { command } => match command {
            BookmarkCommand::Put {
                session,
                kind,
                target,
                label,
            } => {
                let saved = service.bookmark(&BookmarkRequest {
                    session_id: session.clone(),
                    kind: kind.clone(),
                    target: target.clone(),
                    label: label.clone(),
                    now_ms: braid_store::notes::now_ms(),
                })?;
                if args.json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&saved).unwrap_or_else(|_| "{}".to_string())
                    );
                } else {
                    let action = if saved.created { "recorded" } else { "updated" };
                    println!(
                        "{} {action} ({} → {})",
                        saved.bookmark.id,
                        saved.bookmark.kind.as_str(),
                        saved.bookmark.target,
                    );
                }
            }
            BookmarkCommand::List { session, limit } => {
                let bookmarks = service.list_bookmarks(session, page_limit(*limit)?)?;
                if args.json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&bookmarks)
                            .unwrap_or_else(|_| "[]".to_string())
                    );
                } else if bookmarks.is_empty() {
                    println!("no bookmarks yet — `braid notes bookmark put` records one");
                } else {
                    for bookmark in &bookmarks {
                        print_bookmark_row(bookmark);
                    }
                }
            }
            BookmarkCommand::Delete { id } => {
                let removed = service.delete_bookmark(id)?;
                println!(
                    "{}",
                    if removed {
                        "bookmark removed"
                    } else {
                        "no such bookmark"
                    }
                );
            }
        },
        NotesCommand::Export { session, out } => {
            let dest = out.clone().unwrap_or_else(default_export_dir);
            let path = service.export_session(session, &dest)?;
            println!("{}", path.display());
        }
    }
    Ok(())
}

/// The page-size guard (INV-13): the CLI refuses past the budget rather
/// than silently clamping.
fn page_limit(limit: Option<usize>) -> Result<usize> {
    match limit {
        Some(value) if value > MAX_NOTE_LIST_LIMIT => Err(anyhow::anyhow!(
            "the limit exceeds the page budget (max {MAX_NOTE_LIST_LIMIT})"
        )),
        Some(value) => Ok(value),
        None => Ok(DEFAULT_NOTE_LIST_LIMIT),
    }
}

/// Reads the note body from `--body`, `--body-file` or stdin (`-`).
fn read_body(body: Option<&str>, body_file: Option<&std::path::Path>) -> Result<String> {
    if let Some(markdown) = body {
        if markdown == "-" {
            return read_stdin();
        }
        return Ok(markdown.to_string());
    }
    if let Some(path) = body_file {
        if path == std::path::Path::new("-") {
            return read_stdin();
        }
        return std::fs::read_to_string(path)
            .with_context(|| format!("reading {}", path.display()));
    }
    Err(anyhow::anyhow!(
        "pass --body MARKDOWN or --body-file PATH (use `-` for stdin)"
    ))
}

/// Reads the whole of stdin (the `-` body form).
fn read_stdin() -> Result<String> {
    let mut markdown = String::new();
    std::io::stdin()
        .read_to_string(&mut markdown)
        .context("reading the note body from stdin")?;
    Ok(markdown)
}

/// The export destination default (T2/T3: the daemon-side Downloads
/// directory — the same rule the wire method enforces).
fn default_export_dir() -> PathBuf {
    dirs::download_dir().unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
}

/// The derived T2 links in the human row order (commit sha, then PR) —
/// shared by the put acknowledgement and the list rows so both surfaces
/// show the same derivation.
fn render_links(note: &SessionNote) -> Vec<String> {
    let mut links: Vec<String> = Vec::new();
    for link in &note.links {
        match link.kind {
            braid_model::notes::NoteLinkKind::Commit => {
                links.push(format!(
                    "commit {}",
                    link.sha.as_deref().unwrap_or_default()
                ));
            }
            braid_model::notes::NoteLinkKind::PullRequest => {
                links.push(format!(
                    "pr {}#{}",
                    link.repo.as_deref().unwrap_or_default(),
                    link.number.unwrap_or(0)
                ));
            }
        }
    }
    links
}

/// The human note row: id, anchor, stamps and the derived link metadata.
fn print_note_row(note: &SessionNote) {
    let anchor = note
        .session_id
        .as_deref()
        .map(|s| format!("session {s}"))
        .or(note.repo.as_deref().map(|r| format!("repo {r}")))
        .unwrap_or_else(|| "unanchored".to_string());
    let links = render_links(note);
    let title = note.body.lines().next().unwrap_or_default();
    println!(
        "{}  {anchor}  {}  {} link(s)  {}",
        note.id,
        note.updated_ms,
        links.join(", "),
        title
    );
}

/// The human bookmark row (T1: the metadata-only address).
fn print_bookmark_row(bookmark: &SessionBookmark) {
    let label = bookmark.label.as_deref().unwrap_or("");
    println!(
        "{}  session {}  {}  {}  {label}",
        bookmark.id,
        bookmark.session_id,
        bookmark.kind.as_str(),
        bookmark.target
    );
}

#[cfg(test)]
mod tests {
    use super::NotesArgs;
    use clap::CommandFactory;

    /// The verb surface parses (the M19 completions contract — clap
    /// derives stay completion-safe). The parse goes through the real
    /// `Command` seam and asserts on the verb's own matches (the anchors
    /// live on the subcommands, not the top level).
    #[test]
    fn the_notes_verbs_parse() {
        let args = NotesArgs::command()
            .try_get_matches_from(["notes", "list", "--session", "s1"])
            .expect("list parses");
        let list = args.subcommand_matches("list").expect("list subcommand");
        assert!(list.contains_id("session"));
        let put = NotesArgs::command()
            .try_get_matches_from(["notes", "put", "--session", "s1", "--body", "# hello"])
            .expect("put parses");
        let put_matches = put.subcommand_matches("put").expect("put subcommand");
        assert!(put_matches.contains_id("body"));
    }
}
