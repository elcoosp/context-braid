//! The M156 planner bench (INV-16: "Budgets are code"): the pure
//! `plan_cleanup` over a 1k-artifact snapshot — the decision the janitor
//! folds into every pass must stay far below the janitor cadence.
//!
//! ```bash
//! cargo test -p braid-model --bench storage_criterion -- --quick
//! ```

use braid_model::storage_policy::{ArtifactFact, StoragePolicy, UsageSnapshot, plan_cleanup};
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use std::hint::black_box;

fn snapshot(items: usize, now_ms: u64) -> UsageSnapshot {
    let artifacts: Vec<ArtifactFact> = (0..items)
        .map(|index| ArtifactFact {
            id: format!("art-{index:012}"),
            name: format!("capture-{index}.zip"),
            sha256: format!("{index:064x}"),
            size: 1024,
            age_ms: ((index % 90) * 24 * 3600 * 1000) as u64,
            state: if index % 3 == 0 {
                "applied".to_string()
            } else if index % 3 == 1 {
                "discarded".to_string()
            } else {
                "inspected".to_string()
            },
            referenced_by_active_session: index % 7 == 0,
        })
        .collect();
    UsageSnapshot {
        now_ms,
        categories: Vec::new(),
        artifacts,
        orphan_blobs: Vec::new(),
    }
}

fn bench_plan_cleanup(c: &mut Criterion) {
    c.bench_function("storage_plan_1k_items", |b| {
        b.iter_batched(
            || {
                let policy = StoragePolicy {
                    artifacts_keep_days: 30,
                    artifacts_max_total_bytes: 512 * 1024,
                    artifacts_applied_only: true,
                    logs_max_total_bytes: 0,
                    cache_cap_bytes: 0,
                };
                let snapshot = snapshot(1_000, 90 * 24 * 3600 * 1000);
                (policy, snapshot)
            },
            |(policy, snapshot)| black_box(plan_cleanup(black_box(&policy), black_box(&snapshot))),
            BatchSize::SmallInput,
        );
    });
}

criterion_group!(benches, bench_plan_cleanup);
criterion_main!(benches);
