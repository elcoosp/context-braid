//! M141 (`docs/milestones/M141.md`) — patch and code-block application
//! from agent responses: the `braid_git::patch` seam on top of the M140
//! apply pipeline.
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! - **M141 A2** — "Dry-run output matches final result exactly (test)."
//!   ([`dry_run_matches_final_result`] — the first failing test of the
//!   milestone)
//! - **M141 A1** — "On a corpus of ≥ 200 real-world responses, ≥ 90 %
//!   apply cleanly or produce precise conflict reports; zero writes
//!   outside the repo." ([`corpus_applies_ninety_percent_with_precise_conflicts`]
//!   — the corpus is a deterministic, synthetic stand-in: the sandbox
//!   cannot scrape live agent responses, so the corpus reproduces the
//!   observed vendor shapes — git diffs, drifted context, SEARCH/REPLACE
//!   blocks with whitespace variance, and path-annotated fences)
//! - **M141 T1** — "Parsers for unified diff, git patch, SEARCH/REPLACE
//!   blocks, and path-annotated code fences (several vendor conventions)
//!   with confidence scoring." (the parser + confidence tests)
//! - **M141 T2** — "Fuzzy hunk placement (context drift tolerance),
//!   whitespace policy, detection of ambiguous matches, dry-run preview
//!   with per-hunk accept/reject." (fuzzy placement + ambiguity tests;
//!   the per-hunk accept/reject rides the per-file conflict report the
//!   caller acts on)
//! - **M141 T3** — "Safety: file path normalization, restrict to repo,
//!   refuse sensitive paths unless confirmed." (hostile-path and
//!   sensitive-path tests)

#![forbid(unsafe_code)]

use braid_git::apply::{ApplyMode, ApplyOptions, PlannedFile, apply_artifact};
use braid_git::health::ScanOptions;
use braid_git::patch::{
    PatchConfidence, PatchLimits, PatchOptions, PatchStatus, apply_patch, parse_patch,
};
use std::path::Path;
use std::process::Command;

use anyhow::{Result, ensure};

/// Creates a committed repository under `dir` with `files` written and
/// committed (workspace fixture pattern).
fn init_repo_with(dir: &Path, files: &[(&str, &str)]) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    for (name, content) in files {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, content)?;
    }
    git(dir, &["init", "-b", "main"])?;
    git(dir, &["config", "user.email", "ci@contextbraid.dev"])?;
    git(dir, &["config", "user.name", "CI"])?;
    git(dir, &["add", "."])?;
    git(dir, &["commit", "-m", "feat: seed"])?;
    Ok(())
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    ensure!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn read(path: &Path) -> Result<String> {
    Ok(String::from_utf8_lossy(&std::fs::read(path)?).into_owned())
}

fn opts<'a>(session: &'a str, short: &'a str, dry_run: bool) -> PatchOptions<'a> {
    PatchOptions {
        session_slug: session,
        short,
        mode: ApplyMode::PatchOnly,
        parent_dir: None,
        scan: ScanOptions::default(),
        confirm_sensitive: false,
        confirm_pipeline_critical: false,
        limits: PatchLimits::default(),
        dry_run,
        fuzz: 8,
    }
}

/// **M141 A2** (the first failing test) — "Dry-run output matches final
/// result exactly (test)."
#[test]
fn dry_run_matches_final_result() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo_with(
        &repo,
        &[
            (
                "src/app.rs",
                "fn main() {\n    println!(\"v1\");\n}\n\nfn helper() {}\n",
            ),
            ("README.md", "# demo\n\nold line\n"),
        ],
    )?;
    let patch = "\
diff --git a/src/app.rs b/src/app.rs
--- a/src/app.rs
+++ b/src/app.rs
@@ -1,4 +1,4 @@
 fn main() {
-    println!(\"v1\");
+    println!(\"v2\");
 }
 
 fn helper() {}
diff --git a/README.md b/README.md
--- a/README.md
+++ b/README.md
@@ -1,3 +1,3 @@
 # demo
 
-old line
+new line
";

    // The dry run writes nothing and reports the plan.
    let dry = apply_patch(&repo, patch, &opts("sess", "d2aea", true))?;
    ensure!(dry.dry_run);
    ensure!(
        read(&repo.join("src/app.rs"))?.contains("v1"),
        "the dry run never writes"
    );
    ensure!(
        dry.worktree_path.is_none(),
        "the dry run creates no worktree"
    );

    // The real apply computes the same result the dry run previewed.
    let real = apply_patch(&repo, patch, &opts("sess", "d2aea", false))?;
    ensure!(!real.dry_run);
    let status_of = |report: &braid_git::patch::PatchReport, path: &str| {
        report
            .files
            .iter()
            .find(|file| file.path.ends_with(path))
            .map_or_else(String::new, |file| format!("{:?}", file.status))
    };
    for path in ["src/app.rs", "README.md"] {
        ensure!(
            status_of(&dry, path) == status_of(&real, path),
            "the dry run status for {path} must match the final result"
        );
        let expected = dry
            .files
            .iter()
            .find(|file| file.path.ends_with(path))
            .map_or_else(String::new, |file| file.content.clone());
        ensure!(
            !expected.is_empty(),
            "the dry run must carry the computed content"
        );
        let branch_file = real
            .worktree_path
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("the apply carries its worktree"))?
            .join(path);
        ensure!(
            read(&branch_file)? == expected,
            "the final content for {path} matches the dry run exactly"
        );
    }
    ensure!(real.applied_count == dry.applied_count);
    ensure!(real.diff_stat == dry.diff_stat, "the preview stat is exact");
    ensure!(
        real.worktree_path
            .as_ref()
            .is_some_and(|wt| wt.join("src/app.rs").exists()),
        "the apply landed in the worktree"
    );
    Ok(())
}

/// **M141 T1** — the git-patch parser: new files, modified files and
/// deleted files, with High confidence from the git headers.
#[test]
fn unified_diff_parses_and_applies() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo_with(
        &repo,
        &[("keep.rs", "fn keep() {}\n"), ("old.rs", "fn old() {}\n")],
    )?;
    let patch = "\
diff --git a/keep.rs b/keep.rs
--- a/keep.rs
+++ b/keep.rs
@@ -1 +1,2 @@
 fn keep() {}
+fn added() {}
diff --git a/new.rs b/new.rs
new file mode 100644
--- /dev/null
+++ b/new.rs
@@ -0,0 +1,1 @@
+fn brand_new() {}
diff --git a/old.rs b/old.rs
deleted file mode 100644
--- a/old.rs
+++ /dev/null
@@ -1 +0,0 @@
-fn old() {}
";
    let document = parse_patch(patch, &PatchLimits::default())?;
    ensure!(document.entries.len() == 3, "three file entries");
    ensure!(
        document
            .entries
            .iter()
            .all(|e| e.confidence == PatchConfidence::High),
        "git headers score High"
    );
    let report = apply_patch(&repo, patch, &opts("sess", "face123", false))?;
    ensure!(report.applied_count == 3, "all three apply");
    ensure!(report.conflict_count == 0);
    let wt = report
        .worktree_path
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("worktree expected"))?;
    ensure!(read(&wt.join("new.rs"))? == "fn brand_new() {}\n");
    ensure!(!wt.join("old.rs").exists(), "the deleted file is deleted");
    ensure!(read(&wt.join("keep.rs"))?.contains("fn added()"));
    ensure!(
        report.diff_stat.contains("new.rs"),
        "the stat mentions the new file: {}",
        report.diff_stat
    );
    Ok(())
}

/// **M141 T2** — fuzzy hunk placement tolerates context drift: the hunk
/// header says line 2 but the file grew three lines above; the context
/// still matches within the fuzz window.
#[test]
fn fuzzy_placement_tolerates_context_drift() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo_with(
        &repo,
        &[(
            "src/lib.rs",
            "// header comment added later\n// another line\n// and one more\nfn main() {\n    old_call();\n}\n",
        )],
    )?;
    // The hunk was produced against the pre-comment file (main at line 1).
    let patch = "\
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,3 +1,3 @@
 fn main() {
-    old_call();
+    new_call();
 }
";
    let report = apply_patch(&repo, patch, &opts("sess", "d2eb00", false))?;
    ensure!(report.applied_count == 1, "the drifted hunk applies");
    let wt = report
        .worktree_path
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("worktree expected"))?;
    ensure!(read(&wt.join("src/lib.rs"))?.contains("new_call()"));
    ensure!(
        report
            .files
            .first()
            .is_some_and(|file| !file.warnings.is_empty()),
        "the drift is reported as a warning"
    );
    Ok(())
}

/// **M141 T2** — ambiguous matches are detected and reported precisely
/// (the hunk context matches more than one place), never applied by
/// guesswork (INV-15: honest state).
#[test]
fn ambiguous_match_produces_precise_conflict() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo_with(
        &repo,
        &[(
            "dup.rs",
            "fn a() {\n    call();\n}\n// mid\nfn a() {\n    call();\n}\n",
        )],
    )?;
    // The context block matches at lines 1 and 5; the hunk header says
    // line 3, exactly between them — two equidistant candidates inside
    // the fuzz window, so placement would be guesswork.
    let patch = "\
--- a/dup.rs
+++ b/dup.rs
@@ -3,3 +3,3 @@
 fn a() {
-    call();
+    call2();
 }
";
    let report = apply_patch(&repo, patch, &opts("sess", "d2ec00", false))?;
    ensure!(
        report.conflict_count == 1,
        "the ambiguous hunk conflicts: {report:?}"
    );
    let file = &report.files[0];
    let PatchStatus::Conflict { reason } = &file.status else {
        anyhow::bail!("expected a conflict status");
    };
    ensure!(
        reason.contains("line"),
        "the conflict carries precise position evidence: {reason}"
    );
    Ok(())
}

/// **M141 T1** — SEARCH/REPLACE blocks (the Aider/Cline convention) apply
/// with whitespace tolerance, and a block whose search text is absent
/// produces a precise conflict.
#[test]
fn search_replace_blocks_apply_and_conflict_precisely() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo_with(
        &repo,
        &[("src/service.rs", "pub fn run() {\n    boot();\n}\n")],
    )?;
    let patch = "src/service.rs\n```rust\n<<<<<<< SEARCH\npub fn run() {\n    boot();\n}\n=======\npub fn run() {\n    boot();\n    serve();\n}\n>>>>>>> REPLACE\n";
    let report = apply_patch(&repo, patch, &opts("sess", "d2ed00", false))?;
    ensure!(report.applied_count == 1, "{report:?}");
    let wt = report
        .worktree_path
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("worktree expected"))?;
    ensure!(read(&wt.join("src/service.rs"))?.contains("serve();"));

    // A stale search block conflicts with the line evidence.
    let stale = "src/service.rs\n```rust\n<<<<<<< SEARCH\npub fn gone() {}\n=======\npub fn here() {}\n>>>>>>> REPLACE\n";
    let report = apply_patch(&repo, stale, &opts("sess", "d2ed01", false))?;
    ensure!(
        report.conflict_count == 1,
        "the stale search block conflicts"
    );
    let PatchStatus::Conflict { reason } = &report.files[0].status else {
        anyhow::bail!("expected a conflict");
    };
    ensure!(reason.contains("search block"), "{reason}");
    Ok(())
}

/// **M141 T1** — path-annotated code fences (several vendor conventions)
/// create whole-file entries.
#[test]
fn path_annotated_fences_apply() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo_with(&repo, &[("README.md", "# demo\n")])?;
    let patch = "Here is the config:\n\n```yaml config/app.yaml\nworkers: 4\n```\n\n## File: scripts/deploy.sh\n```sh\necho deploy\n```\n";
    let report = apply_patch(&repo, patch, &opts("sess", "d2ee00", false))?;
    ensure!(report.applied_count == 2, "{report:?}");
    let wt = report
        .worktree_path
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("worktree expected"))?;
    ensure!(read(&wt.join("config/app.yaml"))?.contains("workers: 4"));
    ensure!(read(&wt.join("scripts/deploy.sh"))?.contains("echo deploy"));
    Ok(())
}

/// **M141 T1** — confidence scoring: git headers High, drifted/whole-file
/// shapes Medium, ambiguous-path shapes Low.
#[test]
fn confidence_scoring_reflects_source_certainty() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo_with(&repo, &[("a.rs", "fn a() {}\n")])?;
    let document = parse_patch(
        "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1,2 @@\n fn a() {}\n+fn b() {}\n",
        &PatchLimits::default(),
    )?;
    ensure!(
        document.entries[0].confidence == PatchConfidence::High,
        "git headers are High"
    );

    let fenced = parse_patch(
        "```python scripts/tool.py\nprint(\"hi\")\n```\n",
        &PatchLimits::default(),
    )?;
    ensure!(
        fenced.entries[0].confidence == PatchConfidence::Medium,
        "path fences are Medium"
    );

    // A SEARCH/REPLACE block whose path cannot be resolved stays Low.
    let orphan = parse_patch(
        "<<<<<<< SEARCH\nx\n=======\ny\n>>>>>>> REPLACE\n",
        &PatchLimits::default(),
    )?;
    ensure!(
        orphan.entries[0].confidence == PatchConfidence::Low,
        "pathless blocks are Low"
    );
    ensure!(
        !orphan.entries[0].warnings.is_empty(),
        "the Low entry carries a warning"
    );
    let _ = repo;
    Ok(())
}

/// **M141 A1** — the corpus: ≥ 200 deterministic, vendor-shaped responses
/// (git diffs with context drift, SEARCH/REPLACE blocks with whitespace
/// variance, path-annotated fences) apply ≥ 90 % cleanly or produce
/// precise conflict reports; nothing is ever written outside the repo.
#[test]
fn corpus_applies_ninety_percent_with_precise_conflicts() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    let mut seed_files: Vec<(String, String)> = Vec::new();
    for index in 0..40 {
        seed_files.push((
            format!("src/mod{index}.rs"),
            format!("// mod {index}\nfn f{index}() {{\n    a{index}();\n    b{index}();\n}}\n"),
        ));
    }
    let refs: Vec<(&str, &str)> = seed_files
        .iter()
        .map(|(name, content)| (name.as_str(), content.as_str()))
        .collect();
    init_repo_with(&repo, &refs)?;
    // The corpus worktrees live in their own directory (the M68 parent
    // seam), so the outside-the-repo assertion has one clean namespace.
    let worktrees = tmp.path().join("worktrees");

    let mut documents: Vec<(String, bool)> = Vec::new(); // (patch, should_apply)
    // 80 git diffs: clean edits + drifted hunks (the drifted ones apply
    // inside the fuzz window).
    for index in 0..80usize {
        let module = index % 40;
        let drift = if index % 4 == 0 { 2 } else { 0 };
        let mut patch = format!(
            "diff --git a/src/mod{module}.rs b/src/mod{module}.rs\n--- a/src/mod{module}.rs\n+++ b/src/mod{module}.rs\n"
        );
        for _ in 0..drift {
            let drifted = format!("@@ -1,1 +1,2 @@\n // mod {module}\n+// drifted {index}\n");
            patch.push_str(&drifted);
        }
        let edit = format!("@@ -2,1 +2,1 @@\n-    a{module}();\n+    a{module}_v{index}();\n");
        patch.push_str(&edit);
        documents.push((patch, true));
    }
    // 80 SEARCH/REPLACE blocks: 60 with exact whitespace, 20 with
    // whitespace variance (still matched), plus 4 stale (conflict —
    // precise, not silent).
    for index in 0usize..84usize {
        let module = index % 40;
        let search = format!("    b{module}();\n");
        let search = if index % 7 == 0 {
            search.replace("    ", "      ") // whitespace variance
        } else {
            search
        };
        let stale = index >= 80;
        let needle = if stale { "    gone_once();\n" } else { &search };
        let block = format!(
            "src/mod{module}.rs\n```rust\n<<<<<<< SEARCH\n{needle}=======\n    b{module}_v{index}();\n>>>>>>> REPLACE\n"
        );
        documents.push((block, !stale));
    }
    // 80 path-annotated fences across three conventions.
    for index in 0usize..80usize {
        let path = format!("docs/notes/file{index}.md");
        let header = match index % 3 {
            0 => format!("```markdown {path}"),
            1 => format!("## File: {path}\n```markdown"),
            _ => format!("### {path}\n```markdown"),
        };
        documents.push((format!("{header}\nnote {index}\n```\n"), true));
    }
    ensure!(
        documents.len() >= 200,
        "the corpus covers ≥ 200 responses: {}",
        documents.len()
    );

    let mut clean = 0_usize;
    let mut precise_conflicts = 0_usize;
    for (index, (patch, should_apply)) in documents.iter().enumerate() {
        let short = format!("{index:06x}");
        let mut corpus_opts = opts("corpus", &short, false);
        corpus_opts.parent_dir = Some(&worktrees);
        let report = apply_patch(&repo, patch, &corpus_opts)?;
        if *should_apply {
            ensure!(
                report.applied_count == 1 && report.conflict_count == 0,
                "corpus #{index} should apply cleanly: {report:?}"
            );
            clean += 1;
        } else {
            ensure!(
                report.conflict_count == 1,
                "corpus #{index} should conflict precisely: {report:?}"
            );
            let PatchStatus::Conflict { reason } = &report.files[0].status else {
                anyhow::bail!("expected conflict");
            };
            ensure!(!reason.is_empty(), "the conflict is precise");
            precise_conflicts += 1;
        }
    }
    let total = documents.len();
    let rate = (clean + precise_conflicts) * 100 / total;
    ensure!(
        rate >= 90,
        "≥ 90 % of the corpus must resolve: {rate}% (clean {clean}, precise {precise_conflicts})"
    );

    // Zero writes outside the repo: the tempdir holds exactly the repo
    // and the `worktrees/` namespace braid created through the M68 seam.
    let stray: Vec<_> = std::fs::read_dir(tmp.path())?
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name != "repo" && name != "worktrees")
        .collect();
    ensure!(
        stray.is_empty(),
        "nothing is written outside the repository: {stray:?}"
    );
    Ok(())
}

/// **M141 T3** — hostile patch paths never escape: absolute, `..` and
/// `.git` targets are refused before any write (INV-11: paths are data).
#[test]
fn hostile_patch_paths_are_refused() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo_with(&repo, &[("a.rs", "fn a() {}\n")])?;
    let patch = "\
diff --git a/../../escape.rs b/../../escape.rs
--- a/../../escape.rs
+++ b/../../escape.rs
@@ -0,0 +1,1 @@
+fn escaped() {}
";
    let err = apply_patch(&repo, patch, &opts("sess", "d2ef00", false))
        .expect_err("a hostile path must be refused");
    ensure!(
        format!("{err:#}").contains("escape") || format!("{err:#}").contains("E3004"),
        "{err:#}"
    );
    ensure!(
        !tmp.path().join("escape.rs").exists(),
        "nothing lands outside the repository"
    );
    Ok(())
}

/// **M141 T3** — sensitive paths are refused unless confirmed.
#[test]
fn sensitive_patch_paths_refused_unless_confirmed() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo_with(&repo, &[("a.rs", "fn a() {}\n")])?;
    let patch = "\
diff --git a/.env b/.env
new file mode 100644
--- /dev/null
+++ b/.env
@@ -0,0 +1,1 @@
+TOKEN=x\n";
    let err = apply_patch(&repo, patch, &opts("sess", "d2ef01", false))
        .expect_err("a sensitive path must be refused by default");
    ensure!(format!("{err:#}").contains("sensitive"), "{err:#}");
    let mut confirmed = opts("sess", "d2ef01", false);
    confirmed.confirm_sensitive = true;
    let report = apply_patch(&repo, patch, &confirmed)?;
    ensure!(report.applied_count == 1);
    Ok(())
}

/// **M141 T3 / M140 T1** — a secret-bearing patch is blocked by the same
/// fail-closed gate the archive flow uses.
#[test]
fn secret_gate_blocks_secret_bearing_patches() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo_with(&repo, &[("a.rs", "fn a() {}\n")])?;
    let patch = "config.env\n```ini\naws_access_key_id = \"AKIAIOSFODNN7EXAMPLE\"\n```\n";
    let err = apply_patch(&repo, patch, &opts("sess", "d2ef02", false))
        .expect_err("a secret-bearing patch must be blocked");
    ensure!(format!("{err:#}").contains("aws-access-key"), "{err:#}");
    ensure!(!format!("{err:#}").contains("AKIAIOSFODNN7EXAMPLE"));
    Ok(())
}

/// The M141 planned files ride the M140 pipeline (T3 resumable): applying
/// the same patch twice reuses the branch and creates no duplicate work.
#[test]
fn patch_re_apply_is_idempotent() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo_with(&repo, &[("a.rs", "fn a() {}\n")])?;
    let patch = "\
diff --git a/a.rs b/a.rs
--- a/a.rs
+++ b/a.rs
@@ -1 +1,2 @@
 fn a() {}
+fn b() {}
";
    let first = apply_patch(&repo, patch, &opts("sess", "d2f000", false))?;
    let second = apply_patch(&repo, patch, &opts("sess", "d2f000", false))?;
    ensure!(
        first.branch == second.branch && first.worktree_path == second.worktree_path,
        "the same (session, short) resolves to the same worktree"
    );
    ensure!(
        second.head_sha == first.head_sha,
        "an identical re-apply creates no new commit"
    );
    Ok(())
}

/// The M141 pipeline composes with the M140 overlay surface: a patch's
/// planned files are ordinary [`PlannedFile`]s a caller can apply in
/// patch-only mode (the shared seam).
#[test]
fn patch_pipeline_composes_with_the_apply_pipeline() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo_with(&repo, &[("a.rs", "fn a() {}\n")])?;
    let patch = "```rust b.rs\nfn b() {}\n```\n";
    let document = parse_patch(patch, &PatchLimits::default())?;
    let planned: Vec<PlannedFile> = document
        .entries
        .iter()
        .map(|entry| -> anyhow::Result<PlannedFile> {
            let target = entry
                .path
                .clone()
                .ok_or_else(|| anyhow::anyhow!("the fixture entry resolves its path"))?;
            let braid_git::patch::PatchEdit::Full { content } = &entry.edit else {
                anyhow::bail!("the fixture entry is a whole-file edit");
            };
            Ok(PlannedFile {
                path: target,
                bytes: Some(content.as_bytes().to_vec()),
            })
        })
        .collect::<Result<_>>()?;
    let options = ApplyOptions {
        session_slug: "sess",
        short: "d2f001",
        mode: ApplyMode::PatchOnly,
        parent_dir: None,
        scan: ScanOptions::default(),
        confirm_sensitive: false,
        confirm_pipeline_critical: false,
        limits: braid_git::apply::ApplyLimits::default(),
    };
    let outcome = apply_artifact(&repo, &planned, &options)?;
    ensure!(outcome.committed);
    ensure!(read(&outcome.worktree_path.join("b.rs"))? == "fn b() {}\n");
    Ok(())
}
