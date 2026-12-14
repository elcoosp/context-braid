//! M141 (`docs/milestones/M141.md`, INV-16): the patch seam's parse +
//! placement hot path — a 500-hunk git patch over 100 files placed
//! against a fixture repository with real base content. The bench backs
//! the `patch_500_hunks_ms` budget in `perf/budgets.toml`. Compile+run in
//! CI (`cargo test --workspace --benches`); skipped silently when setup
//! fails — a bench never panics (workspace lints deny `expect`/`panic!`).

use braid_git::patch::{DEFAULT_FUZZ, PatchLimits, PatchOptions};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::process::Command;
use tempfile::TempDir;

/// One committed fixture repository with 100 seeded modules (real base
/// content the hunks place against).
fn fixture_repo(files: usize) -> Option<TempDir> {
    let root = TempDir::new().ok()?;
    let repo = root.path().join("oxide-core");
    std::fs::create_dir_all(&repo).ok()?;
    for index in 0..files {
        let path = repo.join(format!("src/mod{index:03}.rs"));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok()?;
        }
        std::fs::write(
            &path,
            format!("// mod {index}\nfn f{index}() {{\n    a{index}();\n    b{index}();\n}}\n"),
        )
        .ok()?;
    }
    std::fs::write(repo.join("seed.txt"), "seed\n").ok()?;
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "ci@contextbraid.dev"][..],
        &["config", "user.name", "CI"][..],
        &["add", "."][..],
        &["commit", "-m", "feat: seed"][..],
    ] {
        let out = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
    }
    Some(root)
}

/// A 500-hunk git patch: one `diff --git` section per file carrying five
/// single-line hunks (each replaces one seeded line, so placement is
/// deterministic at scale).
fn patch_500_hunks(files: usize, hunks_per_file: usize) -> String {
    let mut patch = String::new();
    for index in 0..files {
        let header = format!(
            "diff --git a/src/mod{index:03}.rs b/src/mod{index:03}.rs\n--- a/src/mod{index:03}.rs\n+++ b/src/mod{index:03}.rs\n"
        );
        patch.push_str(&header);
        for hunk in 0..hunks_per_file {
            let line = hunk + 1;
            let header = format!("@@ -{line},1 +{line},1 @@\n");
            patch.push_str(&header);
            let body = match line {
                1 => format!("-// mod {index}\n+// mod {index} placed\n"),
                2 => format!("-fn f{index}() {{\n+fn f{index}() {{ // placed\n"),
                3 => format!("-    a{index}();\n+    a{index}_placed();\n"),
                4 => format!("-    b{index}();\n+    b{index}_placed();\n"),
                _ => "-}\n+} // placed\n".to_string(),
            };
            patch.push_str(&body);
        }
    }
    patch
}

/// The T1/T2 hot path: parse the patch, place every hunk against the
/// base revision, and land the plan in the isolated worktree.
fn bench_patch_500_hunks(c: &mut Criterion) {
    let Some(root) = fixture_repo(100) else {
        return;
    };
    let patch = patch_500_hunks(100, 5);
    let repo = root.path().join("oxide-core");
    let options = PatchOptions {
        session_slug: "bench",
        short: "p500000",
        mode: braid_git::apply::ApplyMode::PatchOnly,
        parent_dir: Some(root.path()),
        scan: braid_git::health::ScanOptions::default(),
        confirm_sensitive: false,
        confirm_pipeline_critical: false,
        limits: PatchLimits::default(),
        dry_run: false,
        fuzz: DEFAULT_FUZZ,
    };
    c.bench_function("patch_500_hunks_parse_place_apply", |b| {
        b.iter(|| {
            black_box(
                braid_git::patch::apply_patch(black_box(&repo), black_box(&patch), &options).ok(),
            );
        });
    });
}

criterion_group!(benches, bench_patch_500_hunks);
criterion_main!(benches);
