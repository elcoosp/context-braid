//! The M140/M141 apply pipeline demo (`docs/milestones/M140.md` +
//! `docs/milestones/M141.md`): a fixture repository, an archive artifact
//! and a patch artifact flow through the real seams — bounded extraction,
//! overlay modes, the secret gate, dry-run parity and the idempotent
//! re-apply.
//!
//! Run it with:
//!
//! ```sh
//! cargo run -p braid-git --example artifact_apply_demo
//! ```

use braid_git::apply::{
    ApplyMode, ApplyOptions, PlannedFile, apply_artifact, extract_archive, normalize_entry_path,
};
use braid_git::health::ScanOptions;
use braid_git::patch::{PatchOptions, apply_patch};
use std::path::Path;
use std::process::Command;

fn main() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let repo = root.path().join("oxide-core");
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("seed.txt"), "seed\n")?;
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "demo@contextbraid.dev"][..],
        &["config", "user.name", "Demo"][..],
        &["add", "."][..],
        &["commit", "-m", "feat: seed"][..],
    ] {
        let out = Command::new("git").args(args).current_dir(&repo).output()?;
        anyhow::ensure!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    // The user is mid-edit in their checkout (M140 A1: it must survive).
    std::fs::write(repo.join("seed.txt"), "local edits in progress\n")?;

    // An archive artifact (what a coding agent's ZIP delivers).
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        let options = zip::write::SimpleFileOptions::default();
        for name in ["src/app.rs", "src/lib.rs"] {
            writer
                .start_file(name, options)
                .map_err(|e| anyhow::anyhow!("zip: {e}"))?;
            std::io::Write::write_all(
                &mut writer,
                format!("// {name}\nfn main() {{}}\n").as_bytes(),
            )
            .map_err(|e| anyhow::anyhow!("zip: {e}"))?;
        }
        writer.finish().map_err(|e| anyhow::anyhow!("zip: {e}"))?;
    }
    let planned = extract_archive(&buf.into_inner(), &braid_git::apply::ApplyLimits::default())?;
    let options = ApplyOptions {
        session_slug: "demo-session",
        short: "4e5d6c7",
        mode: ApplyMode::Overlay,
        parent_dir: Some(root.path()),
        scan: ScanOptions::default(),
        confirm_sensitive: false,
        confirm_pipeline_critical: false,
        limits: braid_git::apply::ApplyLimits::default(),
    };
    let outcome = apply_artifact(&repo, &planned, &options)?;
    println!("archive apply:");
    println!("  branch     = {}", outcome.branch);
    println!("  worktree   = {}", outcome.worktree_path.display());
    println!(
        "  files      = +{} written, {} deleted, committed = {}",
        outcome.files_written, outcome.files_deleted, outcome.committed
    );
    println!("  diff stat:\n{}", outcome.diff_stat);

    // A patch artifact (what a chat agent's fenced response delivers) —
    // the dry run previews byte-exactly (M141 A2), then the real apply.
    let patch = "\
diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,2 +1,3 @@
 // src/lib.rs
-fn main() {}
+fn main() {
+    println!(\"patched\");
+}
";
    let patch_options = PatchOptions {
        session_slug: "demo-session",
        short: "4e5d6c7",
        mode: ApplyMode::PatchOnly,
        parent_dir: Some(root.path()),
        scan: ScanOptions::default(),
        confirm_sensitive: false,
        confirm_pipeline_critical: false,
        limits: braid_git::patch::PatchLimits::default(),
        dry_run: true,
        fuzz: braid_git::patch::DEFAULT_FUZZ,
    };
    let preview = apply_patch(&repo, patch, &patch_options)?;
    println!("patch dry run: {} file(s) planned", preview.applied_count);
    for file in &preview.files {
        println!("  {} → {:?}", file.path, file.status);
    }
    let patch_options = PatchOptions {
        dry_run: false,
        ..patch_options
    };
    let report = apply_patch(&repo, patch, &patch_options)?;
    if let (Some(branch), Some(worktree)) = (&report.branch, &report.worktree_path) {
        println!("patch apply:");
        println!("  branch   = {branch}");
        println!("  worktree = {}", worktree.display());
        let lib = worktree.join("src/lib.rs");
        println!("  result   = {}", std::fs::read_to_string(lib)?.trim());
    }

    // The single-file planned surface a caller composes by hand (the
    // shared seam between the two flows).
    let single = vec![PlannedFile {
        path: normalize_entry_path("docs/notes.md")?,
        bytes: Some(b"# notes\n".to_vec()),
    }];
    let outcome = apply_artifact(&repo, &single, &options)?;
    println!("overlay file apply: committed = {}", outcome.committed);

    // The checkout the user was editing is untouched (M140 A1).
    let seed = std::fs::read_to_string(Path::new(&repo).join("seed.txt"))?;
    anyhow::ensure!(
        seed == "local edits in progress\n",
        "the demo's own invariant broke"
    );
    println!("user checkout untouched: {seed:?}");
    Ok(())
}
