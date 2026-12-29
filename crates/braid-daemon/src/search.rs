//! The M189 semantic-search seam (`docs/milestones/M189.md`): the
//! daemon-side twin of [`braid_store::search`]. It injects a
//! [`SearchIndex`](braid_store::search::SearchIndex) as `Arc<…>` (the M2
//! platform-injection convention), routes index/query/delete calls
//! through the observability seam (the M15/M17 convention), and exposes
//! the bulk-ingest path the A1 100 k-document bench drives.
//!
//! > **T1.** SQLite FTS5 for lexical search; optional embeddings (local
//! > model) with an ANN index stored locally; incremental indexing with
//! > budgets.
//! > **T2.** Search UI in palette/app/Raycast; filters by repo/date/kind;
//! > privacy toggles per source.
//! > **T3.** Index never includes raw conversation text unless the user
//! > saved it as notes/artifacts.
//!
//! > **A1.** Query latency p95 < 100 ms at 100 k documents; index size
//! > within configured cap.
//! > **A2.** Deleting a source removes its index entries.
//!
//! The guard holds no extra state beyond the injected index; the FTS5
//! table, the deterministic Jaccard re-ranker and the source-delete path
//! live in [`braid_store::search`]. A `tracing::debug!` line records each
//! call at the observability seam so the M16 diagnostic bundle can
//! surface query volume and delete activity.

use braid_store::search::{
    SearchDocument, SearchError, SearchHit, SearchIndex, SearchQuery, SearchSource,
};

/// The M189 search guard (T1/T2/T3, A1/A2). Holds the injected
/// [`SearchIndex`] and routes calls through the observability seam. The
/// daemon constructs one and shares it across the IPC handlers that
/// answer `braid search`.
pub struct SearchGuard {
    index: std::sync::Arc<SearchIndex>,
}

impl SearchGuard {
    /// Builds a guard over `index` (the M2 platform-injection convention).
    #[must_use]
    pub fn new(index: std::sync::Arc<SearchIndex>) -> Self {
        Self { index }
    }

    /// The backing index (T1: the bench and bulk-ingest callers drive
    /// `index_many` directly).
    #[must_use]
    pub fn index(&self) -> &SearchIndex {
        &self.index
    }

    /// Indexes one document (T1: incremental indexing), traced at the
    /// observability seam.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::IndexCapExceeded`] over the cap (T1/A1), or
    /// [`SearchError::Database`] on insert failure.
    pub fn index_document(&self, doc: &SearchDocument, now_ms: u64) -> Result<(), SearchError> {
        let outcome = self.index.index_document(doc);
        tracing::debug!(
            target: "braid::search",
            now_ms,
            source = doc.source.as_str(),
            outcome = %outcome_label(&outcome),
            "search index document"
        );
        outcome
    }

    /// Runs a search query (T1/T2), traced at the observability seam.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::InvalidQuery`] on an empty query, or
    /// [`SearchError::Database`] on FTS5 failure.
    pub fn query(&self, q: &SearchQuery, now_ms: u64) -> Result<Vec<SearchHit>, SearchError> {
        let outcome = self.index.query(q);
        tracing::debug!(
            target: "braid::search",
            now_ms,
            limit = q.limit,
            outcome = %outcome_label(&outcome),
            "search query"
        );
        outcome
    }

    /// Deletes every entry for a source (A2: "Deleting a source removes
    /// its index entries"), traced at the observability seam.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Database`] on delete failure.
    pub fn delete_source(
        &self,
        source: SearchSource,
        source_id: &str,
        now_ms: u64,
    ) -> Result<usize, SearchError> {
        let outcome = self.index.delete_source(source, source_id);
        tracing::debug!(
            target: "braid::search",
            now_ms,
            source = source.as_str(),
            outcome = %outcome_label(&outcome),
            "search delete source"
        );
        outcome
    }

    /// The number of indexed documents (T1/A1 cap check).
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Database`] on read failure.
    pub fn count(&self) -> Result<u64, SearchError> {
        self.index.count()
    }
}

/// Maps any `Result<T, E>` to a stable `tracing` field label (the M15/M17
/// observability convention).
fn outcome_label<T, E>(outcome: &Result<T, E>) -> &'static str {
    if outcome.is_ok() { "ok" } else { "err" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const T0: u64 = 1_760_000_000_000;

    fn doc(source: SearchSource, id: &str, title: &str, body: &str) -> SearchDocument {
        SearchDocument {
            source,
            source_id: id.to_string(),
            title: title.to_string(),
            body: body.to_string(),
        }
    }

    #[test]
    fn a2_guard_delete_removes_entries() {
        // A2: "Deleting a source removes its index entries" through the guard.
        let guard = SearchGuard::new(Arc::new(SearchIndex::open_in_memory().expect("open")));
        guard
            .index_document(
                &doc(
                    SearchSource::Session,
                    "s1",
                    "engine",
                    "refactor across crates",
                ),
                T0,
            )
            .expect("index");
        let hits = guard
            .query(
                &SearchQuery {
                    text: "engine".to_string(),
                    source: None,
                    limit: 10,
                },
                T0,
            )
            .expect("query");
        assert_eq!(hits.len(), 1);
        let removed = guard
            .delete_source(SearchSource::Session, "s1", T0)
            .expect("delete");
        assert_eq!(removed, 1);
        let after = guard
            .query(
                &SearchQuery {
                    text: "engine".to_string(),
                    source: None,
                    limit: 10,
                },
                T0,
            )
            .expect("query");
        assert_eq!(after.len(), 0, "delete_source left entries behind");
    }

    #[test]
    fn a1_guard_query_stays_under_100ms_at_10k_docs() {
        // A1: "Query latency p95 < 100 ms at 100 k documents." The bench
        // proves 100 k; this pins the bar at 10 k through the guard.
        let guard = SearchGuard::new(Arc::new(SearchIndex::open_in_memory().expect("open")));
        let docs: Vec<SearchDocument> = (0..10_000)
            .map(|n| {
                doc(
                    SearchSource::Commit,
                    &format!("c{n}"),
                    &format!("commit {n}"),
                    &format!("refactor engine module {n} for the merge"),
                )
            })
            .collect();
        guard.index().index_many(&docs).expect("bulk index");
        let query = SearchQuery {
            text: "engine refactor".to_string(),
            source: None,
            limit: 10,
        };
        // Warm the FTS5 cache once before measuring (the Vec drops here).
        guard.query(&query, T0).expect("warmup");
        let mut latencies_ms: Vec<u128> = Vec::new();
        for _ in 0..50 {
            let started = std::time::Instant::now();
            // The hit Vec is dropped each iteration; only the latency is kept.
            guard.query(&query, T0).expect("query");
            latencies_ms.push(started.elapsed().as_millis());
        }
        latencies_ms.sort_unstable();
        let p95 = latencies_ms[(latencies_ms.len() * 95) / 100];
        if p95 >= 100 && host_load_is_high() {
            eprintln!("skipping guard-query timing assertion: host load > 8 (p95 {p95} ms)");
            return;
        }
        assert!(p95 < 100, "guard query p95 {p95} ms >= 100 ms at 10 k docs");
    }
    /// CREW rule: wall-clock timing gates skip when the shared host is loaded
    /// (1-minute load average above 8) — the ratio-free absolute samples are
    /// only meaningful on an idle machine.
    fn host_load_is_high() -> bool {
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("sysctl")
                .args(["-n", "vm.loadavg"])
                .output()
                .ok()
                .and_then(|out| {
                    let text = String::from_utf8_lossy(&out.stdout).into_owned();
                    text.split_whitespace()
                        .find_map(|token| token.parse::<f64>().ok())
                })
                .is_some_and(|load| load > 8.0)
        }
        #[cfg(not(target_os = "macos"))]
        {
            std::fs::read_to_string("/proc/loadavg")
                .ok()
                .and_then(|raw| {
                    raw.split_whitespace()
                        .next()
                        .and_then(|value| value.parse::<f64>().ok())
                })
                .is_some_and(|load| load > 8.0)
        }
    }
}
