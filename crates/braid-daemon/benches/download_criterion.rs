//! Criterion download bench (M133 T1, `docs/milestones/M133.md`): the
//! streaming download pipeline over the in-memory fake source — chunked
//! write + incremental SHA-256 + atomic rename for a 1 MiB artifact, and
//! the resume pass that continues a pre-existing `.part`. Runs with
//! `cargo bench -p braid-daemon --bench download_criterion`.

use braid_daemon::download::{
    DestinationPolicy, DownloadManager, DownloadRequest, HttpSource, HttpTransfer,
    RESUMABLE_PART_SUFFIX,
};
use criterion::{Criterion, criterion_group, criterion_main};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A scripted source serving `payload` in 32 KiB chunks (no network).
struct FakeSource {
    payload: Vec<u8>,
    calls: AtomicUsize,
}

#[async_trait::async_trait]
impl HttpSource for FakeSource {
    async fn open(
        &self,
        _url: &str,
        _headers: &[(String, String)],
        range_start: Option<u64>,
    ) -> anyhow::Result<(u16, Box<dyn HttpTransfer + Send>)> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let start = usize::try_from(range_start.unwrap_or(0)).unwrap_or(self.payload.len());
        let body = self.payload.get(start..).unwrap_or(&[]).to_vec();
        Ok((
            206,
            Box::new(FakeTransfer {
                chunks: body.chunks(32 * 1024).map(<[u8]>::to_vec).collect(),
            }),
        ))
    }
}

struct FakeTransfer {
    chunks: Vec<Vec<u8>>,
}

#[async_trait::async_trait]
impl HttpTransfer for FakeTransfer {
    async fn next_chunk(&mut self) -> anyhow::Result<Option<Vec<u8>>> {
        Ok(if self.chunks.is_empty() {
            None
        } else {
            Some(self.chunks.remove(0))
        })
    }
    fn content_length(&self) -> Option<u64> {
        None
    }
    fn accepts_ranges(&self) -> bool {
        true
    }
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

fn one_mib_payload() -> Vec<u8> {
    let mut payload = vec![0_u8; 1024 * 1024];
    payload[..4].copy_from_slice(b"PK\x03\x04");
    payload
}

fn request() -> DownloadRequest {
    let mut request = DownloadRequest::new(
        "https://assets.example.test/repo/task.zip",
        "repo--task.zip",
    );
    request.destination = DestinationPolicy::Directory;
    request
}

fn bench_download(c: &mut Criterion) {
    let payload = one_mib_payload();
    let runtime = bench_exit(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|err| anyhow::anyhow!("bench runtime: {err}")),
    );
    let dir = std::env::temp_dir().join(format!(
        "braid-m133-bench-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos())
    ));
    bench_exit(std::fs::create_dir_all(&dir).map_err(|err| anyhow::anyhow!("bench dir: {err}")));

    let _guard = runtime.enter();
    c.bench_function("download/1mib_stream_hash_rename", |b| {
        b.iter(|| {
            let manager = DownloadManager::new(FakeSource {
                payload: payload.clone(),
                calls: AtomicUsize::new(0),
            });
            let sub = dir.join("full");
            let _ = runtime
                .block_on(manager.download(&request(), &sub))
                .map_or(0, |receipt| receipt.bytes);
        });
    });
    c.bench_function("download/1mib_resume_half", |b| {
        b.iter_batched(
            || {
                // Simulate the interrupted pass: half the payload in .part.
                let sub = dir.join("resume");
                bench_exit(
                    std::fs::create_dir_all(&sub)
                        .map_err(|err| anyhow::anyhow!("resume dir: {err}")),
                );
                let part = sub.join(format!("repo--task.zip{RESUMABLE_PART_SUFFIX}"));
                bench_exit(
                    std::fs::write(&part, &payload[..payload.len() / 2])
                        .map_err(|err| anyhow::anyhow!("part seed: {err}")),
                );
                sub
            },
            |sub| {
                let manager = DownloadManager::new(FakeSource {
                    payload: payload.clone(),
                    calls: AtomicUsize::new(0),
                });
                let _ = runtime
                    .block_on(manager.download(&request(), &sub))
                    .map_or(0, |receipt| receipt.bytes);
            },
            criterion::BatchSize::SmallInput,
        );
    });
    std::fs::remove_dir_all(&dir).unwrap_or(());
}

criterion_group!(benches, bench_download);
criterion_main!(benches);
