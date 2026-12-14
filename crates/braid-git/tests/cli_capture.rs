//! M153 T1/T3 (`docs/milestones/M153.md`) — the git plumbing that turns a
//! CLI agent session's working-tree state into a reviewable artifact.
//!
//! Plan contract pinned here (the plan's acceptance criteria, quoted for
//! plan-fidelity):
//! > **T1.** "Watch worktrees of CLI sessions; snapshot changes at turn
//! > boundaries as artifacts (diff against session base); offer
//! > review/apply/undo."
//! > **T3.** "Respect large/binary limits; avoid storing file contents
//! > beyond patches."
//! > **A1.** "A CLI agent session yields reviewable artifacts per turn
//! > without altering the working tree."
//!
//! Every command `capture_turn` runs is read-only (`diff`, `status`,
//! `rev-parse`, `rev-list`, `diff --no-index`), so the user's working tree
//! and index are byte-identical before and after a capture (A1, pinned by
//! [`capture_leaves_the_working_tree_and_index_untouched`]).

#![forbid(unsafe_code)]

use braid_git::cli_capture::{CaptureCaps, capture_turn};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Runs one `git` subcommand in `dir`; `true` on success.
fn git(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false)
}

/// `git rev-parse HEAD` of `dir` (the fixture pattern of the M68 harness).
fn head(dir: &Path) -> String {
    let out = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(dir)
        .output();
    String::from_utf8_lossy(&out.expect("rev-parse runs").stdout)
        .trim()
        .to_string()
}

/// `git status --porcelain=v1 -z` output, NUL-split, for the A1 assertion.
fn porcelain(dir: &Path) -> Vec<String> {
    let out = Command::new("git")
        .args(["status", "--porcelain=v1", "-z"])
        .current_dir(dir)
        .output()
        .expect("status runs");
    String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .filter(|entry| !entry.is_empty())
        .map(str::to_string)
        .collect()
}

/// A seeded one-commit repository (the real-git-CLI fixture convention).
fn seeded_repo() -> (tempfile::TempDir, PathBuf, String) {
    let root = tempfile::TempDir::new().expect("tempdir");
    let repo = root.path().join("repo");
    std::fs::create_dir_all(&repo).expect("mkdir");
    assert!(git(&repo, &["init", "-b", "main"]));
    assert!(git(&repo, &["config", "user.email", "ci@contextbraid.dev"]));
    assert!(git(&repo, &["config", "user.name", "CI"]));
    std::fs::write(repo.join("a.txt"), "seed line\n").expect("write");
    assert!(git(&repo, &["add", "."]));
    assert!(git(&repo, &["commit", "-m", "feat: seed"]));
    let base = head(&repo);
    (root, repo, base)
}

/// A clean tree has nothing to snapshot (T1: a turn boundary without
/// changes produces no artifact — honest, not a synthetic empty patch).
#[test]
fn clean_tree_captures_nothing() {
    let (_root, repo, base) = seeded_repo();
    let snapshot = capture_turn(&repo, &base, &CaptureCaps::default()).expect("capture runs");
    assert!(
        snapshot.is_none(),
        "a clean tree must not produce a snapshot"
    );
}

/// Tracked modifications, untracked additions and a binary file all land
/// in one patch (T1/T3: binary rides `git diff --binary`, untracked files
/// are appended as new-file diffs without touching the index).
#[test]
fn captures_tracked_untracked_and_binary_changes() {
    let (_root, repo, base) = seeded_repo();
    std::fs::write(repo.join("a.txt"), "seed line\nedited by the agent\n").expect("write");
    std::fs::write(repo.join("new.rs"), "fn main() {}\n").expect("write");
    std::fs::write(repo.join("asset.bin"), [0u8, 159, 146, 150, 7u8]).expect("write");

    let snapshot = capture_turn(&repo, &base, &CaptureCaps::default())
        .expect("capture runs")
        .expect("a dirty tree yields a snapshot");

    assert_eq!(snapshot.base_sha, base);
    assert_eq!(snapshot.head_sha, head(&repo));
    assert_eq!(snapshot.files_changed, 1, "one tracked modification");
    assert_eq!(
        snapshot.untracked_files, 2,
        "one text + one binary addition"
    );
    assert!(snapshot.commits.is_empty(), "no commits since the base");
    assert!(!snapshot.patch_truncated);
    let patch = String::from_utf8_lossy(&snapshot.patch).into_owned();
    assert!(
        patch.contains("diff --git a/a.txt b/a.txt"),
        "tracked mod present"
    );
    assert!(
        patch.contains("new file"),
        "untracked files ride new-file diffs"
    );
    assert!(
        patch.contains("b/new.rs"),
        "the untracked source file is in the patch"
    );
    assert!(
        patch.contains("b/asset.bin"),
        "the binary file is in the patch"
    );
    assert!(
        patch.contains("GIT binary patch"),
        "binary content is bin-diffed"
    );
}

/// Commits the agent made since the session base are listed (T2: "Link to
/// commits created by agents") alongside the cumulative patch.
#[test]
fn lists_commits_made_since_the_session_base() {
    let (_root, repo, base) = seeded_repo();
    std::fs::write(repo.join("a.txt"), "committed by the agent\n").expect("write");
    assert!(git(&repo, &["add", "."]));
    assert!(git(&repo, &["commit", "-m", "feat: agent turn"]));
    std::fs::write(repo.join("loose.txt"), "uncommitted tail\n").expect("write");

    let snapshot = capture_turn(&repo, &base, &CaptureCaps::default())
        .expect("capture runs")
        .expect("changes exist");

    assert_eq!(snapshot.commits.len(), 1, "the agent commit since the base");
    assert_eq!(snapshot.commits[0].subject, "feat: agent turn");
    assert!(!snapshot.commits[0].sha.is_empty());
    let patch = String::from_utf8_lossy(&snapshot.patch).into_owned();
    assert!(
        patch.contains("committed by the agent"),
        "committed content rides the patch"
    );
    assert!(
        patch.contains("uncommitted tail"),
        "uncommitted content rides the patch"
    );
}

/// T3/A2: a patch beyond the capture cap is truncated honestly — the bytes
/// never exceed the cap (plus the marker) and the truncation is flagged.
#[test]
fn truncates_at_the_capture_cap() {
    let (_root, repo, base) = seeded_repo();
    let big = "0123456789abcdef\n".repeat(512);
    std::fs::write(repo.join("big.txt"), &big).expect("write");

    let caps = CaptureCaps {
        max_patch_bytes: 512,
    };
    let snapshot = capture_turn(&repo, &base, &caps)
        .expect("capture runs")
        .expect("changes exist");

    assert!(snapshot.patch_truncated, "the cap was exceeded");
    let marker = b"truncated";
    assert!(
        snapshot
            .patch
            .windows(marker.len())
            .any(|window| window == marker),
        "the truncation marker is present"
    );
    assert!(
        snapshot.patch.len() <= caps.max_patch_bytes + 128,
        "the patch honors the cap (got {} bytes)",
        snapshot.patch.len()
    );
}

/// A1: capture is read-only — porcelain output and the staged set are
/// byte-identical before and after (the index is never touched).
#[test]
fn capture_leaves_the_working_tree_and_index_untouched() {
    let (_root, repo, base) = seeded_repo();
    std::fs::write(repo.join("a.txt"), "edited\n").expect("write");
    std::fs::write(repo.join("fresh.txt"), "untracked\n").expect("write");
    let before = porcelain(&repo);

    let snapshot = capture_turn(&repo, &base, &CaptureCaps::default())
        .expect("capture runs")
        .expect("changes exist");
    assert!(!snapshot.patch.is_empty());

    assert_eq!(
        porcelain(&repo),
        before,
        "status is untouched by the capture"
    );
    let staged = Command::new("git")
        .args(["diff", "--cached", "--name-only"])
        .current_dir(&repo)
        .output()
        .expect("diff runs");
    assert!(
        String::from_utf8_lossy(&staged.stdout).trim().is_empty(),
        "the index carries nothing after the capture"
    );
}

/// An unknown base rev is a refusal, not an empty snapshot (honest
/// failure: the caller anchors the session base before capturing).
#[test]
fn refuses_an_unknown_base() {
    let (_root, repo, _base) = seeded_repo();
    std::fs::write(repo.join("a.txt"), "edited\n").expect("write");
    let outcome = capture_turn(
        &repo,
        "0123456789abcdef0123456789abcdef01234567",
        &CaptureCaps::default(),
    );
    assert!(outcome.is_err(), "an unresolvable base must fail");
}
