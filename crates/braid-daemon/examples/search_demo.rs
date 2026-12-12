//! M189 demo (`docs/milestones/M189.md`): drives the semantic-search seam
//! over an in-memory FTS5 index — indexes a session, an artifact and a
//! commit, queries across them, filters by source kind, then deletes a
//! source and shows A2 (its entries are gone).
//!
//! ```sh
//! cargo run -p braid-daemon --example search_demo
//! ```

use braid_daemon::search::SearchGuard;
use braid_store::search::{SearchDocument, SearchIndex, SearchQuery, SearchSource};
use std::error::Error;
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

fn main() -> Result<(), Box<dyn Error>> {
    let guard = SearchGuard::new(Arc::new(SearchIndex::open_in_memory()?));

    println!("M189 semantic search (FTS5 + Jaccard re-rank)\n");

    // T1: index session metadata, an artifact manifest and a commit subject.
    guard.index_document(
        &doc(
            SearchSource::Session,
            "s1",
            "coding session",
            "engine refactor across crates for the merge",
        ),
        T0,
    )?;
    guard.index_document(
        &doc(
            SearchSource::Artifact,
            "a1",
            "patch.zip",
            "manifest: engine module, 3 files",
        ),
        T0,
    )?;
    guard.index_document(
        &doc(
            SearchSource::Commit,
            "c1",
            "engine refactor",
            "merge the engine module",
        ),
        T0,
    )?;

    let query = SearchQuery {
        text: "engine refactor".to_string(),
        source: None,
        limit: 5,
    };
    println!("query {:?} →", query.text);
    for hit in guard.query(&query, T0)? {
        println!(
            "  [{:>8} {:<6} score={:.2}] {} — {}",
            hit.source.as_str(),
            hit.source_id,
            hit.score,
            hit.title,
            hit.snippet
        );
    }

    // T2: filter by source kind.
    let only_commits = SearchQuery {
        text: "engine".to_string(),
        source: Some(SearchSource::Commit),
        limit: 5,
    };
    let hits = guard.query(&only_commits, T0)?;
    println!("\nfilter source=commit → {} hit(s)", hits.len());
    assert!(hits.iter().all(|h| h.source == SearchSource::Commit));

    // A2: deleting a source removes its index entries.
    let removed = guard.delete_source(SearchSource::Session, "s1", T0)?;
    println!("\ndelete_source(session, s1) → removed {removed} row(s)");
    let after = guard.query(&query, T0)?;
    println!(
        "query after delete → {} hit(s) (A2: the session is gone)",
        after.len()
    );
    assert!(after.iter().all(|h| h.source_id != "s1"));
    Ok(())
}
