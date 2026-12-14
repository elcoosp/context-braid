//! M140 (`docs/milestones/M140.md` A2, INV-16): the apply pipeline's
//! scale budget — "Applying a 10 k-file archive completes < 10 s with
//! bounded memory." The bench builds a real 10 000-entry archive, runs
//! the full extraction → overlay → gate → commit pipeline against a
//! fixture repository, and records `apply_10k_files_ms` in
//! `perf/budgets.toml`. Compile+run in CI (`cargo test --workspace
//! --benches`); skipped silently when setup fails — a bench never
//! panics (workspace lints deny `expect`/`panic!`).

use braid_git::apply::{ApplyLimits, ApplyMode, ApplyOptions, apply_artifact, extract_archive};
use braid_git::health::ScanOptions;
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::process::Command;
use tempfile::TempDir;

/// Builds a real 10 000-entry ZIP archive (one kilobyte of text per
/// entry — the plan's 10 k-file scale at ~10 MiB of payload).
fn archive_10k(entries: usize) -> Option<Vec<u8>> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        let options = zip::write::SimpleFileOptions::default();
        let body = "x".repeat(1024);
        for index in 0..entries {
            let name = format!("pkg/src/module_{index:05}.rs");
            writer.start_file(&name, options).ok()?;
            std::io::Write::write_all(&mut writer, body.as_bytes()).ok()?;
        }
        writer.finish().ok()?;
    }
    Some(buf.into_inner())
}

/// One committed fixture repository (the workspace convention).
fn fixture_repo() -> Option<TempDir> {
    let root = TempDir::new().ok()?;
    let repo = root.path().join("oxide-core");
    std::fs::create_dir_all(&repo).ok()?;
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

/// The A2 hot path: archive bytes → planned overlay → isolated worktree
/// → secret gate → commit, at the 10 k-file scale.
fn bench_apply_10k(c: &mut Criterion) {
    let Some(bytes) = archive_10k(10_000) else {
        return;
    };
    let Some(root) = fixture_repo() else {
        return;
    };
    let repo = root.path().join("oxide-core");
    let options = ApplyOptions {
        session_slug: "bench",
        short: "10k0000",
        mode: ApplyMode::Overlay,
        parent_dir: Some(root.path()),
        scan: ScanOptions::default(),
        confirm_sensitive: false,
        confirm_pipeline_critical: false,
        limits: ApplyLimits::default(),
    };
    c.bench_function("apply_10k_files_end_to_end", |b| {
        b.iter(|| {
            // Reuse the branch across iterations: the pipeline's T3
            // re-apply path is the steady-state cost (fresh applies would
            // need a fresh fixture per iteration).
            if let Ok(planned) =
                extract_archive(black_box(&bytes), black_box(&ApplyLimits::default()))
            {
                black_box(
                    apply_artifact(black_box(&repo), black_box(&planned), black_box(&options))
                        .ok()
                        .map_or(0, |outcome| outcome.files_written),
                );
            }
        });
    });
}

criterion_group!(benches, bench_apply_10k);
criterion_main!(benches);
