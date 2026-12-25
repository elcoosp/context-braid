//! M152 acceptance suite — the `braid notes` CLI seam, driven through the
//! **real binary** (`docs/milestones/M152.md`). The milestone's scope
//! lines, quoted verbatim:
//!
//! > **T1.** Markdown notes per session/workspace; bookmarks linking to
//! > conversation URLs and turn markers (metadata only); search.
//! > **T2.** Auto-link to commits and PRs; export with the session.
//!
//! The seam is the actual `braid` executable: `argv` → clap parse → the
//! notes handler → the private run-dir SQLite store (over the
//! `CONTEXT_BRAID_RUN_DIR` test root) → the exit code and the rendered
//! output. The real I/O edge (a durable database file) is what A1's
//! restart durability rides.

use anyhow::{Context, Result};
use std::process::Command;

/// Runs the real `braid notes …` subcommand against a per-test run dir.
fn run_notes(root: &std::path::Path, args: &[&str]) -> Result<(i32, String, String)> {
    let bin = env!("CARGO_BIN_EXE_braid");
    let out = Command::new(bin)
        .args(args)
        .env("CONTEXT_BRAID_RUN_DIR", root)
        .output()
        .context("spawn braid notes")?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

/// T1/T2: a note saved through the binary lists through it too — with the
/// derived commit/PR link metadata — and a second run (a fresh process,
/// the restart edge) still sees it.
#[test]
fn notes_round_trip_through_the_real_binary() -> Result<()> {
    let root = tempfile::tempdir()?;
    let run_dir = root.path().join("run");
    std::fs::create_dir_all(&run_dir)?;
    let run = run_dir.to_string_lossy().into_owned();
    let (code, stdout, stderr) = run_notes(
        &run,
        &[
            "notes",
            "put",
            "--session",
            "sess-cli",
            "--body",
            "landed in abc1234, review https://github.com/o/r/pull/5",
        ],
    )?;
    assert_eq!(code, 0, "put succeeds: {stderr}");
    let id = stdout
        .split_whitespace()
        .next()
        .expect("the composed id prints")
        .to_string();
    assert!(id.starts_with("note-"), "the id prints: {stdout}");
    assert!(
        stdout.contains("commit abc1234"),
        "T2: the link derives: {stdout}"
    );
    assert!(
        stdout.contains("pr o/r#5"),
        "T2: the PR link derives: {stdout}"
    );

    // The search verb answers through the same binary.
    let (code, stdout, stderr) = run_notes(&run, &["notes", "search", "abc1234"])?;
    assert_eq!(code, 0, "search succeeds: {stderr}");
    assert!(
        stdout.contains("abc1234"),
        "A1: the note is searchable: {stdout}"
    );

    // The list verb answers, and the bookmark subcommand records.
    let (code, stdout, stderr) = run_notes(&run, &["notes", "list", "--session", "sess-cli"])?;
    assert_eq!(code, 0, "list succeeds: {stderr}");
    assert!(stdout.contains(&id), "the saved note lists: {stdout}");
    let (code, stdout, stderr) = run_notes(
        &run,
        &[
            "notes",
            "bookmark",
            "put",
            "--session",
            "sess-cli",
            "--kind",
            "conversation_url",
            "--target",
            "https://chat.example/conv/3",
            "--label",
            "thread",
        ],
    )?;
    assert_eq!(code, 0, "bookmark succeeds: {stderr}");
    assert!(
        stdout.contains("recorded"),
        "the bookmark records: {stdout}"
    );
    assert!(stdout.contains("bm-"), "the bookmark id prints: {stdout}");

    // T2: the export writes the session file into the named directory.
    let out_dir = root.path().join("export");
    std::fs::create_dir_all(&out_dir)?;
    let (code, stdout, stderr) = run_notes(
        &run,
        &[
            "notes",
            "export",
            "--session",
            "sess-cli",
            "--out",
            out_dir.to_string_lossy().as_ref(),
        ],
    )?;
    assert_eq!(code, 0, "export succeeds: {stderr}");
    let exported = std::fs::read_to_string(out_dir.join("session-notes-sess-cli.md"))?;
    assert!(
        exported.contains("abc1234"),
        "T2: the note exports: {stdout}"
    );
    assert!(
        exported.contains("https://chat.example/conv/3"),
        "T2: the bookmark exports"
    );

    // The anchor rule is refused through the real argv (T1).
    let (code, _stdout, _stderr) = run_notes(&run, &["notes", "list"])?;
    assert_ne!(code, 0, "T1: an anchorless list is refused");
    Ok(())
}
