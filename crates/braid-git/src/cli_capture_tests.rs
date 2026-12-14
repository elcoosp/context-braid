//! Unit tests for the [`crate::cli_capture`] pure helpers (the git-plumbing
//! integration suite lives in `tests/cli_capture.rs`): the porcelain `-z`
//! splitter and the truncation boundary.

use super::{CliTurnSnapshot, CommitRef, split_status, truncate_boundary};

/// Tracked modifications count once; untracked entries land on the list.
#[test]
fn split_status_counts_tracked_and_untracked() {
    let payload = b" M a.txt\0?? new.rs\0 M b.txt\0";
    let (changed, untracked) = split_status(payload);
    assert_eq!(changed, 2);
    assert_eq!(untracked, vec!["new.rs".to_string()]);
}

/// A rename entry counts once: its NUL-separated original-path field is
/// not a second change (the `-z` porcelain contract).
#[test]
fn split_status_skips_the_rename_source_field() {
    let payload = b"R  new.rs\0old.rs\0 M a.txt\0";
    let (changed, untracked) = split_status(payload);
    assert_eq!(changed, 2, "the rename and the modification, nothing more");
    assert!(untracked.is_empty());
}

/// A rename that is staged but reverted in the worktree still skips the
/// source field (the letters decide, not the positions).
#[test]
fn split_status_skips_the_source_field_for_staged_renames() {
    let payload = b"RM new.rs\0old.rs\0";
    let (changed, untracked) = split_status(payload);
    assert_eq!(changed, 1);
    assert!(untracked.is_empty());
}

/// Empty payloads produce an empty split (a clean tree).
#[test]
fn split_status_is_empty_on_empty_payload() {
    assert_eq!(split_status(b""), (0, Vec::new()));
}

/// The truncation boundary cuts on a line edge at or below the cap.
#[test]
fn truncate_boundary_cuts_on_a_line_edge() {
    let patch = b"line one\nline two\nline three\n".as_slice();
    assert_eq!(truncate_boundary(patch, 9), 9, "exactly `line one\\n`");
    assert_eq!(
        truncate_boundary(patch, 10),
        9,
        "never mid-line when a boundary exists"
    );
    assert_eq!(truncate_boundary(patch, 4), 1, "at least one byte survives");
    assert_eq!(
        truncate_boundary(patch, patch.len()),
        patch.len(),
        "within the cap: untouched"
    );
}

/// An empty snapshot carries nothing reviewable.
#[test]
fn empty_snapshot_is_empty() {
    let snapshot = CliTurnSnapshot {
        repo: std::path::PathBuf::from("/tmp/repo"),
        base_sha: "a".repeat(40),
        head_sha: "a".repeat(40),
        patch: Vec::new(),
        patch_truncated: false,
        files_changed: 0,
        untracked_files: 0,
        commits: Vec::new(),
    };
    assert!(snapshot.is_empty());
    let with_patch = CliTurnSnapshot {
        patch: b"diff".to_vec(),
        ..snapshot.clone()
    };
    assert!(!with_patch.is_empty());
}

/// The commit reference round-trips through serde (it rides the ledger
/// detail payload as JSON).
#[test]
fn commit_ref_serializes() {
    let commit = CommitRef {
        sha: "abc123".to_string(),
        subject: "feat: turn".to_string(),
    };
    let json = serde_json::to_string(&commit).expect("serializes");
    assert!(json.contains("\"sha\":\"abc123\""));
}
