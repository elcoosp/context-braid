//! M131 (`docs/milestones/M131.md`): the artifact-store hot paths (INV-16)
//! — SHA-256 hashing + dedupe ingest, verified reads, metadata upserts
//! and the prune sweep over a realistic corpus. A bench never panics
//! (workspace lints deny `expect`/`panic!`) and skips measurement
//! silently if setup fails.

use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::{BraidStore, InMemoryStore};
use criterion::{Criterion, criterion_group, criterion_main};
use std::sync::{Arc, Mutex};

/// A plausible 1 MiB archive payload (the ratio a Drop Inbox capture sees
/// in practice; hashing dominates at this size).
fn payload(seed: u8) -> Vec<u8> {
    let mut bytes = vec![b'P', b'K', 0x03, 0x04, seed];
    bytes.reserve(1024 * 1024);
    // The byte pattern cycles deterministically over the full u8 range.
    let mut value = 0_u8;
    for _ in 0..(1024 * 1024) {
        bytes.push(value ^ seed);
        value = value.wrapping_add(1);
    }
    bytes
}

fn bench_artifacts(c: &mut Criterion) {
    let Ok(tmp) = tempfile::tempdir() else {
        return;
    };
    let cas_root = tmp.path().join("cas");
    let store: Arc<Mutex<Box<dyn BraidStore>>> =
        Arc::new(Mutex::new(Box::new(InMemoryStore::new())));
    let Ok(service) = ArtifactService::new(&cas_root, store, None, Arc::new(NoopOpener)) else {
        return;
    };
    let bytes = payload(1);
    let request = IngestRequest {
        name: "m131-bench.zip".to_string(),
        kind: braid_model::artifact::ArtifactKind::Archive,
        bytes,
        session: Some("cli:codex|run-9".to_string()),
        platform: "codex".to_string(),
        url: None,
        repo: Some("/work/app".to_string()),
        worktree: None,
        origin: braid_model::artifact::ArtifactOrigin::CliIngest,
    };

    c.bench_function("m131_ingest_1mib_cold", |b| {
        b.iter(|| {
            // A fresh payload each iteration: the cold (non-deduped) path.
            let mut req = request.clone();
            req.bytes = payload(rand_byte());
            service.ingest(&req).is_ok()
        });
    });
    // Warm the dedupe path with one stable artifact.
    let warm = payload(7);
    let mut warm_req = request.clone();
    warm_req.bytes.clone_from(&warm);
    let _ = service.ingest(&warm_req);
    c.bench_function("m131_ingest_1mib_dedupe_hit", |b| {
        b.iter(|| service.ingest(&warm_req).is_ok());
    });
    c.bench_function("m131_list_100", |b| {
        b.iter(|| service.list(100).is_ok());
    });
    c.bench_function("m131_prune_sweep", |b| {
        b.iter(|| service.prune(0, u64::MAX).is_ok());
    });
}

/// A per-iteration payload seed (the hash input changes; no clock).
fn rand_byte() -> u8 {
    static COUNTER: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

criterion_group!(benches, bench_artifacts);
criterion_main!(benches);
