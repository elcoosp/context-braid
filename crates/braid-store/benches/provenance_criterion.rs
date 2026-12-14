//! M195 (`docs/milestones/M195.md`) — the provenance ledger's record +
//! query cost per row (INV-16): a 1 000-row ledger, a repo-scoped query
//! and a re-link sweep.

#![forbid(unsafe_code)]

use braid_store::InMemoryStore;
use braid_store::store::{BraidStore, ProvenanceQuery, ProvenanceRelink, StoredProvenance};
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use std::hint::black_box;

fn seeded(rows: usize) -> InMemoryStore {
    let store = InMemoryStore::new();
    for index in 0..rows {
        let _ = store.record_provenance(&StoredProvenance {
            artifact_id: format!("art-{index}"),
            commit_sha: format!("{index:040}"),
            patch_id: format!("pid-{index}"),
            repo: format!("/repos/{}", index % 8),
            platform: "zai".to_string(),
            session_id: format!("conv-{index}"),
            trailer: String::new(),
            at_ms: u64::try_from(index).unwrap_or(0),
        });
    }
    store
}

/// The re-link sweep input: one row per stored ledger entry, each moving to
/// a rewritten commit sha (the T3 rebase path).
fn relink_updates(rows: usize) -> Vec<ProvenanceRelink> {
    (0..rows)
        .map(|index| ProvenanceRelink {
            artifact_id: format!("art-{index}"),
            patch_id: format!("pid-{index}"),
            new_commit_sha: format!("{:040}", index + 1),
        })
        .collect()
}

fn bench_record_and_query(c: &mut Criterion) {
    c.bench_function("m195_provenance_record_query_1000", |b| {
        b.iter(|| {
            let store = seeded(1_000);
            let query = ProvenanceQuery {
                repo: Some("/repos/3".to_string()),
                since_ms: None,
                until_ms: None,
                limit: 100,
            };
            let read = store.provenance_entries(&query).unwrap_or_default();
            black_box(read.len())
        });
    });
}

fn bench_relink(c: &mut Criterion) {
    c.bench_function("m195_provenance_relink_1000", |b| {
        b.iter_batched(
            || (seeded(1_000), relink_updates(1_000)),
            |(store, updates)| {
                let moved = store.relink_provenance(&updates).unwrap_or_default();
                black_box(moved)
            },
            BatchSize::SmallInput,
        );
    });
}

criterion_group!(benches, bench_record_and_query, bench_relink);
criterion_main!(benches);
