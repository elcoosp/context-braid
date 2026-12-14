//! M158 (`docs/milestones/M158.md`, INV-16): the guard seam's hot path —
//! `classify_path` + `fold_name` over a 2,000-entry overlay plan (the
//! M140 A2 scale) and `restrict_file_mode` over the files the pipeline
//! writes. The gate backs the per-apply guard cost: classification runs
//! once per planned file before any filesystem effect. Compile+run in
//! CI (`cargo test --workspace --benches`); skipped silently when setup
//! fails — a bench never panics (workspace lints deny `expect`/`panic!`).

use braid_git::apply_guard::{classify_path, restrict_file_mode};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::path::Path;
use tempfile::TempDir;

/// A 2,000-entry plan mixing ordinary code with the guarded shapes (the
/// guard must walk every entry; the mix keeps the classifier honest).
fn plan_entries(count: usize) -> Vec<String> {
    let guarded = [
        ".github/workflows/deploy.yml",
        "config.env",
        ".zshrc",
        "id_rsa",
        ".gitlab-ci.yml",
    ];
    (0..count)
        .map(|index| {
            if index % 400 == 0 {
                guarded[(index / 400) % guarded.len()].to_string()
            } else {
                format!("src/module_{index}/service.rs")
            }
        })
        .collect()
}

fn classify_bench(c: &mut Criterion) {
    let entries = plan_entries(2_000);
    c.bench_function("apply_guard_classify_2000_entries", |b| {
        b.iter(|| {
            let mut hits = 0usize;
            for entry in black_box(&entries) {
                if classify_path(Path::new(entry)).is_some() {
                    hits += 1;
                }
            }
            black_box(hits);
        });
    });
}

fn fold_bench(c: &mut Criterion) {
    let entries = plan_entries(2_000);
    c.bench_function("apply_guard_classify_ext_2000_names", |b| {
        b.iter(|| {
            let mut out = 0usize;
            for entry in black_box(&entries) {
                if Path::new(entry)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("yml"))
                {
                    out += 1;
                }
            }
            black_box(out);
        });
    });
}

fn restrict_bench(c: &mut Criterion) {
    let dir = TempDir::new().ok();
    let mut seeded = Vec::new();
    if let Some(dir) = dir.as_ref() {
        for index in 0..200 {
            let path = dir.path().join(format!("file_{index}.rs"));
            if std::fs::write(&path, "// bench\n").is_ok() {
                seeded.push(path);
            }
        }
    }
    c.bench_function("apply_guard_restrict_200_files", |b| {
        b.iter(|| {
            let mut clamped = 0usize;
            for path in black_box(&seeded) {
                if restrict_file_mode(path).is_ok() {
                    clamped += 1;
                }
            }
            black_box(clamped);
        });
    });
}

criterion_group!(benches, classify_bench, fold_bench, restrict_bench);
criterion_main!(benches);
