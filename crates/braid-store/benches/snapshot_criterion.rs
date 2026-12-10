//! The M147 snapshot-export benches (`docs/milestones/M147.md` A2,
//! INV-16): the deterministic full export and the A2 incremental delta
//! (a 10-file change against a large full export).

use braid_store::snapshot_export::{
    SnapshotExporter, SnapshotLimits, SnapshotRequest, ZipSnapshotExporter,
};
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::OnceLock;

/// The fixture: 100 deterministic non-NUL 32 KiB payloads (the bulk)
/// plus 10 changeable text files, built once per process.
fn big_repo() -> &'static PathBuf {
    static REPO: OnceLock<PathBuf> = OnceLock::new();
    REPO.get_or_init(|| {
        let root = std::env::temp_dir().join(format!(
            "m147-snapshot-bench-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let _ = std::fs::create_dir_all(root.join("data"));
        let _ = std::fs::create_dir_all(root.join("src"));
        let mut state = 0x9E37_79B9_u32;
        for index in 0..100 {
            let mut blob = Vec::with_capacity(32 * 1024);
            for _ in 0..32 * 1024 {
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                blob.push(u8::try_from(1 + ((state >> 24) % 255)).unwrap_or(255));
            }
            let _ = std::fs::write(root.join(format!("data/big_{index:03}.bin")), &blob);
        }
        for index in 0..10 {
            let mut file = bench_exit(std::fs::File::create(
                root.join(format!("src/gen_{index}.rs")),
            ));
            let _ = writeln!(file, "fn gen_{index}() {{}}");
        }
        root
    })
}

/// Changes the ten text files (the A2 delta).
fn change_ten_files() {
    for index in 0..10 {
        let mut file = bench_exit(
            std::fs::OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(big_repo().join(format!("src/gen_{index}.rs"))),
        );
        let _ = writeln!(file, "fn gen_{index}() {{ /* changed */ }}");
    }
}

fn bench_snapshot(c: &mut Criterion) {
    let mut group = c.benchmark_group("snapshot");
    // The full deterministic export of the ~3 MB repo.
    group.bench_function("full_export_100x32k", |b| {
        b.iter_batched(
            || SnapshotRequest::new(big_repo(), "bench"),
            |request| {
                let exporter = ZipSnapshotExporter::new(SnapshotLimits::default());
                bench_exit(exporter.export(black_box(&request)));
            },
            BatchSize::SmallInput,
        );
    });
    // The A2 incremental: a 10-file change rides the manifest delta.
    group.bench_function("incremental_ten_file_change", |b| {
        b.iter_batched(
            || {
                change_ten_files();
                let full = bench_exit(
                    ZipSnapshotExporter::new(SnapshotLimits::default())
                        .export(&SnapshotRequest::new(big_repo(), "bench")),
                );
                let mut request = SnapshotRequest::new(big_repo(), "bench");
                request.incremental_from = Some(full.manifest);
                request
            },
            |request| {
                let exporter = ZipSnapshotExporter::new(SnapshotLimits::default());
                bench_exit(exporter.export(black_box(&request)));
            },
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

/// Exits the bench process on error (expect/panic stay denied outside
/// tests; criterion closures cannot `?`).
fn bench_exit<T, E: Into<anyhow::Error>>(result: Result<T, E>) -> T {
    match result {
        Ok(value) => value,
        Err(err) => {
            eprintln!("bench failed: {}", err.into());
            std::process::exit(1);
        }
    }
}

criterion_group!(snapshot_benches, bench_snapshot);
criterion_main!(snapshot_benches);
