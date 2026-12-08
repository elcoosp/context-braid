//! M83 demo (`docs/milestones/M83.md`): a real temporary repository runs
//! the diff service end to end — the tree-pair diff with rename detection,
//! the binary/LFS summarization, the size cap, the (tree, tree) cache and
//! the pagination seam the `diff.get` method serves.
//!
//! Run: `cargo run -p braid-git --example diff_service_demo`

use braid_git::diff::{DiffRequest, DiffService, FileChangeKind, paginate_files};
use std::path::Path;
use std::process::Command;

use anyhow::{Result, ensure};

/// Creates a committed repository under `dir` (workspace fixture pattern).
fn init_repo(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("seed.txt"), "seed\n")?;
    let steps: [&[&str]; 5] = [
        &["init", "-b", "main"],
        &["config", "user.email", "ci@contextbraid.dev"],
        &["config", "user.name", "CI"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
    ];
    for args in steps {
        let out = Command::new("git").args(args).current_dir(dir).output()?;
        ensure!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}

/// Commits everything in `dir` (the workspace fixture pattern).
fn commit_all(dir: &Path, message: &str) -> Result<()> {
    let out = Command::new("git")
        .args(["add", "."])
        .current_dir(dir)
        .output()?;
    ensure!(
        out.status.success(),
        "git add failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = Command::new("git")
        .args(["commit", "-m", message])
        .current_dir(dir)
        .output()?;
    ensure!(
        out.status.success(),
        "git commit failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

fn main() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;

    // The base tree: a text file, a binary file and an LFS pointer.
    std::fs::write(repo.join("notes.txt"), "alpha\nbeta\n")?;
    std::fs::write(repo.join("logo.bin"), [0u8, 159, 0, 1, 2, 255])?;
    std::fs::write(
        repo.join("model.bin"),
        "version https://git-lfs.github.com/spec/v1\noid sha256:abc123\nsize 7\n",
    )?;
    commit_all(&repo, "feat: artifacts")?;
    let rev = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&repo)
        .output()?;
    let base = String::from_utf8_lossy(&rev.stdout).trim().to_string();

    // The edit commit: text edit, rename, binary change, LFS pointer bump.
    std::fs::write(repo.join("notes.txt"), "alpha\nbeta\ngamma\n")?;
    Command::new("git")
        .args(["mv", "seed.txt", "moved.txt"])
        .current_dir(&repo)
        .output()?;
    std::fs::write(repo.join("logo.bin"), [0u8, 159, 0, 9, 9, 255])?;
    std::fs::write(
        repo.join("model.bin"),
        "version https://git-lfs.github.com/spec/v1\noid sha256:def456\nsize 9\n",
    )?;
    commit_all(&repo, "feat: edits")?;

    // T3: the service caches by (tree, tree) ids; the second call hits.
    let service = DiffService::new();
    let request = DiffRequest::patched();
    let result = service.diff_trees(&repo, &base, "HEAD", request)?;
    let hit = service.diff_trees(&repo, &base, "HEAD", request)?;
    let stats = service.stats();
    println!(
        "diff       {} files, +{}/-{}, cache computes={} hits={}",
        result.total_files,
        result.stats.additions,
        result.stats.deletions,
        stats.computes,
        stats.cache_hits
    );
    for file in &hit.files {
        let kind = match file.kind {
            FileChangeKind::Added => "added",
            FileChangeKind::Modified => "modified",
            FileChangeKind::Deleted => "deleted",
            FileChangeKind::Renamed => "renamed",
            FileChangeKind::Copied => "copied",
        };
        let summarized = match file.content {
            braid_git::diff::ContentSummarization::Binary => " (binary, summarized)",
            braid_git::diff::ContentSummarization::LfsPointer => " (LFS pointer, summarized)",
            braid_git::diff::ContentSummarization::Oversized => " (over size cap, summarized)",
            braid_git::diff::ContentSummarization::Inlined => "",
        };
        let old = file
            .old_path
            .as_ref()
            .map_or(String::new(), |old| format!(" from {old}"));
        println!("  {kind:9} {}{old}{summarized}", file.path);
    }

    // T2: the structured hunks + unified text of the text edit.
    if let Some(notes) = hit.files.iter().find(|file| file.path == "notes.txt") {
        println!("unified    notes.txt:");
        for line in notes.unified.lines() {
            println!("  {line}");
        }
    }

    // T3: pagination slices the path-sorted file list.
    let (page, total) = paginate_files(&hit.files, 0, Some(2));
    println!(
        "page       {} of {total} files (first: {})",
        page.len(),
        page.first().map_or(String::new(), |file| file.path.clone())
    );
    Ok(())
}
