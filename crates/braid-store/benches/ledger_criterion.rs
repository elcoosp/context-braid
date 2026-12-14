//! M144 (`docs/milestones/M144.md`) — the provenance ledger's append +
//! query cost (INV-16): the service records one entry per operation and
//! the cockpit aggregates over the newest rows. A bench never panics
//! (workspace lints deny `expect`/`panic!`).

use braid_store::StoredLedgerEntry;
use braid_store::{BraidStore, InMemoryStore};
use criterion::{Criterion, criterion_group, criterion_main};
use std::sync::{Arc, Mutex};

fn bench_ledger_append_and_query(c: &mut Criterion) {
    c.bench_function("m144_ledger_append_query", |b| {
        b.iter_batched(
            || {
                let store: Arc<Mutex<Box<dyn BraidStore>>> = Arc::new(Mutex::new(Box::new(
                    InMemoryStore::new(),
                )
                    as Box<dyn BraidStore>));
                let entries: Vec<StoredLedgerEntry> = (0..64)
                    .map(|index| StoredLedgerEntry {
                        artifact_id: format!("art-{index}"),
                        operation: "apply".to_string(),
                        detail: "braid/sess/branch".to_string(),
                        base_sha: "1111111".to_string(),
                        result_sha: "2222222".to_string(),
                        worktree: "/wt".to_string(),
                        at_ms: 1_000 + index,
                    })
                    .collect();
                (store, entries)
            },
            |(store, entries)| {
                for entry in &entries {
                    let _ = store.lock().map(|guard| guard.record_ledger_entry(entry));
                }
                let _ = store.lock().map(|guard| guard.ledger_entries(64));
            },
            criterion::BatchSize::SmallInput,
        );
    });
}

criterion_group!(ledger_benches, bench_ledger_append_and_query);
criterion_main!(ledger_benches);
