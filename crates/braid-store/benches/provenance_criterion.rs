//! M195 (`docs/milestones/M195.md`) — the provenance ledger's record +
//! query cost per row (INV-16): a 1 000-row ledger, a repo-scoped query
//! and a re-link sweep.

#![forbid(unsafe_code)]

use braid_store::InMemoryStore;
use braid_store::store::{BraidStore, ProvenanceQuery, ProvenanceRelink, StoredProvenance};
use criterion::{Criterion, criterion_group, criterion_main};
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
            let rows = store.provenance_entries(&query).expect("the query reads");
            black_box(rows.len())
        })
    });
}

criterion_group!(benches, bench_record_and_query, bench_relink);
criterion_main!(benches);
