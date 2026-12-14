//! M148 (`docs/milestones/M148.md`) demo — the sanitized last-response
//! blocks → the patch plan → the M141 apply pipeline, end to end on a
//! temporary repository.
//!
//! Run: `cargo run -p braid-git --example response_apply_demo`

#![forbid(unsafe_code)]

use braid_git::patch::{PatchOptions, apply_patch};
use braid_git::response::{ResponseBlock, ResponseBlockKind, blocks_to_patch_text};
use std::path::Path;
use std::process::Command;

fn main() {
    let Ok(base) = tempfile::tempdir() else {
        return;
    };
    let repo = base.path().join("repo");
    if std::fs::create_dir_all(&repo).is_err() {
        return;
    }
    for args in [
        ["init", "-b", "main"],
        ["config", "user.email", "demo@contextbraid.dev"],
        ["config", "user.name", "Demo"],
    ] {
        if Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()
            .is_err()
        {
            return;
        }
    }
    let _ = std::fs::write(repo.join("seed.txt"), "seed\n");
    for args in [&["add", "."][..], &["commit", "-m", "feat: seed"][..]] {
        if Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()
            .is_err()
        {
            return;
        }
    }

    // The extension's sanitized blocks (M148 T1's wire shape).
    let blocks = vec![
        ResponseBlock {
            kind: ResponseBlockKind::Code,
            language: Some("rust".to_string()),
            path_hint: Some("src/main.rs".to_string()),
            text: "fn main() {}\n".to_string(),
        },
        ResponseBlock {
            kind: ResponseBlockKind::Command,
            language: Some("bash".to_string()),
            path_hint: None,
            text: "cargo test".to_string(),
        },
        ResponseBlock {
            kind: ResponseBlockKind::Code,
            language: Some("rust".to_string()),
            path_hint: Some("src/extra.rs".to_string()),
            text: "pub fn extra() {}\n".to_string(),
        },
    ];
    let patch_text = blocks_to_patch_text(&blocks);
    println!("--- patch text (commands are data, never executed) ---\n{patch_text}");

    let options = PatchOptions {
        session_slug: "m148-demo",
        short: "demo001",
        mode: braid_git::apply::ApplyMode::PatchOnly,
        parent_dir: None,
        scan: braid_git::health::ScanOptions::default(),
        confirm_sensitive: false,
        confirm_pipeline_critical: false,
        limits: braid_git::patch::PatchLimits::default(),
        dry_run: false,
        fuzz: braid_git::patch::DEFAULT_FUZZ,
    };
    match apply_patch(Path::new(&repo), &patch_text, &options) {
        Ok(report) => {
            println!(
                "applied {} file(s), {} conflict(s) on {}",
                report.applied_count,
                report.conflict_count,
                report.branch.unwrap_or_default()
            );
        }
        Err(error) => println!("apply failed: {error}"),
    }
}
