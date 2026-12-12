//! Criterion bench for the M189 semantic-search seam
//! (`docs/milestones/M189.md`): the query hot path at 100 k documents
//! (A1: "Query latency p95 < 100 ms at 100 k documents"). Runs with
//! `cargo bench -p braid-daemon --bench search_criterion`.

use braid_daemon::search::SearchGuard;
use braid_store::search::{SearchDocument, SearchIndex, SearchQuery, SearchSource};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::sync::Arc;

const T0: u64 = 1_760_000_000_000;
const DOC_COUNT: usize = 100_000;

/// Builds the 100 k-document corpus (A1 scale) and indexes it once.
/// Returns `None` (and skips the bench) if the in-memory index could
/// not be built — benches are non-test targets, so the setup stays
/// panic- and `expect`-free (the M0 gate convention).
fn build_guard() -> Option<SearchGuard> {
    let guard = SearchGuard::new(Arc::new(SearchIndex::open_in_memory().ok()?));
    let docs: Vec<SearchDocument> = (0..DOC_COUNT)
        .map(|n| {
            let turn = n % 7;
            SearchDocument {
                source: if n.is_multiple_of(3) {
                    SearchSource::Session
                } else {
                    SearchSource::Commit
                },
                source_id: format!("id-{n}"),
                title: format!("engine refactor {n}"),
                body: format!("refactor engine module {n} with turn {turn} for the merge"),
            }
        })
        .collect();
    let indexed = guard.index().index_many(&docs).ok()?;
    assert_eq!(indexed, DOC_COUNT, "indexed the full 100 k corpus");
    Some(guard)
}

fn bench_query_match_100k(c: &mut Criterion) {
    // A1: the common path — a query that matches many docs, re-ranked by
    // the Jaccard semantic score, top-10.
    let Some(guard) = build_guard() else {
        return;
    };
    let query = SearchQuery {
        text: "engine refactor".to_string(),
        source: None,
        limit: 10,
    };
    c.bench_function("search/query_match_100k", |b| {
        b.iter(|| {
            // `.is_ok()` consumes the `#[must_use]` `Result`; the hits vec
            // is dropped inside the closure.
            black_box(guard.query(black_box(&query), black_box(T0)).is_ok());
        });
    });
}

fn bench_query_filtered_100k(c: &mut Criterion) {
    // A1/T2: a source-filtered query narrows the FTS5 scan before the
    // re-rank.
    let Some(guard) = build_guard() else {
        return;
    };
    let query = SearchQuery {
        text: "engine merge".to_string(),
        source: Some(SearchSource::Commit),
        limit: 10,
    };
    c.bench_function("search/query_filtered_100k", |b| {
        b.iter(|| {
            black_box(guard.query(black_box(&query), black_box(T0)).is_ok());
        });
    });
}

criterion_group!(benches, bench_query_match_100k, bench_query_filtered_100k);
criterion_main!(benches);
