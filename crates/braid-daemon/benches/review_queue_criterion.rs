//! The M159 queue benches (`docs/milestones/M159.md`): the T1 ordering
//! and the derived list join at triage scale, over the real store seams
//! (the M24 discipline — deterministic fixtures, no network; a bench
//! never panics — the setup skips on failure).
//!
//! Run: `cargo bench -p braid-daemon --bench review_queue_criterion`.

use braid_daemon::review_queue_wire::{QueueInputs, handle_queue_list};
use braid_model::artifact::{ArtifactKind, ArtifactOrigin};
use braid_model::review_queue::{CiSignal, ReviewQueueItem};
use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::{BraidStore, InMemoryStore, StoredArtifactApply};
use criterion::{criterion_group, criterion_main};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

/// The T1 ordering key at scale (the pure model function the list, the
/// batch and the "next" flow share).
fn bench_ordering(c: &mut criterion::Criterion) {
    let items: Vec<ReviewQueueItem> = (0..500)
        .map(|index| ReviewQueueItem {
            artifact_id: format!("art-{index:04}"),
            name: format!("capture-{index}.zip"),
            kind: ArtifactKind::Archive,
            state: braid_model::artifact::ArtifactState::Received,
            repo: Some("demo".to_string()),
            branch: None,
            review_status: None,
            safety_verdict: braid_model::artifact::SafetyVerdict::Clean,
            created_at_ms: 1_760_000_000_000 + u64::try_from(index).unwrap_or(0),
            focused: index % 2 == 0,
            ci: if index % 3 == 0 {
                CiSignal::Failing
            } else {
                CiSignal::Unknown
            },
        })
        .collect();
    c.bench_function("m159_ordering_key_500", |b| {
        b.iter(|| {
            let mut queue = std::hint::black_box(items.clone());
            queue.sort_by_key(ReviewQueueItem::ordering_key);
            std::hint::black_box(queue.len())
        });
    });
}

/// The derived list join at scale: 200 artifacts, applied rows included,
/// the T1 order computed over the real store reads (INV-01: the handler
/// already runs the join inside `spawn_blocking`).
fn bench_list(c: &mut criterion::Criterion) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let mut group = c.benchmark_group("m159_queue_list");
    let run = |group: &mut criterion::BenchmarkGroup<_>| {
        let Ok(runtime) = runtime else { return };
        // A bench never panics: skip on setup failure.
        let Ok(tmp) = tempfile::tempdir() else {
            return;
        };
        let cas_root = tmp.path().join("cas");
        let service = match ArtifactService::new(
            &cas_root,
            Arc::new(Mutex::new(
                Box::new(InMemoryStore::new()) as Box<dyn BraidStore>
            )),
            None,
            Arc::new(NoopOpener),
        ) {
            Ok(service) => Arc::new(service),
            Err(_) => return,
        };
        for index in 0..200u32 {
            let name = format!("capture-{index}.zip");
            let request = IngestRequest {
                name,
                kind: ArtifactKind::Archive,
                bytes: vec![b'P', b'K', 0x03, 0x04, 0, 0, 0, 0],
                session: Some("bench".to_string()),
                platform: "bench".to_string(),
                url: None,
                repo: Some("/work/demo".to_string()),
                worktree: None,
                origin: ArtifactOrigin::Adapter,
            };
            if let Ok(ingested) = service.ingest(&request)
                && index % 10 == 0
            {
                let mapping = StoredArtifactApply {
                    artifact_id: ingested.id.clone(),
                    repo: "/work/demo".to_string(),
                    branch: format!("braid/bench/{index}"),
                    worktree: "/work/demo".to_string(),
                    base_sha: String::new(),
                    head_sha: String::new(),
                    mode: "overlay".to_string(),
                    applied_ms: 1_760_000_000_000,
                };
                let _ = service.mark_applied(&mapping);
            }
        }
        let inputs = QueueInputs {
            focused_repos: BTreeSet::from(["/work/demo".to_string()]),
            ci_by_repo: BTreeMap::from([("/work/demo".to_string(), CiSignal::Failing)]),
        };
        let params = braid_proto::v2::QueueListParams { limit: Some(200) };
        group.bench_function("list_200_rows", |b| {
            b.iter(|| {
                let listed = runtime.block_on(handle_queue_list(&service, &inputs, &params));
                let measured = std::hint::black_box(listed.map(|result| result.items.len()));
                measured.is_ok()
            });
        });
    };
    run(&mut group);
    group.finish();
}

criterion_group!(review_queue_benches, bench_ordering, bench_list);
criterion_main!(review_queue_benches);
