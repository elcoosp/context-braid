//! The M158 pipeline-guard demo (`docs/milestones/M158.md` T2): the
//! apply flow's guard seam on a fixture repository — a CI-config write is
//! blocked by default (the coded `E4002` refusal), the explicit
//! `confirm_pipeline_critical` override applies it, an invisible-character
//! path is refused before any filesystem effect, and an over-permissive
//! write-target mode is clamped by the mode restriction.
//!
//! Run it with:
//!
//! ```sh
//! cargo run -p braid-git --example apply_guard_demo
//! ```

use braid_git::apply::{ApplyMode, ApplyOptions, PlannedFile, apply_artifact};
use braid_git::health::ScanOptions;
use std::path::PathBuf;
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

    // T2: a CI-config write is blocked by default — the artifact an agent
    // produced must not touch the pipeline without the explicit override.
    let workflow = vec![PlannedFile {
        path: PathBuf::from(".github/workflows/deploy.yml"),
        bytes: Some(b"on: push\njobs: build:\n".to_vec()),
    }];
    let blocked = apply_artifact(&repo, &workflow, &opts("sess", "gu00001"));
    println!("blocked by default: {}", render(&blocked));
    anyhow::ensure!(blocked.is_err(), "the default must refuse CI writes");

    // The explicit override (T2: "with explicit override") applies it.
    let mut opts = opts("sess", "gu00001");
    opts.confirm_pipeline_critical = true;
    let applied = apply_artifact(&repo, &workflow, &opts)?;
    println!(
        "override applied: branch={} files_written={}",
        applied.branch, applied.files_written
    );

    // T2 "normalize Unicode paths": the bidi-override filename (renders
    // as something it is not) is refused before anything lands.
    let spoofed = vec![PlannedFile {
        path: PathBuf::from("report\u{202E}fdp.txt"),
        bytes: Some(b"spoofed name\n".to_vec()),
    }];
    let refused = apply_artifact(&repo, &spoofed, &opts);
    println!("unicode spoof refused: {}", render(&refused));
    anyhow::ensure!(refused.is_err(), "the bidi filename must be refused");

    // T2 "restrict file modes": an over-permissive leftover on a write
    // target never survives the apply. The workflow apply created the
    // worktree above; a leftover setuid/world-writable mode on its
    // seed.txt (whatever put it there) is clamped by the next apply.
    let target = applied.worktree_path.join("seed.txt");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o4755))?;
    }
    let overwrite = vec![PlannedFile {
        path: PathBuf::from("seed.txt"),
        bytes: Some(b"seed, rewritten by the artifact\n".to_vec()),
    }];
    let clamped = apply_artifact(&repo, &overwrite, &opts)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let bits = std::fs::metadata(clamped.worktree_path.join("seed.txt"))?
            .permissions()
            .mode()
            & 0o7777;
        println!("write-target mode clamped to: {bits:o}");
        anyhow::ensure!(
            bits == 0o755,
            "the mode guard clamps 04755 to 0755, got {bits:o}"
        );
    }
    #[cfg(not(unix))]
    let _ = clamped;
    println!("the M158 guard seam is end-to-end green");
    Ok(())
}

/// The default options: every M158 gate on (blocked until overridden).
fn opts<'a>(session: &'a str, short: &'a str) -> ApplyOptions<'a> {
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

/// One line for a refused apply (the coded error's top line).
fn render(result: &anyhow::Result<braid_git::apply::ApplyOutcome>) -> String {
    match result {
        Ok(outcome) => format!("applied onto {}", outcome.branch),
        Err(err) => {
            let rendered = format!("{err:#}");
            format!("refused — {}", rendered.lines().next().unwrap_or_default())
        }
    }
}
