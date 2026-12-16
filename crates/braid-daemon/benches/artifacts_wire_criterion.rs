//! Criterion `artifact.*` wire bench (M132, `docs/milestones/M132.md`): the
//! catalogue reads and the discard over a seeded M131 service — the cost a
//! local client pays per catalogue call. The INV-13 page bound stays
//! O(page); the handler pass must stay negligible against the store.
//! Runs with `cargo bench -p braid-daemon --bench artifacts_wire_criterion`.

use braid_daemon::artifacts_wire::{
    handle_artifact_discard, handle_artifact_get, handle_artifact_list,
};
use braid_proto::v2::{ArtifactDiscardParams, ArtifactGetParams, ArtifactListParams};
use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::{BraidStore, InMemoryStore};
use criterion::{Criterion, criterion_group, criterion_main};
use std::sync::{Arc, Mutex};
use tokio::runtime::Runtime;

/// A plausible ZIP header + deterministic payload (the CAS hashes bytes;
/// the archive format is M134's job).
fn zip_bytes(seed: u8) -> Vec<u8> {
    let mut bytes = vec![b'P', b'K', 0x03, 0x04, seed];
    bytes.extend(std::iter::repeat_n(seed, 1024));
    bytes
}

/// Seeds `count` artifacts into a temp-rooted service (the page the bench
/// reads; the CAS root is the tempdir's only side effect).
fn seeded_service(count: usize) -> (Arc<ArtifactService>, Vec<String>) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let cas_root = tmp.path().join("cas");
    std::mem::forget(tmp);
    let service = Arc::new(
        ArtifactService::new(
            &cas_root,
            Arc::new(Mutex::new(
                Box::new(InMemoryStore::new()) as Box<dyn BraidStore>
            )),
            None,
            Arc::new(NoopOpener),
        )
        .expect("service builds"),
    );
    let mut ids = Vec::with_capacity(count);
    for seed in 0..count {
        let ingested = service
            .ingest(&IngestRequest {
                name: format!("build-{seed}.zip"),
                kind: braid_model::artifact::ArtifactKind::Archive,
                bytes: zip_bytes(u8::try_from(seed % 251).unwrap_or(1)),
                session: Some("sess-bench".to_string()),
                platform: "zai".to_string(),
                url: Some(format!("https://chat.z.ai/api/files/build-{seed}.zip")),
                repo: None,
                worktree: None,
                origin: braid_model::artifact::ArtifactOrigin::Adapter,
            })
            .expect("seed ingest");
        ids.push(ingested.id);
    }
    (service, ids)
}

fn bench_artifacts_wire(c: &mut Criterion) {
    let runtime = Runtime::new().expect("bench runtime");
    let page = 50;
    let (service, ids) = seeded_service(page);
    let first_id = ids[0].clone();

    // The catalogue read (INV-13 page bound): the cost a local client pays
    // for one `artifact.list` page over the seeded store.
    c.bench_function("artifacts_wire/list_50", |b| {
        b.iter(|| {
            let result = runtime
                .block_on(handle_artifact_list(
                    &service,
                    &ArtifactListParams { limit: Some(50) },
                ))
                .expect("list");
            assert_eq!(result.artifacts.len(), page);
        });
    });

    // The single read: one document by id (the honest-null path costs the
    // same probe, so only the hit path is benched).
    c.bench_function("artifacts_wire/get_hit", |b| {
        b.iter(|| {
            let result = runtime
                .block_on(handle_artifact_get(
                    &service,
                    &ArtifactGetParams {
                        id: first_id.clone(),
                    },
                ))
                .expect("get");
            assert!(result.artifact.is_some());
        });
    });

    // The user action over a fresh id each pass (the state move is a real
    // write; re-discarding one id would bench the memoized no-op).
    c.bench_function("artifacts_wire/discard_first_pass", |b| {
        b.iter(|| {
            let (svc, all_ids) = seeded_service(4);
            let result = runtime
                .block_on(handle_artifact_discard(
                    &svc,
                    &ArtifactDiscardParams {
                        id: all_ids[0].clone(),
                    },
                ))
                .expect("discard");
            assert!(result.discarded);
        });
    });
}

criterion_group!(benches, bench_artifacts_wire);
criterion_main!(benches);
