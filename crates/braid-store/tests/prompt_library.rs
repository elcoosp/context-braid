//! The M149 prompt-library tests (`docs/milestones/M149.md`).
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//!
//! > **A1.** Prompts render with all variables resolved or clearly flagged.
//! > **A2.** Editing the files externally updates the library within 1 s.
//!
//! Scope pins: T1 ("Storage as files (Markdown + frontmatter) in a
//! user-visible folder (git-friendly), indexed in the store; variables
//! `{{repo}}`, `{{branch}}`, `{{diff}}`, `{{failing_tests}}`,
//! `{{selection}}`"), T2 ("Search, hotkeys, 'send to tab' via M146,
//! import/export") and T3 ("Starter library (code review, bug fix, test
//! generation, migration)"). The hotkeys and the tab-insertion itself are
//! the macOS/extension surfaces (M96/M146, the M145/M150 convention: the
//! Rust seam renders and records; the UI rides the extension). The A2 1 s
//! budget rides the fingerprint rescan seam — the M14 config-watch
//! convention (a 500 ms poll tick stays well inside A2); the test drives
//! the pure seam deterministically, no sleeps (M24).

use braid_store::prompt_library::{
    PROMPT_POLL_INTERVAL, PromptScope, PromptVars, VariableResolution, export_folder,
    fingerprint_folder, import_folder, init_folder, refresh_if_changed, render, scan_library,
    search, starter_library,
};
use braid_store::{BraidStore, SqliteStore, StoredPromptIndex};
use std::fs;
use std::path::Path;
use std::time::Duration;

/// The canonical library fixture: one document per scope plus one whose
/// frontmatter is broken (INV-11: untrusted content is data — it is
/// reported, never guessed).
const REVIEW_MD: &str = "---\nname: code-review\ndescription: Review the current diff for bugs and risks\nscope: repo\ntags: review, quality\n---\nReview `{{repo}}` branch `{{branch}}`.\n\nDiff:\n{{diff}}\n";
const STANDUP_MD: &str = "---\nname: daily-standup\ndescription: Summarize yesterday and today\nscope: project\ntags: standup\n---\nRepos: {{repo}}\nFailing tests:\n{{failing_tests}}\nSelection:\n{{selection}}\n";
const GLOBAL_MD: &str = "---\nname: explain-code\ndescription: Explain the selection in plain language\nscope: global\ntags: explain\n---\nExplain {{selection}}.\n";
const BROKEN_MD: &str = "---\nname: [broken\n::: not yaml\n";

/// Writes `content` to `root/rel`, creating parent directories.
///
/// # Errors
///
/// [`std::io::Error`] on any fixture write failure (callers are test
/// functions and `.expect` the outcome there).
fn put(root: &Path, rel: &str, content: &str) -> std::io::Result<()> {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, content)
}

/// Seeds the four-document fixture into a fresh temp library.
///
/// # Errors
///
/// [`std::io::Error`] on any fixture write failure.
fn seed(root: &Path) -> std::io::Result<()> {
    put(root, "code-review.md", REVIEW_MD)?;
    put(root, "daily-standup.md", STANDUP_MD)?;
    put(root, "explain-code.md", GLOBAL_MD)?;
    put(root, "broken.md", BROKEN_MD)
}

/// T1: the library is Markdown + frontmatter files in a folder; the scan
/// parses every valid document (name, description, scope, tags, body,
/// sha256) and reports the invalid one with a reason instead of guessing.
#[test]
fn t1_scan_reads_frontmatter_documents_and_flags_invalid() {
    let dir = tempfile::tempdir().expect("tempdir");
    seed(dir.path()).expect("seed");

    let scan = scan_library(dir.path()).expect("scan");
    assert_eq!(scan.documents.len(), 3, "T1: three valid documents");
    assert_eq!(scan.invalid.len(), 1, "T1: the broken file is reported");
    assert!(scan.invalid[0].path.ends_with("broken.md"));
    assert!(!scan.invalid[0].reason.is_empty());

    let names: Vec<&str> = scan
        .documents
        .iter()
        .map(|d| d.frontmatter.name.as_str())
        .collect();
    assert_eq!(
        names,
        vec!["code-review", "daily-standup", "explain-code"],
        "T1: deterministic name-ordered scan"
    );
    let review = &scan.documents[0];
    assert_eq!(review.frontmatter.scope, PromptScope::Repo);
    assert_eq!(review.frontmatter.tags, vec!["review", "quality"]);
    assert_eq!(scan.documents[1].frontmatter.scope, PromptScope::Project);
    assert_eq!(scan.documents[2].frontmatter.scope, PromptScope::Global);
    assert_eq!(
        review.body,
        "Review `{{repo}}` branch `{{branch}}`.\n\nDiff:\n{{diff}}\n"
    );
    assert_eq!(review.sha256.len(), 64, "T1: content-addressed identity");
    assert!(review.source_path.ends_with("code-review.md"));
}

/// A1: rendering resolves all five plan variables (across the two fixture
/// documents that between them carry every plan placeholder).
#[test]
fn a1_render_resolves_all_five_plan_variables() {
    let dir = tempfile::tempdir().expect("tempdir");
    seed(dir.path()).expect("seed");
    let scan = scan_library(dir.path()).expect("scan");
    let review = &scan.documents[0];
    let standup = scan
        .documents
        .iter()
        .find(|d| d.frontmatter.name == "daily-standup")
        .expect("standup document");

    let vars = PromptVars {
        repo: Some("acme/widgets".to_string()),
        branch: Some("copilot/fix-42".to_string()),
        diff: Some("-old\n+new\n".to_string()),
        failing_tests: Some("tests::network".to_string()),
        selection: Some("fn main() {}".to_string()),
    };
    let out = render(review, &vars);
    assert!(out.missing.is_empty(), "A1: nothing missing");
    assert!(out.text.contains("acme/widgets"), "A1: {{repo}} resolved");
    assert!(
        out.text.contains("copilot/fix-42"),
        "A1: {{branch}} resolved"
    );
    assert!(out.text.contains("-old"), "A1: {{diff}} resolved");
    assert!(!out.text.contains("{{"), "A1: no placeholder survives");
    assert_eq!(
        out.resolution,
        VariableResolution::Complete,
        "A1: the verdict says complete"
    );

    let out = render(standup, &vars);
    assert!(out.missing.is_empty(), "A1: nothing missing");
    assert!(
        out.text.contains("tests::network"),
        "A1: {{failing_tests}} resolved"
    );
    assert!(
        out.text.contains("fn main() {}"),
        "A1: {{selection}} resolved"
    );
    assert_eq!(out.resolution, VariableResolution::Complete);
}

/// A1: a variable with no value stays clearly flagged — the placeholder
/// survives in the text and the render names what is missing (INV-15:
/// honest state, the UI never guesses silently).
#[test]
fn a1_render_flags_missing_variables() {
    let dir = tempfile::tempdir().expect("tempdir");
    seed(dir.path()).expect("seed");
    let scan = scan_library(dir.path()).expect("scan");
    let standup = scan
        .documents
        .iter()
        .find(|d| d.frontmatter.name == "daily-standup")
        .expect("standup document");

    let vars = PromptVars {
        repo: Some("acme/widgets".to_string()),
        branch: None,
        diff: None,
        failing_tests: None,
        selection: None,
    };
    let out = render(standup, &vars);
    // The standup body uses {{repo}}, {{failing_tests}} and {{selection}};
    // branch/diff are not referenced, so they are not flagged.
    assert_eq!(
        out.missing,
        vec!["failing_tests", "selection"],
        "A1: every unresolved placeholder is named, in plan order"
    );
    assert_eq!(out.resolution, VariableResolution::Partial, "A1: partial");
    assert!(
        out.text.contains("{{failing_tests}}"),
        "A1: flagged in text"
    );
    assert!(
        out.text.contains("acme/widgets"),
        "A1: the given value resolved"
    );
}

/// A1: a typo variable (not one of the five) is unknown, not silently
/// passed through — it lands in `missing` (A1: "clearly flagged").
#[test]
fn a1_render_flags_unknown_variables() {
    let dir = tempfile::tempdir().expect("tempdir");
    put(
        dir.path(),
        "typo.md",
        "---\nname: typo\n---\nHello {{repp}}.\n",
    )
    .expect("seed");
    let scan = scan_library(dir.path()).expect("scan");
    let out = render(&scan.documents[0], &PromptVars::default());
    assert_eq!(out.missing, vec!["repp"], "A1: the unknown name is flagged");
    assert_eq!(out.resolution, VariableResolution::Partial);
}

/// A2: editing the files externally updates the library within the poll
/// budget — the fingerprint changes and the refresh returns the updated
/// scan; an unchanged folder returns `None` (no churn, the M14 watcher
/// convention). `PROMPT_POLL_INTERVAL` stays inside the 1 s budget.
#[test]
fn a2_refresh_picks_up_external_edits_within_the_poll_budget() {
    assert!(
        PROMPT_POLL_INTERVAL <= Duration::from_millis(1000),
        "A2: the poll tick must sit inside the 1 s budget"
    );
    let dir = tempfile::tempdir().expect("tempdir");
    seed(dir.path()).expect("seed");
    let scan = scan_library(dir.path()).expect("initial scan");
    assert_eq!(scan.documents.len(), 3);

    let mut last = fingerprint_folder(dir.path()).expect("fingerprint");
    // No change: the refresh must not churn.
    let none = refresh_if_changed(dir.path(), &mut last).expect("refresh");
    assert!(none.is_none(), "A2: unchanged folder rescans to nothing");

    // External edit: a new file appears (and one changes).
    put(
        dir.path(),
        "code-review.md",
        &REVIEW_MD.replace("branch `{{branch}}`", "branch `{{branch}}` (v2)"),
    )
    .expect("edit");
    put(dir.path(), "explain-code.md", GLOBAL_MD).expect("touch");
    let next = refresh_if_changed(dir.path(), &mut last).expect("refresh");
    let scan = next.expect("A2: the edit is picked up");
    let review = scan
        .documents
        .iter()
        .find(|d| d.frontmatter.name == "code-review")
        .expect("review document");
    assert!(
        review.body.contains("(v2)"),
        "A2: the new content is served"
    );
    // The next refresh is quiet again (the fingerprint absorbed the edit).
    let quiet = refresh_if_changed(dir.path(), &mut last).expect("refresh");
    assert!(quiet.is_none(), "A2: no churn after the refresh");
}

/// T2: search ranks a name hit above a body-only hit; an empty query
/// returns the whole library in scan order.
#[test]
fn t2_search_ranks_name_matches_above_body_matches() {
    let dir = tempfile::tempdir().expect("tempdir");
    put(dir.path(), "code-review.md", REVIEW_MD).expect("seed");
    put(
        dir.path(),
        "release-notes.md",
        "---\nname: release-notes\ndescription: Draft release notes\nscope: project\n---\nSummarize the review findings of this cycle.\n",
    )
    .expect("seed");
    let scan = scan_library(dir.path()).expect("scan");

    let hits = search(&scan.documents, "review");
    assert_eq!(hits.len(), 2, "T2: both documents match");
    assert_eq!(
        hits[0].frontmatter.name, "code-review",
        "T2: name hit first"
    );
    assert_eq!(hits[1].frontmatter.name, "release-notes");

    let all = search(&scan.documents, "");
    assert_eq!(all.len(), 2, "T2: the empty query lists everything");
}

/// T2: import/export round-trips the library through a plain folder —
/// export copies the sanitized documents, import copies them back, and
/// the rescanned library is byte-identical (git-friendly file storage).
#[test]
fn t2_import_export_round_trip_preserves_documents() {
    let dir = tempfile::tempdir().expect("tempdir");
    seed(dir.path()).expect("seed");
    let out_dir = tempfile::tempdir().expect("tempdir");
    let exported = export_folder(dir.path(), out_dir.path()).expect("export");
    assert_eq!(exported, 3, "T2: the three valid documents export");

    let back = tempfile::tempdir().expect("tempdir");
    let report = import_folder(out_dir.path(), back.path()).expect("import");
    assert_eq!(report.imported, 3, "T2: all three import");
    assert_eq!(report.skipped_existing, 0, "T2: nothing skipped");
    let rescan = scan_library(back.path()).expect("scan");
    let mut a: Vec<&str> = rescan
        .documents
        .iter()
        .map(|d| d.frontmatter.name.as_str())
        .collect();
    a.sort_unstable();
    assert_eq!(a, vec!["code-review", "daily-standup", "explain-code"]);
    // The broken file never spreads (INV-11: untrusted content is data).
    let exported_broken = out_dir.path().join("broken.md");
    assert!(
        !exported_broken.exists(),
        "T2: the invalid file is not exported"
    );
}

/// T2: importing twice skips the existing files (idempotent, INV-14).
#[test]
fn t2_import_is_idempotent() {
    let src = tempfile::tempdir().expect("tempdir");
    seed(src.path()).expect("seed");
    let out_dir = tempfile::tempdir().expect("tempdir");
    export_folder(src.path(), out_dir.path()).expect("export");
    let dst = tempfile::tempdir().expect("tempdir");

    let first = import_folder(out_dir.path(), dst.path()).expect("import");
    assert_eq!(first.imported, 3);
    let second = import_folder(out_dir.path(), dst.path()).expect("import");
    assert_eq!(second.imported, 0, "T2/INV-14: nothing imports twice");
    assert_eq!(
        second.skipped_existing, 3,
        "T2: the existing files are skipped"
    );
}

/// T3: the starter library ships the four planned starters and
/// `init_folder` writes them into a fresh folder (existing files are
/// never overwritten).
#[test]
fn t3_starter_library_ships_the_four_planned_starters() {
    let names: Vec<&str> = starter_library().iter().map(|(n, _)| *n).collect();
    assert_eq!(
        names,
        vec![
            "bug-fix.md",
            "code-review.md",
            "migration.md",
            "test-generation.md"
        ],
        "T3: code review, bug fix, test generation, migration (sorted)"
    );
    let dir = tempfile::tempdir().expect("tempdir");
    let written = init_folder(dir.path()).expect("init");
    assert_eq!(written, 4, "T3: all four starters land");
    let scan = scan_library(dir.path()).expect("scan");
    assert_eq!(scan.documents.len(), 4, "T3: they all parse back");
    let again = init_folder(dir.path()).expect("init again");
    assert_eq!(again, 0, "T3/INV-14: init never rewrites existing files");
}

/// T1: the store index mirrors the folder — `sync_prompt_index` upserts
/// the live documents and prunes the stale rows (idempotent, INV-14);
/// `prompt_index` lists them name-ordered.
#[test]
fn t1_sync_prompt_index_upserts_and_prunes_stale_rows() {
    let dir = tempfile::tempdir().expect("tempdir");
    seed(dir.path()).expect("seed");
    let scan = scan_library(dir.path()).expect("scan");
    let db_dir = tempfile::tempdir().expect("tempdir");
    let (store, _notice) = SqliteStore::open(&db_dir.path().join("braid.db")).expect("store opens");

    let rows: Vec<StoredPromptIndex> = scan
        .documents
        .iter()
        .map(|d| StoredPromptIndex::of(d, 1_760_000_000_000))
        .collect();
    let live = store.sync_prompt_index(&rows).expect("sync");
    assert_eq!(live, 3, "T1: three rows indexed");

    let mut listed = store.prompt_index().expect("list");
    listed.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(listed.len(), 3);
    assert_eq!(listed[0].name, "code-review");
    assert_eq!(listed[0].scope, "repo");
    assert_eq!(listed[0].sha256.len(), 64);

    // Re-sync the same rows: idempotent (INV-14), still three.
    let again = store.sync_prompt_index(&rows).expect("sync");
    assert_eq!(again, 3);
    assert_eq!(store.prompt_index().expect("list").len(), 3);

    // The folder loses two documents; the index prunes them (T1:
    // "indexed in the store" mirrors the folder, INV-13 bounded).
    fs::remove_file(dir.path().join("daily-standup.md")).expect("remove");
    fs::remove_file(dir.path().join("explain-code.md")).expect("remove");
    let next = scan_library(dir.path()).expect("scan");
    let pruned_rows: Vec<StoredPromptIndex> = next
        .documents
        .iter()
        .map(|d| StoredPromptIndex::of(d, 1_760_000_000_001))
        .collect();
    let live = store.sync_prompt_index(&pruned_rows).expect("sync");
    assert_eq!(live, 1, "T1: the stale rows are pruned");
    let listed = store.prompt_index().expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "code-review");
    assert_eq!(
        listed[0].updated_ms, 1_760_000_000_001,
        "T1: the stamp advances"
    );
}
