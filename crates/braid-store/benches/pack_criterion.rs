//! The M145 pack-builder benches (`docs/milestones/M145.md` A1, INV-16):
//! "Packing a 100 k-file monorepo with a 30 k-token budget completes
//! < 3 s and includes the requested files first" — the A1 scale pinned
//! as a timing bench, plus the small-repo steady state.

use braid_store::pack::{
    ContextPackBuilder, DefaultPackBuilder, PackLimits, PackRequest, PackSelection,
};
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::path::PathBuf;
use std::sync::OnceLock;

/// The A1 fixture: a flat 100 k-file "monorepo" (tiny text files, no
/// ignores) built once per process under the temp dir.
fn monorepo_100k() -> &'static PathBuf {
    static REPO: OnceLock<PathBuf> = OnceLock::new();
    REPO.get_or_init(|| {
        let root = std::env::temp_dir().join(format!(
            "m145-pack-bench-100k-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let dirs = ["crates/a/src", "crates/b/src", "docs", "gen"];
        for index in 0..100_000 {
            let dir = &dirs[index % dirs.len()];
            let path = root.join(dir).join(format!("file_{index:05}.rs"));
            if index % 8192 == 0 {
                let Some(parent) = path.parent() else {
                    continue;
                };
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&path, format!("fn stub_{index}() {{}}\n"));
        }
        root
    })
}

/// The A1 budget request: 30 k tokens, two requested files, repo map on.
fn a1_request() -> PackRequest {
    let repo = monorepo_100k();
    let mut request = PackRequest::new(repo, "bench-monorepo");
    request.budget.total_tokens = 30_000;
    request.selections.push(PackSelection::file(
        "crates/a/src/file_00000.rs".to_string(),
    ));
    request.selections.push(PackSelection::file(
        "crates/b/src/file_00001.rs".to_string(),
    ));
    request
}

fn bench_pack(c: &mut Criterion) {
    let mut group = c.benchmark_group("pack");
    // A1: the 100 k-file walk + budgeted build must stay far under 3 s.
    group.bench_function("monorepo_100k_30k_budget", |b| {
        b.iter_batched(
            a1_request,
            |request| {
                let builder = DefaultPackBuilder::new(PackLimits::default());
                bench_exit(builder.build(black_box(&request)));
            },
            BatchSize::SmallInput,
        );
    });
    // The steady state: the same repo, a tight budget and no map budget
    // left over for symbols (the repeated-CLI shape).
    group.bench_function("monorepo_100k_2k_budget", |b| {
        b.iter_batched(
            || {
                let mut request = PackRequest::new(monorepo_100k(), "bench-monorepo");
                request.budget.total_tokens = 2_000;
                request
            },
            |request| {
                let builder = DefaultPackBuilder::new(PackLimits::default());
                bench_exit(builder.build(black_box(&request)));
            },
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

/// Exits the bench process on error (expect/panic stay denied outside
/// tests; criterion closures cannot `?`).
fn bench_exit<T>(result: Result<T, anyhow::Error>) -> T {
    match result {
        Ok(value) => value,
        Err(err) => {
            eprintln!("bench failed: {err}");
            std::process::exit(1);
        }
    }
}

criterion_group!(pack_benches, bench_pack);
criterion_main!(pack_benches);
