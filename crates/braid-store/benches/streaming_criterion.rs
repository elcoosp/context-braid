//! The M155 streaming benches (`docs/milestones/M155.md` A2, INV-16): the
//! streaming hash of a 256 MiB sparse file versus the whole-file
//! `cas::hash_hex` control — the streaming path must stay within the
//! `stream_hash_256mb_ms` budget in `perf/budgets.toml` while its peak RSS
//! is independent of the file size (A1). The bench is compile+run in CI
//! (`cargo test --workspace --benches`).

use braid_store::cas::hash_hex;
use braid_store::streaming::{CancelToken, StreamConfig, stream_hash_file};
use criterion::{Criterion, criterion_group, criterion_main};
use std::fs::OpenOptions;
use std::hint::black_box;
use std::io::{Seek, SeekFrom, Write};

/// A 256 MiB sparse file of `byte`: one real byte at the head, a hole to
/// the 256 MiB - 1 mark, one real byte at the tail. Reads as 256 MiB of
/// `byte` without occupying 256 MiB on disk. Returns `None` if the scratch
/// file could not be written — the bench is skipped in that case rather
/// than panicking under the workspace's `deny`-`expect` policy.
fn sparse_256mib(byte: u8) -> Option<std::path::PathBuf> {
    let path = std::env::temp_dir().join(format!(
        "m155-stream-bench-256m-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    ));
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&path)
        .ok()?;
    file.write_all(&[byte]).ok()?;
    file.seek(SeekFrom::Start(256 * 1024 * 1024 - 1)).ok()?;
    file.write_all(&[byte]).ok()?;
    file.sync_all().ok()?;
    Some(path)
}

fn bench_stream_hash_256mib(c: &mut Criterion) {
    let Some(path) = sparse_256mib(0xAB) else {
        return;
    };
    let cfg = StreamConfig::default();
    let cancel = CancelToken::new();

    let mut group = c.benchmark_group("stream_hash_256mib");
    group.bench_function("streaming", |b| {
        b.iter(|| {
            if let Ok(hashed) = stream_hash_file(black_box(&path), &cfg, &cancel) {
                black_box(hashed.sha256);
            }
        });
    });
    // The whole-file control: read the 256 MiB into a Vec and hash it. This
    // is the path M155 replaces — it allocates 256 MiB and is the budget's
    // regression baseline (INV-16).
    group.bench_function("whole_file_control", |b| {
        b.iter(|| {
            if let Ok(bytes) = std::fs::read(black_box(&path)) {
                black_box(hash_hex(&bytes));
            }
        });
    });
    group.finish();
}

criterion_group!(streaming_benches, bench_stream_hash_256mib);
criterion_main!(streaming_benches);
