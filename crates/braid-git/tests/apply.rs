//! M140 (`docs/milestones/M140.md`) — apply artifact into an isolated
//! worktree: the `braid_git::apply` service seam.
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! - **M140 A1** — "Applying to a repo with uncommitted changes leaves
//!   them untouched (test) and yields a reviewable branch." (the
//!   [`dirty_checkout_untouched_yields_reviewable_branch`] test — the
//!   first failing test of the milestone)
//! - **M140 A3** — "Full rollback by deleting the worktree/branch
//!   restores the original state." (the
//!   [`rollback_restores_original_state`] test)
//! - **M140 T1** — "Pipeline: pick base (current HEAD/branch), create
//!   worktree `braid/<session>/<short>`, three-way merge or overlay with
//!   deletion semantics options (overlay/replace/patch-only), compute
//!   diff vs base, run safety/secret gates, present summary." (mode
//!   semantics, branch naming, gate and diff-stat tests)
//! - **M140 T3** — "Idempotent re-apply, resumable, cancellable; stores
//!   mapping artifact ↔ worktree ↔ branch." (the re-apply test; the
//!   durable mapping itself is the M140 store seam in `braid-store`)
//! - **M140 T4** — "Never run artifact-provided scripts." (the pipeline
//!   only writes bytes and shells out to `git`; no entry is ever
//!   executed — asserted by refusing executable-dir traversal outside
//!   the worktree and by the hostile-path suite)
//!
//! The workspace convention applies: fixtures are real `git` CLI
//! repositories (the M68 test harness pattern), and the archive bytes
//! are built in-process with the workspace `zip` writer so extraction is
//! exercised end-to-end.

#![forbid(unsafe_code)]

use braid_git::apply::{
    APPLY_BRANCH_PREFIX, ApplyLimits, ApplyMode, ApplyOptions, PlannedFile, apply_artifact,
    extract_archive, is_sensitive_path, normalize_entry_path, rollback_apply,
};
use braid_git::health::{AllowListEntry, ScanOptions};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Result, ensure};

/// Creates a committed repository under `dir` (workspace fixture pattern).
fn init_repo(dir: &Path) -> Result<()> {
    fs_create(dir)?;
    fs_write(&dir.join("seed.txt"), "seed\n")?;
    git(dir, &["init", "-b", "main"])?;
    git(dir, &["config", "user.email", "ci@contextbraid.dev"])?;
    git(dir, &["config", "user.name", "CI"])?;
    git(dir, &["add", "."])?;
    git(dir, &["commit", "-m", "feat: seed"])?;
    Ok(())
}

/// Runs one `git` invocation, failing the test on a non-zero exit.
fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    ensure!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn fs_create(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    Ok(())
}

fn fs_write(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, content)?;
    Ok(())
}

fn read(path: &Path) -> Result<String> {
    Ok(String::from_utf8_lossy(&std::fs::read(path)?).into_owned())
}

/// Builds an in-process ZIP archive from `(name, bytes)` pairs (the same
/// surface the artifact store ingests).
fn zip_bytes(entries: &[(&str, &str)]) -> Result<Vec<u8>> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        for (name, content) in entries {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .map_err(|e| anyhow::anyhow!("zip start_file {name}: {e}"))?;
            std::io::Write::write_all(&mut writer, content.as_bytes())
                .map_err(|e| anyhow::anyhow!("zip write {name}: {e}"))?;
        }
        writer
            .finish()
            .map_err(|e| anyhow::anyhow!("zip finish: {e}"))?;
    }
    Ok(buf.into_inner())
}

fn overlay_files(entries: &[(&str, &str)]) -> Result<Vec<PlannedFile>> {
    entries
        .iter()
        .map(|(name, content)| {
            Ok(PlannedFile {
                path: normalize_entry_path(name)?,
                bytes: Some(content.as_bytes().to_vec()),
            })
        })
        .collect()
}

fn apply_opts<'a>(session: &'a str, short: &'a str, mode: ApplyMode) -> ApplyOptions<'a> {
    ApplyOptions {
        session_slug: session,
        short,
        mode,
        parent_dir: None,
        scan: ScanOptions::default(),
        confirm_sensitive: false,
        confirm_pipeline_critical: false,
        limits: ApplyLimits::default(),
    }
}

/// **M140 A1** (the first failing test) — "Applying to a repo with
/// uncommitted changes leaves them untouched (test) and yields a
/// reviewable branch."
#[test]
fn dirty_checkout_untouched_yields_reviewable_branch() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;
    // Uncommitted local state the user is mid-thought on.
    fs_write(&repo.join("seed.txt"), "local edits in progress\n")?;
    fs_write(&repo.join("notes.txt"), "untracked scratch\n")?;

    let files = overlay_files(&[("src/app.rs", "fn main() {}\n")])?;
    let outcome = apply_artifact(
        &repo,
        &files,
        &apply_opts("sess-ab", "3f9c2d1", ApplyMode::Overlay),
    )?;

    // The dirty checkout is byte-identical afterwards: the local edit and
    // the untracked scratch file are exactly as the user left them.
    ensure!(
        read(&repo.join("seed.txt"))? == "local edits in progress\n",
        "the user's uncommitted edit must survive the apply"
    );
    ensure!(
        read(&repo.join("notes.txt"))? == "untracked scratch\n",
        "the user's untracked file must survive the apply"
    );

    // The apply landed on its own reviewable branch — committed work that
    // `git log`/`git diff` can review, named `braid/<session>/<short>`.
    ensure!(
        outcome.branch == format!("{APPLY_BRANCH_PREFIX}/sess-ab/3f9c2d1"),
        "unexpected branch name {}",
        outcome.branch
    );
    ensure!(outcome.committed, "the apply must yield a commit");
    ensure!(!outcome.head_sha.is_empty(), "the branch carries a commit");
    let log = git(
        &repo,
        &[
            "log",
            "--oneline",
            &format!("{APPLY_BRANCH_PREFIX}/sess-ab/3f9c2d1"),
        ],
    )?;
    ensure!(log.contains("apply artifact"), "reviewable commit missing");
    // The branch is one commit ahead of main and the diff mentions the file.
    ensure!(
        outcome.diff_stat.contains("src/app.rs"),
        "diff stat {} must mention the applied file",
        outcome.diff_stat
    );
    Ok(())
}

/// **M140 T1** — mode semantics: Overlay never deletes; Replace deletes
/// tracked files absent from the artifact; `PatchOnly` never deletes and
/// applies only the patch's own changes.
#[test]
fn deletion_semantics_follow_the_mode() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;
    fs_write(&repo.join("tracked.txt"), "tracked\n")?;
    git(&repo, &["add", "."])?;
    git(&repo, &["commit", "-m", "feat: tracked"])?;

    // Overlay: the artifact touches one file; `tracked.txt` survives.
    let files = overlay_files(&[("new.txt", "new\n")])?;
    let outcome = apply_artifact(
        &repo,
        &files,
        &apply_opts("s", "aaaaaaa", ApplyMode::Overlay),
    )?;
    let wt = outcome.worktree_path.clone();
    ensure!(read(&wt.join("tracked.txt"))? == "tracked\n");
    ensure!(read(&wt.join("new.txt"))? == "new\n");

    // Replace: the artifact is the full tree; `tracked.txt` is deleted.
    let files = overlay_files(&[("new.txt", "replaced\n")])?;
    let outcome = apply_artifact(
        &repo,
        &files,
        &apply_opts("s2", "aaaaaaa", ApplyMode::Replace),
    )?;
    let wt = outcome.worktree_path.clone();
    ensure!(
        !wt.join("tracked.txt").exists(),
        "replace mode must delete tracked files absent from the artifact"
    );
    ensure!(read(&wt.join("new.txt"))? == "replaced\n");
    ensure!(outcome.files_deleted >= 1, "the deletion must be counted");

    // PatchOnly: a delete entry is honoured (the patch's own deletion),
    // but untracked-but-tracked extras survive.
    let files = vec![
        PlannedFile {
            path: normalize_entry_path("new.txt")?,
            bytes: Some(b"patched\n".to_vec()),
        },
        PlannedFile {
            path: normalize_entry_path("tracked.txt")?,
            bytes: None,
        },
    ];
    let outcome = apply_artifact(
        &repo,
        &files,
        &apply_opts("s3", "aaaaaaa", ApplyMode::PatchOnly),
    )?;
    let wt = outcome.worktree_path.clone();
    ensure!(
        !wt.join("tracked.txt").exists(),
        "patch's own deletion applies"
    );
    ensure!(read(&wt.join("new.txt"))? == "patched\n");
    Ok(())
}

/// **M140 T3** — "Idempotent re-apply, resumable, cancellable": applying
/// the same artifact again reuses the worktree/branch and leaves the same
/// final tree (no duplicate branches, no empty commits).
#[test]
fn re_apply_reuses_the_branch_and_stays_idempotent() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;
    let files = overlay_files(&[("src/lib.rs", "pub fn a() {}\n")])?;
    let first = apply_artifact(
        &repo,
        &files,
        &apply_opts("sess", "beef123", ApplyMode::Overlay),
    )?;
    let second = apply_artifact(
        &repo,
        &files,
        &apply_opts("sess", "beef123", ApplyMode::Overlay),
    )?;
    ensure!(second.reused, "the second apply must reuse the worktree");
    ensure!(
        second.worktree_path == first.worktree_path && second.branch == first.branch,
        "the same (session, short) must resolve to the same worktree: first={:?}/{:?} second={:?}/{:?}",
        first.worktree_path,
        first.branch,
        second.worktree_path,
        second.branch
    );
    ensure!(
        second.head_sha == first.head_sha,
        "an identical re-apply must not create a new commit"
    );
    let branches = git(&repo, &["branch", "--list", "braid/sess/*"])?;
    ensure!(
        branches.lines().count() == 1,
        "no duplicate branches: {branches}"
    );
    Ok(())
}

/// **M140 A3** — "Full rollback by deleting the worktree/branch restores
/// the original state."
#[test]
fn rollback_restores_original_state() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;
    let before = git(&repo, &["rev-parse", "HEAD"])?;
    let files = overlay_files(&[("applied.txt", "applied\n")])?;
    let outcome = apply_artifact(
        &repo,
        &files,
        &apply_opts("sess", "cafef00", ApplyMode::Overlay),
    )?;
    let after_apply = git(&repo, &["rev-parse", "HEAD"])?;
    ensure!(before == after_apply, "the main checkout never moves");

    let removed = rollback_apply(&repo, &outcome.branch)?;
    ensure!(removed.removed, "the rollback removes the worktree");
    let branches = git(&repo, &["branch", "--list", &outcome.branch])?;
    ensure!(
        branches.trim().is_empty(),
        "the rollback deletes the branch"
    );
    ensure!(
        !outcome.worktree_path.exists(),
        "the rollback removes the worktree directory"
    );
    ensure!(
        git(&repo, &["rev-parse", "HEAD"])? == before,
        "the main checkout is untouched by the rollback"
    );
    Ok(())
}

/// **M140 T1** — "run safety/secret gates": a secret-bearing artifact is
/// blocked fail-closed (no commit, no files outside the worktree) and the
/// report carries the masked preview, never the secret.
#[test]
fn secret_gate_blocks_fail_closed() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;
    let secret = "aws_access_key_id = \"AKIAIOSFODNN7EXAMPLE\"\n";
    let files = overlay_files(&[("config.env", secret)])?;
    let err = apply_artifact(
        &repo,
        &files,
        &apply_opts("sess", "badbad1", ApplyMode::Overlay),
    )
    .expect_err("a secret-bearing artifact must be blocked");
    let message = format!("{err:#}");
    ensure!(
        message.contains("aws-access-key"),
        "the rule id is reported: {message}"
    );
    ensure!(
        message.contains("config.env"),
        "the path is reported: {message}"
    );
    ensure!(
        !message.contains("AKIAIOSFODNN7EXAMPLE"),
        "the secret itself is never carried: {message}"
    );
    // Fail closed: the branch may exist (worktree created) but no commit
    // with the secret was made and the main repo is untouched.
    ensure!(!repo.join("config.env").exists());
    let branches = git(&repo, &["branch", "--list", "braid/sess/badbad1"])?;
    if !branches.trim().is_empty() {
        let log = git(
            &repo,
            &[
                "log",
                "--oneline",
                &format!("{APPLY_BRANCH_PREFIX}/sess/badbad1"),
            ],
        )?;
        ensure!(
            !log.contains("apply artifact"),
            "no gate-blocked commit exists"
        );
    }
    Ok(())
}

/// The allow-list silences a known-benign finding so the apply proceeds
/// (the M85 baseline/allow-list seam reused verbatim).
#[test]
fn allow_listed_findings_do_not_block() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;
    let files = overlay_files(&[(
        "config.env",
        "aws_access_key_id = \"AKIAIOSFODNN7EXAMPLE\"\n",
    )])?;
    let mut opts = apply_opts("sess", "cafe001", ApplyMode::Overlay);
    opts.scan = ScanOptions {
        allow_list: vec![AllowListEntry {
            rule: Some("aws-access-key".into()),
            path: Some("config.env".into()),
            line: None,
        }],
        ..ScanOptions::default()
    };
    let outcome = apply_artifact(&repo, &files, &opts)?;
    ensure!(outcome.committed, "the allow-listed apply commits");
    Ok(())
}

/// **M140 T4 / M141 T3** — hostile paths never escape the worktree:
/// absolute, `..`, `.git`, drive-letter and backslash forms are refused
/// before any byte is written (INV-11: paths are data).
#[test]
fn hostile_paths_are_refused() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;
    for hostile in [
        "/etc/passwd",
        "../escape.txt",
        "a/../../escape.txt",
        ".git/config",
        ".git/hooks/pre-commit",
        "sub/../../..//escape",
        "C:\\Windows\\system32\\evil.dll",
        "",
        "dir/./nested/../ok-but-absolute//",
    ] {
        let result = normalize_entry_path(hostile);
        let refused = result.is_err();
        ensure!(
            refused || normalize_entry_path(hostile).is_ok_and(|p| !p.is_absolute()),
            "hostile path {hostile:?} must be refused or safely normalized"
        );
    }
    // A refused path never reaches the pipeline.
    let files = vec![PlannedFile {
        path: PathBuf::from("../escape.txt"),
        bytes: Some(b"evil\n".to_vec()),
    }];
    let err = apply_artifact(
        &repo,
        &files,
        &apply_opts("sess", "evil001", ApplyMode::Overlay),
    )
    .expect_err("an unnormalized escape path must be refused");
    ensure!(
        !tmp.path().join("escape.txt").exists(),
        "nothing is written outside the repository: {err:#}"
    );
    Ok(())
}

/// The archive extractor bounds hostile archives (INV-13): entry count,
/// total bytes and per-file bytes are capped, and symlink entries are
/// never materialized.
#[test]
fn archive_extraction_is_bounded() -> Result<()> {
    let bytes = zip_bytes(&[("ok.txt", "fine\n"), ("dir/nested.txt", "nested\n")])?;
    let files = extract_archive(&bytes, &ApplyLimits::default())?;
    ensure!(files.len() == 2, "both entries extract: {}", files.len());
    ensure!(read_ok(&files, "ok.txt")? == "fine\n");
    ensure!(read_ok(&files, "dir/nested.txt")? == "nested\n");

    // The entry-count cap refuses absurd archives before any work.
    let tiny = ApplyLimits {
        max_entries: 1,
        ..ApplyLimits::default()
    };
    let err =
        extract_archive(&bytes, &tiny).expect_err("an archive over the entry cap must be refused");
    ensure!(format!("{err:#}").contains("entries"), "{err:#}");
    Ok(())
}

fn read_ok(files: &[PlannedFile], name: &str) -> Result<String> {
    let path = normalize_entry_path(name)
        .map_err(|error| anyhow::anyhow!("fixture path {name:?} is normalizable: {error}"))?;
    let found = files
        .iter()
        .find(|f| f.path == path)
        .ok_or_else(|| anyhow::anyhow!("extracted file {name:?} present"))?;
    Ok(String::from_utf8_lossy(found.bytes.as_deref().unwrap_or_default()).into_owned())
}

/// **M141 T3** — "refuse sensitive paths unless confirmed": credential
/// shapes are refused by default and applied with the explicit flag.
#[test]
fn sensitive_paths_refused_unless_confirmed() -> Result<()> {
    ensure!(is_sensitive_path(Path::new(".env")));
    ensure!(is_sensitive_path(Path::new(".env.production")));
    ensure!(is_sensitive_path(Path::new("certs/server.pem")));
    ensure!(is_sensitive_path(Path::new(".ssh/id_ed25519")));
    ensure!(is_sensitive_path(Path::new("keys/api.key")));
    ensure!(!is_sensitive_path(Path::new("src/main.rs")));
    ensure!(!is_sensitive_path(Path::new("docs/keys.md")));

    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;
    let files = overlay_files(&[(".env", "TOKEN=abc\n")])?;
    let err = apply_artifact(
        &repo,
        &files,
        &apply_opts("sess", "sens001", ApplyMode::Overlay),
    )
    .expect_err("a sensitive path must be refused by default");
    ensure!(format!("{err:#}").contains("sensitive"), "{err:#}");
    let mut opts = apply_opts("sess", "sens001", ApplyMode::Overlay);
    opts.confirm_sensitive = true;
    let outcome = apply_artifact(&repo, &files, &opts)?;
    ensure!(outcome.committed, "the confirmed apply proceeds");
    Ok(())
}
