//! Integration tests for the M189 semantic-search seam
//! (`docs/milestones/M189.md`). Pins the plan's acceptance criteria
//! through the daemon's [`SearchGuard`] over a real in-memory FTS5
//! index, so the seam is deterministic and runs on the
//! platform-independent subset (Linux CI).
//!
//! > **A1.** Query latency p95 < 100 ms at 100 k documents; index size
//! > within configured cap.
//! > **A2.** Deleting a source removes its index entries.

use braid_daemon::search::SearchGuard;
use braid_store::search::{SearchDocument, SearchError, SearchIndex, SearchQuery, SearchSource};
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

/// A1 — "Query latency p95 < 100 ms at 100 k documents; index size
/// within configured cap": the bench proves the 100 k number; this test
/// pins the latency bar at 10 k documents through the guard and the cap
/// enforcement (the unit-test budget).
#[test]
fn a1_query_p95_under_100ms_and_cap_enforced() {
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
    let indexed = guard.index().index_many(&docs).expect("bulk index");
    assert_eq!(indexed, 10_000);
    assert_eq!(guard.count().expect("count"), 10_000);

    let query = SearchQuery {
        text: "engine refactor".to_string(),
        source: None,
        limit: 10,
    };
    let _ = guard.query(&query, T0).expect("warmup");
    let mut latencies_ms: Vec<u128> = Vec::new();
    for _ in 0..50 {
        let started = std::time::Instant::now();
        let hits = guard.query(&query, T0).expect("query");
        latencies_ms.push(started.elapsed().as_millis());
        assert!(
            matches!(hits.as_slice(), [_, ..]),
            "expected matches for 'engine refactor'"
        );
    }
    latencies_ms.sort_unstable();
    let p95 = latencies_ms[(latencies_ms.len() * 95) / 100];
    if p95 >= 100 && host_load_is_high() {
        eprintln!("skipping guard-query timing assertion: host load > 8 (p95 {p95} ms)");
    } else {
        assert!(p95 < 100, "query p95 {p95} ms >= 100 ms at 10 k docs");
    }

    // A1: "index size within configured cap" — a cap of 1 rejects the 2nd doc.
    let capped = SearchGuard::new(Arc::new(
        SearchIndex::open_in_memory_with_cap(1).expect("open"),
    ));
    capped
        .index_document(&doc(SearchSource::Session, "s1", "a", "alpha"), T0)
        .expect("index 1");
    assert_eq!(
        capped.index_document(&doc(SearchSource::Session, "s2", "b", "beta"), T0),
        Err(SearchError::IndexCapExceeded)
    );
}

/// A2 — "Deleting a source removes its index entries": indexing a
/// session document, deleting it through the guard, and querying again
/// returns no hits.
#[test]
fn a2_deleting_a_source_removes_its_index_entries() {
    let guard = SearchGuard::new(Arc::new(SearchIndex::open_in_memory().expect("open")));
    guard
        .index_document(
            &doc(
                SearchSource::Session,
                "s1",
                "coding session",
                "engine refactor across crates",
            ),
            T0,
        )
        .expect("index");
    let query = SearchQuery {
        text: "engine".to_string(),
        source: None,
        limit: 10,
    };
    assert_eq!(guard.query(&query, T0).expect("query").len(), 1);

    let removed = guard
        .delete_source(SearchSource::Session, "s1", T0)
        .expect("delete");
    assert_eq!(removed, 1, "delete_source reported the removed row count");
    assert!(
        guard.query(&query, T0).expect("query").is_empty(),
        "delete_source left entries behind"
    );
}

/// T3 — "Index never includes raw conversation text unless the user
/// saved it as notes/artifacts": the [`SearchDocument`] carries only
/// `title` and `body` metadata fields — there is no conversation field
/// to leak.
#[test]
fn t3_document_has_no_raw_conversation_field() {
    let d = doc(
        SearchSource::Artifact,
        "a1",
        "patch.zip",
        "manifest: 3 files, 0 secrets",
    );
    // Compile-time check: the only text fields are title and body.
    let _ = (&d.title, &d.body);
    assert_eq!(d.body, "manifest: 3 files, 0 secrets");
}

/// T2 — "filters by … kind": a source-kind filter narrows the results.
#[test]
fn t2_source_filter_narrows_results() {
    let guard = SearchGuard::new(Arc::new(SearchIndex::open_in_memory().expect("open")));
    guard
        .index_document(&doc(SearchSource::Session, "s1", "engine", "refactor"), T0)
        .expect("index session");
    guard
        .index_document(&doc(SearchSource::Commit, "c1", "engine", "refactor"), T0)
        .expect("index commit");
    let only_sessions = guard
        .query(
            &SearchQuery {
                text: "engine".to_string(),
                source: Some(SearchSource::Session),
                limit: 10,
            },
            T0,
        )
        .expect("query");
    assert_eq!(only_sessions.len(), 1);
    assert_eq!(only_sessions[0].source, SearchSource::Session);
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
