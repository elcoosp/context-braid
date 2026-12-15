//! Criterion zip-fetch bench (M48 T3, `docs/milestones/M48.md`): the
//! daemon-assisted fetch path — the pure gate (URL parse + registry
//! allow-list) and the full service pass (gate → ledger → the M133
//! DownloadManager pipeline) over the in-memory fake source. The INV-10
//! validation stays O(field); the gate must stay negligible against the
//! transport. Runs with `cargo bench -p braid-daemon --bench
//! zip_fetch_criterion`.

use braid_daemon::download::{HttpSource, HttpTransfer};
use braid_daemon::zip_fetch::{ZipFetchLedger, ZipFetchService, evaluate_zip_fetch};
use braid_proto::v2::ZipFetchParams;
use criterion::{Criterion, criterion_group, criterion_main};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::runtime::Runtime;
use tokio::sync::Mutex as AsyncMutex;

/// A scripted source serving `payload` in 32 KiB chunks (no network).
struct FakeSource {
    payload: Vec<u8>,
}

#[async_trait::async_trait]
impl HttpSource for FakeSource {
    async fn open(
        &self,
        _url: &str,
        _headers: &[(String, String)],
        _range_start: Option<u64>,
    ) -> anyhow::Result<(u16, Box<dyn HttpTransfer + Send>)> {
        let transfer = FakeTransfer {
            chunks: self.payload.chunks(32 * 1024).map(<[u8]>::to_vec).collect(),
            content_length: Some(self.payload.len() as u64),
            accepts_ranges: true,
        };
        Ok((200, Box::new(transfer)))
    }
}

struct FakeTransfer {
    chunks: Vec<Vec<u8>>,
    content_length: Option<u64>,
    accepts_ranges: bool,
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
        self.content_length
    }
    fn accepts_ranges(&self) -> bool {
        self.accepts_ranges
    }
}

fn params() -> ZipFetchParams {
    ZipFetchParams {
        url: "https://chat.z.ai/api/v1/files/report.zip".into(),
        platform_id: "zai".into(),
        conversation_id: "c7f3b2a9d8e4".into(),
        artifact_id: "https://chat.z.ai/api/v1/files/report.zip".into(),
        profile_id: braid_proto::DEFAULT_PROFILE_ID.into(),
    }
}

/// A real archive fixture (the M134 inspection gate demands a valid
/// central directory).
fn zip_bytes() -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    let mut writer = zip::ZipWriter::new(&mut buffer);
    writer
        .start_file("report.txt", zip::write::SimpleFileOptions::default())
        .expect("fixture entry");
    std::io::Write::write_all(&mut writer, &[0u8; 64 * 1024]).expect("fixture payload");
    writer.finish().expect("fixture archive");
    buffer.into_inner()
}

fn bench_zip_fetch(c: &mut Criterion) {
    let request = params();

    // The gate hot path (INV-10): every request pays it before policy.
    c.bench_function("zip_fetch/gate_allowed", |b| {
        b.iter(|| {
            let _ = evaluate_zip_fetch(&request, true).expect("gate");
        })
    });
    c.bench_function("zip_fetch/gate_consent_off", |b| {
        b.iter(|| {
            let _ = evaluate_zip_fetch(&request, false).expect("gate");
        })
    });

    // The full service pass (gate → ledger → download → receipt) over the
    // fake source: the pipeline cost without any network.
    let runtime = Runtime::new().expect("bench runtime");
    let payload = zip_bytes();
    let dir = std::env::temp_dir().join(format!("braid-m48-bench-{}", std::process::id()));
    let source = Arc::new(FakeSource {
        payload: payload.clone(),
    });
    // A fresh ledger per pass: every iteration exercises the full pipeline
    // (gate → exactly-once check → download → receipt), not the memoized
    // `AlreadyFetched` decline.
    c.bench_function("zip_fetch/service_64k", |b| {
        b.iter(|| {
            let service = ZipFetchService::new(
                Arc::clone(&source),
                dir.clone(),
                Arc::new(Mutex::new(ZipFetchLedger::default())),
            )
            .expect("service builds");
            runtime
                .block_on(service.fetch(&request, true))
                .expect("fetch")
        })
    });
    let _ = std::fs::remove_dir_all(dir);
}

criterion_group!(benches, bench_zip_fetch);
criterion_main!(benches);
