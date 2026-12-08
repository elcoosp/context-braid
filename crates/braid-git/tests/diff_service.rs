//! M83 — the diff service (`docs/milestones/M83.md`): the
//! `braid_git::diff` seam.
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity,
//! ROADMAP.md §9 index → `docs/milestones/M83.md`):
//! - **M83 A1** — "Diffing a 5 k-file change set returns stats in < 500 ms
//!   and never loads all content into memory." (`five_k_file_changeset`
//!   pins the budget on the release profile — see the bench, INV-16 — and
//!   the never-all-content clause via the stats-only path carrying no
//!   rendered content)
//! - **M83 A2** — "Binary and LFS files are summarized, not inlined."
//!   (`binary_and_lfs_files_are_summarized`)
//! - **M83 T1** — "Compute diffs with `gix`/`imara-diff`; support rename
//!   detection, binary detection, size caps and streaming for huge files."
//!   (`rename_detection_pairs_old_and_new_paths`, `size_caps_summarize`)
//! - **M83 T2** — "Return structured hunks plus rendered unified text."
//!   (`stats_and_classification_with_hunks_and_unified_text`)
//! - **M83 T3** — "Cache by (tree, tree) ids; expose `diff.get` API with
//!   pagination." (`cache_hits_on_same_tree_pair`,
//!   `pagination_slices_the_file_list`; the `diff.get` wire-up is pinned
//!   by the daemon's `diff_service_v2.rs` suite)
//!
//! The workspace convention applies: fixtures are real `git` CLI
//! repositories and the git CLI is the cross-check oracle.

use braid_git::diff::{
    ContentSummarization, DiffRequest, DiffService, FileChangeKind, MAX_INLINE_BYTES,
    paginate_files,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use anyhow::{Result, ensure};

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    ensure!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn git_ok(dir: &Path, args: &[&str]) -> Result<()> {
    git(dir, args).map(|_| ())
}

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
        git_ok(dir, args)?;
    }
    Ok(())
}

fn temp_root(tag: &str) -> Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m83-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Commits everything in `dir` with `message`, returning the short HEAD.
fn commit_all(dir: &Path, message: &str) -> Result<String> {
    git_ok(dir, &["add", "."])?;
    git_ok(dir, &["commit", "--allow-empty", "-m", message])?;
    Ok(git(dir, &["rev-parse", "--short=7", "HEAD"])?
        .trim()
        .to_string())
}

/// M83 T2: classification, structured hunks and the rendered unified text.
#[test]
fn stats_and_classification_with_hunks_and_unified_text() -> Result<()> {
    let root = temp_root("classify")?;
    let repo = root.join("repo");
    init_repo(&repo)?;
    std::fs::write(repo.join("seed2.txt"), "gone soon\n")?;
    let base = commit_all(&repo, "feat: base")?;

    std::fs::write(repo.join("seed.txt"), "seed\nchanged\n")?;
    std::fs::write(repo.join("added.txt"), "new\n")?;
    std::fs::remove_file(repo.join("seed2.txt"))?;
    let _ = commit_all(&repo, "feat: edit + add + drop seed2")?;

    let service = DiffService::new();
    let result = service.diff_trees(&repo, &base, "HEAD", DiffRequest::patched())?;

    ensure!(
        result.stats.files_changed == 3,
        "expected 3 changed files (edit + add + delete), got {}",
        result.stats.files_changed
    );
    let by_path = |path: &str| {
        result
            .files
            .iter()
            .find(|file| file.path == path)
            .ok_or_else(|| anyhow::anyhow!("no diff entry for {path}"))
    };
    let seed = by_path("seed.txt")?;
    ensure!(
        seed.kind == FileChangeKind::Modified && seed.additions == 1,
        "seed.txt must be a 1-line modification, got {seed:?}"
    );
    let added = by_path("added.txt")?;
    ensure!(
        added.kind == FileChangeKind::Added && added.additions == 1,
        "added.txt must be a 1-line addition, got {added:?}"
    );
    let removed = by_path("seed2.txt")?;
    ensure!(
        removed.kind == FileChangeKind::Deleted && removed.deletions == 1,
        "seed2.txt must be a 1-line deletion, got {removed:?}"
    );
    // T2: structured hunks carry the changed lines with numbers.
    ensure!(
        !seed.hunks.is_empty()
            && seed.hunks.iter().any(|hunk| {
                hunk.lines
                    .iter()
                    .any(|line| line.content.contains("changed"))
            }),
        "the structured hunks must carry the changed line"
    );
    // T2: the rendered unified text carries +/- lines.
    ensure!(
        seed.unified.contains("+changed") && seed.unified.contains("@@"),
        "unified text must render the hunk header and the added line, got {:?}",
        seed.unified
    );
    Ok(())
}

/// M83 A2: binary and LFS files are summarized, not inlined.
#[test]
fn binary_and_lfs_files_are_summarized() -> Result<()> {
    let root = temp_root("bin-lfs")?;
    let repo = root.join("repo");
    init_repo(&repo)?;
    let base = commit_all(&repo, "feat: base")?;

    std::fs::write(repo.join("logo.bin"), [0u8, 159, 0, 1, 2, 255])?;
    std::fs::write(
        repo.join("model.bin"),
        "version https://git-lfs.github.com/spec/v1\noid sha256:abc123\nsize 7\n",
    )?;
    let _ = commit_all(&repo, "feat: artifacts")?;
    std::fs::write(repo.join("logo.bin"), [0u8, 159, 0, 9, 9, 255])?;
    std::fs::write(
        repo.join("model.bin"),
        "version https://git-lfs.github.com/spec/v1\noid sha256:def456\nsize 9\n",
    )?;
    let _ = commit_all(&repo, "feat: artifacts v2")?;

    let service = DiffService::new();
    let result = service.diff_trees(&repo, &base, "HEAD", DiffRequest::patched())?;
    let logo = result
        .files
        .iter()
        .find(|file| file.path == "logo.bin")
        .ok_or_else(|| anyhow::anyhow!("logo.bin missing from the diff"))?;
    ensure!(
        logo.content == ContentSummarization::Binary
            && logo.hunks.is_empty()
            && logo.unified.is_empty(),
        "the binary file must be summarized without inlined content: {logo:?}"
    );
    let model = result
        .files
        .iter()
        .find(|file| file.path == "model.bin")
        .ok_or_else(|| anyhow::anyhow!("model.bin missing from the diff"))?;
    ensure!(
        model.content == ContentSummarization::LfsPointer && model.unified.is_empty(),
        "the LFS pointer must be summarized, not inlined: {model:?}"
    );
    Ok(())
}

/// M83 T1: rename detection pairs the deleted source with the added
/// destination.
#[test]
fn rename_detection_pairs_old_and_new_paths() -> Result<()> {
    let root = temp_root("rename")?;
    let repo = root.join("repo");
    init_repo(&repo)?;
    let base = commit_all(&repo, "feat: base")?;
    git_ok(&repo, &["mv", "seed.txt", "renamed.txt"])?;
    let _ = commit_all(&repo, "feat: rename")?;

    let service = DiffService::new();
    let result = service.diff_trees(&repo, &base, "HEAD", DiffRequest::patched())?;
    let renamed = result
        .files
        .iter()
        .find(|file| file.kind == FileChangeKind::Renamed)
        .ok_or_else(|| anyhow::anyhow!("the rename must surface as Renamed"))?;
    ensure!(
        renamed.path == "renamed.txt" && renamed.old_path.as_deref() == Some("seed.txt"),
        "rename must carry old and new paths, got {renamed:?}"
    );
    Ok(())
}

/// M83 T1: size caps summarize huge files instead of rendering them.
#[test]
fn size_caps_summarize() -> Result<()> {
    let root = temp_root("cap")?;
    let repo = root.join("repo");
    init_repo(&repo)?;
    let base = commit_all(&repo, "feat: base")?;
    let big = vec![b'x'; usize::try_from(MAX_INLINE_BYTES)? + 1];
    std::fs::write(repo.join("big.txt"), &big)?;
    let _ = commit_all(&repo, "feat: big")?;

    let service = DiffService::new();
    let result = service.diff_trees(&repo, &base, "HEAD", DiffRequest::patched())?;
    let file = result
        .files
        .iter()
        .find(|file| file.path == "big.txt")
        .ok_or_else(|| anyhow::anyhow!("big.txt missing from the diff"))?;
    ensure!(
        file.content == ContentSummarization::Oversized
            && file.hunks.is_empty()
            && file.unified.is_empty(),
        "an over-cap file must be summarized, not rendered: {file:?}"
    );
    Ok(())
}

/// M83 T3: the cache keys on the (tree, tree) ids — the second identical
/// call is a hit and the counters prove it.
#[test]
fn cache_hits_on_same_tree_pair() -> Result<()> {
    let root = temp_root("cache")?;
    let repo = root.join("repo");
    init_repo(&repo)?;
    let base = commit_all(&repo, "feat: base")?;
    std::fs::write(repo.join("seed.txt"), "seed\nv2\n")?;
    let _ = commit_all(&repo, "feat: v2")?;

    let service = DiffService::new();
    let request = DiffRequest::patched();
    let first = service.diff_trees(&repo, &base, "HEAD", request)?;
    let second = service.diff_trees(&repo, &base, "HEAD", request)?;
    let stats = service.stats();
    ensure!(
        stats.computes == 1 && stats.cache_hits == 1,
        "one compute and one hit expected, got {stats:?}"
    );
    ensure!(
        second.stats == first.stats && second.total_files == first.total_files,
        "the cached result must equal the computed one"
    );
    Ok(())
}

/// M83 T3: pagination slices the (path-sorted) file list; `total_files`
/// always reflects the full change set.
#[test]
fn pagination_slices_the_file_list() -> Result<()> {
    let root = temp_root("page")?;
    let repo = root.join("repo");
    init_repo(&repo)?;
    let base = commit_all(&repo, "feat: base")?;
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(repo.join(name), format!("{name}\nchanged\n"))?;
    }
    let _ = commit_all(&repo, "feat: three files")?;

    let service = DiffService::new();
    let result = service.diff_trees(&repo, &base, "HEAD", DiffRequest::patched())?;
    ensure!(
        result.total_files == 3,
        "the full change set is three files, got {}",
        result.total_files
    );
    let (page, total) = paginate_files(&result.files, 1, Some(1));
    ensure!(total == 3 && page.len() == 1, "offset 1 limit 1 → one file");
    ensure!(
        page[0].path == "b.txt",
        "files are path-sorted for stable pagination, got {:?}",
        page[0].path
    );
    Ok(())
}

/// M83 A1: a 5 k-file change set diffs correctly, stats-first, with no
/// rendered content on the stats path. The < 500 ms budget itself is
/// enforced by `benches/diff_criterion.rs` on the release profile (INV-16);
/// here the same change set is exercised in the debug profile with a
/// relaxed sanity bound and the content-free stats assertion.
#[test]
fn five_k_file_changeset() -> Result<()> {
    let root = temp_root("5k")?;
    let repo = root.join("repo");
    init_repo(&repo)?;
    let base = commit_all(&repo, "feat: base")?;
    for index in 0..5_000_u32 {
        let name = format!("src/file-{index:04}.txt");
        let parent = repo.join("src");
        std::fs::create_dir_all(&parent)?;
        std::fs::write(repo.join(&name), format!("line one {index}\nline two\n"))?;
    }
    let _ = commit_all(&repo, "feat: 5k files")?;
    for index in 0..5_000_u32 {
        let name = repo.join(format!("src/file-{index:04}.txt"));
        std::fs::write(&name, format!("line one {index}\nline two\nline three\n"))?;
    }
    let _ = commit_all(&repo, "feat: 5k edits")?;

    let service = DiffService::new();
    let started = Instant::now();
    let result = service.diff_trees(&repo, &base, "HEAD", DiffRequest::default())?;
    let elapsed = started.elapsed();
    ensure!(
        result.total_files == 5_000,
        "all 5 000 files must be counted, got {}",
        result.total_files
    );
    ensure!(
        result.stats.files_changed == 5_000,
        "stats must cover the whole change set, got {:?}",
        result.stats
    );
    // A1's "never loads all content into memory": the stats-only request
    // carries no rendered content at all.
    ensure!(
        result.files.iter().all(|file| file.unified.is_empty()),
        "the stats path must not inline content"
    );
    // Debug-profile sanity bound; the release budget lives in the bench.
    ensure!(
        elapsed.as_millis() < 5_000,
        "the 5 k-file diff must stay fast even unoptimized, took {elapsed:?}"
    );
    Ok(())
}

/// The `target` positional must be validated: unknown revs fail with a
/// clear error, never a panic.
#[test]
fn unknown_revs_error_cleanly() -> Result<()> {
    let root = temp_root("revs")?;
    let repo = root.join("repo");
    init_repo(&repo)?;
    let service = DiffService::new();
    let outcome = service.diff_trees(&repo, "does-not-exist", "HEAD", DiffRequest::default());
    ensure!(outcome.is_err(), "an unknown rev must error, not panic");
    Ok(())
}
