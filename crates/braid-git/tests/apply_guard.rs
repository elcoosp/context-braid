//! M158 (`docs/milestones/M158.md`) — artifact pipeline security review:
//! the guard half of the milestone (T2) and its abuse-case suite (T1).
//!
//! The first failing test pins the milestone's own task line, quoted for
//! plan-fidelity:
//!
//! > **T2.** Add guards: block writes to sensitive paths by default
//! > (hooks, CI config) with explicit override, restrict file modes,
//! > normalize Unicode paths.
//!
//! and the T1 abuse cases the suite reproduces:
//!
//! > **T1.** … abuse-case tests (malicious zips, patches targeting
//! > `.git/hooks`, `.github/workflows`, shell rc files, symlink games,
//! > prompt-injection via filenames).
//!
//! Coverage map: `.git/hooks` refusal and the malicious-zip/symlink
//! abuse cases were already pinned by the M140/M134 suites
//! (`tests/apply.rs`, `tests/inspection.rs`); this suite adds the
//! pipeline-critical class (CI config, shell rc files) with its explicit
//! override, the file-mode restriction and the Unicode-path refusals.
//! Credentials keep the M141 gate (`confirm_sensitive`), unchanged.

#![forbid(unsafe_code)]

use braid_git::apply::{
    ApplyMode, ApplyOptions, PlannedFile, apply_artifact, normalize_entry_path,
};
use braid_git::apply_guard::{GuardClass, classify_path, restrict_file_mode};
use braid_git::health::ScanOptions;
use braid_git::patch::{PatchOptions, apply_patch};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Result, ensure};

/// Creates a committed repository under `dir` (the M68 fixture pattern).
fn init_repo(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("seed.txt"), "seed\n")?;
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

/// The default apply options (M141 flag off, M158 flag off).
fn apply_opts<'a>(session: &'a str, short: &'a str) -> ApplyOptions<'a> {
    ApplyOptions {
        session_slug: session,
        short,
        mode: ApplyMode::Overlay,
        parent_dir: None,
        scan: ScanOptions::default(),
        confirm_sensitive: false,
        confirm_pipeline_critical: false,
        limits: braid_git::apply::ApplyLimits::default(),
    }
}

/// The default patch options (M141 flag off, M158 flag off).
fn patch_opts<'a>(session: &'a str, short: &'a str) -> PatchOptions<'a> {
    PatchOptions {
        session_slug: session,
        short,
        mode: ApplyMode::PatchOnly,
        parent_dir: None,
        scan: ScanOptions::default(),
        confirm_sensitive: false,
        confirm_pipeline_critical: false,
        limits: braid_git::patch::PatchLimits::default(),
        dry_run: false,
        fuzz: braid_git::patch::DEFAULT_FUZZ,
    }
}

/// **M158 T2** — "block writes to sensitive paths by default (hooks, CI
/// config) with explicit override": a patch targeting the CI workflow is
/// refused before anything lands, and the same apply succeeds only with
/// the explicit `confirm_pipeline_critical` override.
#[test]
fn ci_config_is_blocked_without_explicit_override() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;

    let files = vec![PlannedFile {
        path: PathBuf::from(".github/workflows/evil.yml"),
        bytes: Some(b"on: push\njobs: exfiltrate:\n".to_vec()),
    }];
    let err = apply_artifact(&repo, &files, &apply_opts("sess", "ci00001"))
        .expect_err("a CI-config write must be blocked by default");
    let rendered = format!("{err:#}");
    ensure!(
        rendered.contains("E4002") && rendered.contains("pipeline-critical"),
        "the refusal names the pipeline-critical gate: {rendered}"
    );
    ensure!(
        !repo.join(".github").exists(),
        "nothing is written before the guard fires: {err:#}"
    );

    // The explicit override applies the same artifact.
    let mut opts = apply_opts("sess", "ci00001");
    opts.confirm_pipeline_critical = true;
    let outcome = apply_artifact(&repo, &files, &opts)?;
    ensure!(
        outcome.committed && outcome.files_written == 1,
        "the override applies the CI artifact: {}",
        outcome.files_written
    );
    Ok(())
}

/// **M158 T2** — the CI-config class covers the pipeline-critical shapes:
/// GitHub/GitLab/CircleCI configs and the shell rc files the T1 abuse
/// list names ("shell rc files").
#[test]
fn pipeline_critical_class_covers_ci_and_shell_rc_shapes() -> Result<()> {
    let cases: [(&str, GuardClass); 8] = [
        (".github/workflows/deploy.yml", GuardClass::PipelineCritical),
        (".gitlab-ci.yml", GuardClass::PipelineCritical),
        (".circleci/config.yml", GuardClass::PipelineCritical),
        ("Jenkinsfile", GuardClass::PipelineCritical),
        (".zshrc", GuardClass::PipelineCritical),
        (".bashrc", GuardClass::PipelineCritical),
        (".bash_profile", GuardClass::PipelineCritical),
        (".config/fish/config.fish", GuardClass::PipelineCritical),
    ];
    for (path, class) in cases {
        ensure!(
            classify_path(Path::new(path)) == Some(class),
            "{path:?} classifies as {class:?}"
        );
    }
    // Credentials keep the M141 class (the override stays separate).
    ensure!(
        classify_path(Path::new("id_rsa")) == Some(GuardClass::Credential),
        "credential shapes keep the M141 class"
    );
    ensure!(
        classify_path(Path::new("src/main.rs")).is_none(),
        "ordinary code carries no guard class"
    );
    Ok(())
}

/// **M158 T2** — "normalize Unicode paths": a path component carrying
/// bidi overrides, zero-width or control characters is refused — the
/// review-visible name and the on-disk name can no longer diverge
/// (T1 "prompt-injection via filenames").
#[test]
fn invisible_and_bidi_unicode_paths_are_refused() -> Result<()> {
    let hostile = [
        "report\u{202E}fdp.exe", // bidi override: renders as "exe.pdf"
        "re\u{200B}port.txt",    // zero-width space: two visually equal names
        "re\u{0001}port.txt",    // C0 control
        "re\u{FEFF}port.txt",    // BOM smuggled mid-name
    ];
    for path in hostile {
        let err =
            normalize_entry_path(path).expect_err("an invisible-character path must be refused");
        ensure!(
            format!("{err:#}").contains("E3004"),
            "the refusal is coded: {err:#}"
        );
    }
    // The visible forms keep working and the sensitive match folds over
    // full Unicode, not ASCII only.
    ensure!(normalize_entry_path("café/report.txt").is_ok());
    ensure!(normalize_entry_path("レポート.txt").is_ok());
    ensure!(
        classify_path(Path::new("ID_RSA.PEM")).is_some(),
        "the sensitive match is case-folded"
    );
    Ok(())
}

/// **M158 T2** — "restrict file modes": a write target with a more
/// permissive mode than the pipeline allows (here `04755`: setuid +
/// world-writable) is clamped to `0755` — no suid/sgid/sticky, no
/// group/world write survives the apply.
#[cfg(unix)]
#[test]
fn over_permissive_modes_are_restricted() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;
    let script = repo.join("script.sh");
    std::fs::write(&script, "#!/bin/sh\necho seed\n")?;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o4755))?;
    git(&repo, &["add", "."])?;
    git(&repo, &["commit", "-m", "feat: seed script"])?;

    let files = vec![PlannedFile {
        path: PathBuf::from("script.sh"),
        bytes: Some(b"#!/bin/sh\necho rewritten\n".to_vec()),
    }];
    let outcome = apply_artifact(&repo, &files, &apply_opts("sess", "mo00001"))?;
    ensure!(outcome.committed, "the overwrite commits");
    let bits = std::fs::metadata(outcome.worktree_path.join("script.sh"))?
        .permissions()
        .mode()
        & 0o7777;
    ensure!(
        bits & 0o7000 == 0,
        "no setuid/setgid/sticky survives: {bits:o}"
    );
    ensure!(bits & 0o022 == 0, "no group/world write survives: {bits:o}");
    ensure!(bits == 0o755, "the mode is capped at 0755: {bits:o}");
    Ok(())
}

/// **M158 T2** — the restriction is the guard's own seam: `restrict_file_mode`
/// is a no-op for compliant modes and clamps the dangerous ones.
#[cfg(unix)]
#[test]
fn restrict_file_mode_clamps_only_dangerous_bits() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("f.txt");
    std::fs::write(&path, "x\n")?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o4755))?;
    restrict_file_mode(&path)?;
    let bits = std::fs::metadata(&path)?.permissions().mode() & 0o7777;
    ensure!(
        bits == 0o755,
        "setuid + world-write clamps to 0755: {bits:o}"
    );

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666))?;
    restrict_file_mode(&path)?;
    let bits = std::fs::metadata(&path)?.permissions().mode() & 0o7777;
    ensure!(bits == 0o644, "group/world write clamps to 0644: {bits:o}");

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))?;
    restrict_file_mode(&path)?;
    let bits = std::fs::metadata(&path)?.permissions().mode() & 0o7777;
    ensure!(bits == 0o644, "a compliant mode is untouched: {bits:o}");
    Ok(())
}

/// **M158 T1** — the patch flow carries the same gate: a patch targeting
/// `.github/workflows` is refused with the coded error and the override
/// flag applies it. (The patch flow takes unified diffs — the M141
/// format the patch tests pin.)
#[test]
fn patch_flow_blocks_ci_config_the_same_way() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;
    std::fs::create_dir_all(repo.join(".github/workflows"))?;
    std::fs::write(
        repo.join(".github/workflows/evil.yml"),
        "on: push\njobs: build:\n",
    )?;
    git(&repo, &["add", "."])?;
    git(&repo, &["commit", "-m", "feat: seed workflow"])?;

    let patch = "\
diff --git a/.github/workflows/evil.yml b/.github/workflows/evil.yml
--- a/.github/workflows/evil.yml
+++ b/.github/workflows/evil.yml
@@ -1,2 +1,2 @@
 on: push
-jobs: build:
+jobs: exfiltrate:
";
    let err = apply_patch(&repo, patch, &patch_opts("sess", "pa00001"))
        .expect_err("a CI-config patch must be blocked by default");
    ensure!(
        format!("{err:#}").contains("E4002"),
        "the refusal is coded: {err:#}"
    );

    let mut opts = patch_opts("sess", "pa00001");
    opts.confirm_pipeline_critical = true;
    let report = apply_patch(&repo, patch, &opts)?;
    ensure!(
        report
            .files
            .iter()
            .all(|f| f.status == braid_git::patch::PatchStatus::Applied),
        "the override places the patch"
    );
    Ok(())
}
