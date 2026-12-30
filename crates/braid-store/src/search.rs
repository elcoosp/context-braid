//! The M189 semantic-search index (`docs/milestones/M189.md`
//! T1/T2/T3): a local SQLite FTS5 full-text index over session
//! metadata, artifact manifests and commit subjects, with a
//! deterministic semantic re-ranker (T1: "optional embeddings (local
//! model)" — the real local-model embedder lands behind the
//! [`SemanticScore`] convention via M188's [`ModelRuntime`]; M189 ships
//! the FTS5 lexical index and a Jaccard semantic booster), incremental
//! indexing with budgets (T1), a source-deletion path (A2), and the
//! T3 privacy bar (the index never carries raw conversation text).
//!
//! > **T1.** SQLite FTS5 for lexical search; optional embeddings (local
//! > model) with an ANN index (sqlite-vec or HNSW) stored locally;
//! > incremental indexing with budgets.
//! > **T2.** Search UI in palette/app/Raycast; filters by repo/date/kind;
//! > privacy toggles per source.
//! > **T3.** Index never includes raw conversation text unless the user
//! > saved it as notes/artifacts.
//!
//! > **A1.** Query latency p95 < 100 ms at 100 k documents; index size
//! > within configured cap.
//! > **A2.** Deleting a source removes its index entries.
//!
//! This module owns its own [`Connection`] and FTS5 table (`search`),
//! separate from the M12 durable store, so the index can be rebuilt from
//! source metadata without touching daemon state. The real on-device
//! embedding model (T1 "local model") is M188's
//! [`ModelRuntime`](braid_model::summarize::ModelRuntime); M189 ships the
//! FTS5 lexical match plus a deterministic Jaccard re-ranker so the
//! semantic path is real (not a stub) today, and a real embedder replaces
//! [`semantic_score`] later behind the same call site.

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;
use std::sync::Mutex;

/// How many FTS5 candidates to fetch before the semantic re-rank (T1:
/// FTS5 narrows, the embedder re-ranks). Keeps the re-rank bounded so A1
/// latency holds at 100 k documents.
const SEMANTIC_EXPAND: u32 = 8;

/// The default per-source document cap (T1: "incremental indexing with
/// budgets"; A1: "index size within configured cap").
const DEFAULT_INDEX_CAP: u64 = 200_000;

/// One searchable source kind (T1: "session metadata, notes, artifact
/// manifests and commits"). The index never carries raw conversation text
/// (T3) — only these metadata/manifest/subject documents. The `note`
/// source is the M152 sanctioned path: a document the user authored
/// themselves, the one conversation-adjacent text T3 allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchSource {
    /// A session-metadata document (T1).
    Session,
    /// An artifact-manifest document (T1).
    Artifact,
    /// A commit-subject document (T1).
    Commit,
    /// A user-authored session note (M152 T3: "unless the user saved it
    /// as notes" — the sanctioned text source).
    Note,
}

impl SearchSource {
    /// The stable wire name (the FTS5 `source_kind` column value).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Artifact => "artifact",
            Self::Commit => "commit",
            Self::Note => "note",
        }
    }

    /// Parses a wire name back into a source kind.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::InvalidSource`] when `value` is not a known
    /// source name.
    pub fn parse(value: &str) -> Result<Self, SearchError> {
        match value {
            "session" => Ok(Self::Session),
            "artifact" => Ok(Self::Artifact),
            "commit" => Ok(Self::Commit),
            "note" => Ok(Self::Note),
            other => Err(SearchError::InvalidSource(other.to_string())),
        }
    }
}

/// One document to index (T1). The `body` is metadata/manifest/subject
/// text the user approved — never raw conversation (T3 / INV-11:
/// untrusted content is data).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchDocument {
    /// The source kind (T1).
    pub source: SearchSource,
    /// The stable source identifier (session id, artifact id, commit sha).
    pub source_id: String,
    /// The title (session title, artifact name, commit subject).
    pub title: String,
    /// The searchable body (metadata/manifest/subject text — T3).
    pub body: String,
}

/// A search query (T2: filters by kind; T1: limit + cap).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchQuery {
    /// The query text (T1: FTS5 MATCH, treated as data — INV-11).
    pub text: String,
    /// An optional source-kind filter (T2: "filters by … kind").
    pub source: Option<SearchSource>,
    /// The maximum hits to return (T1 budget).
    pub limit: u32,
}

/// One search hit (T1/T2). `score` is the semantic similarity (0.0–1.0)
/// from the re-ranker; `snippet` is an excerpt of the body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    /// The source kind (T2).
    pub source: SearchSource,
    /// The source identifier (T2).
    pub source_id: String,
    /// The title (T2).
    pub title: String,
    /// An excerpt of the matched body (T2).
    pub snippet: String,
    /// The semantic similarity (0.0–1.0; T1 re-ranker).
    pub score: f64,
}

/// An error raised by the search index (T1/T3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchError {
    /// A SQLite / FTS5 error (T1).
    Database(String),
    /// The query text was empty or malformed (T3: input is data).
    InvalidQuery(String),
    /// A source-kind wire name was unknown (T1).
    InvalidSource(String),
    /// The index cap would be exceeded (T1/A1 budget).
    IndexCapExceeded,
}

impl fmt::Display for SearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(reason) => write!(f, "search index error: {reason}"),
            Self::InvalidQuery(reason) => write!(f, "invalid search query: {reason}"),
            Self::InvalidSource(reason) => write!(f, "unknown search source: {reason}"),
            Self::IndexCapExceeded => write!(f, "search index cap exceeded"),
        }
    }
}

impl std::error::Error for SearchError {}

impl From<rusqlite::Error> for SearchError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error.to_string())
    }
}

/// The FTS5-backed search index (T1). Owns its own [`Connection`] and
/// `search` virtual table, separate from the M12 durable store, so the
/// index can be rebuilt from source metadata without touching daemon
/// state. Thread-safe via a `Mutex<Connection>` (one writer at a time;
/// reads are fast enough for the A1 latency budget at 100 k docs).
pub struct SearchIndex {
    conn: Mutex<Connection>,
    cap: u64,
}

impl SearchIndex {
    /// Opens an in-memory index (the tests and demo drive this).
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Database`] when the FTS5 table cannot be
    /// created (e.g. FTS5 not compiled into SQLite).
    pub fn open_in_memory() -> Result<Self, SearchError> {
        Self::open_with(Connection::open_in_memory()?, DEFAULT_INDEX_CAP)
    }

    /// Opens (or creates) an on-disk index at `path` (T1: "stored
    /// locally").
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Database`] on open or schema failure.
    pub fn open(path: &Path) -> Result<Self, SearchError> {
        Self::open_with(Connection::open(path)?, DEFAULT_INDEX_CAP)
    }

    /// Opens an in-memory index with a custom document cap (T1 budget;
    /// the A1 test lowers it to assert the cap is enforced).
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Database`] on schema failure.
    pub fn open_in_memory_with_cap(cap: u64) -> Result<Self, SearchError> {
        Self::open_with(Connection::open_in_memory()?, cap)
    }

    fn open_with(conn: Connection, cap: u64) -> Result<Self, SearchError> {
        init_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            cap,
        })
    }

    /// Indexes one document (T1: incremental indexing).
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::IndexCapExceeded`] when the cap would be
    /// exceeded (T1/A1 budget), or [`SearchError::Database`] on insert
    /// failure.
    pub fn index_document(&self, doc: &SearchDocument) -> Result<(), SearchError> {
        if self.count()? >= self.cap {
            return Err(SearchError::IndexCapExceeded);
        }
        let guard = self.lock()?;
        guard.execute(
            "INSERT INTO search(source_kind, source_id, title, body) VALUES(?1, ?2, ?3, ?4)",
            params![doc.source.as_str(), &doc.source_id, &doc.title, &doc.body],
        )?;
        Ok(())
    }

    /// Bulk-indexes an iterator of documents in one transaction (T1:
    /// incremental indexing with budgets; the A1 100 k-doc ingest path).
    /// Skips documents beyond the cap (T1 budget).
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Database`] on insert/commit failure.
    pub fn index_many<'a, I>(&self, docs: I) -> Result<usize, SearchError>
    where
        I: IntoIterator<Item = &'a SearchDocument>,
    {
        let mut guard = self
            .conn
            .lock()
            .map_err(|_| SearchError::Database("index lock poisoned".to_string()))?;
        let tx = guard.transaction()?;
        let indexed = {
            let mut stmt = tx.prepare(
                "INSERT INTO search(source_kind, source_id, title, body) VALUES(?1, ?2, ?3, ?4)",
            )?;
            let mut indexed = 0_usize;
            for doc in docs {
                if u64::try_from(indexed).unwrap_or(0) >= self.cap {
                    break;
                }
                stmt.execute(params![
                    doc.source.as_str(),
                    &doc.source_id,
                    &doc.title,
                    &doc.body
                ])?;
                indexed += 1;
            }
            indexed
        };
        tx.commit()?;
        Ok(indexed)
    }

    /// Runs a search query (T1/T2). FTS5 narrows to `limit * SEMANTIC_EXPAND`
    /// candidates ordered by BM25 rank, then the deterministic Jaccard
    /// re-ranker (T1: the embedder seam) re-sorts by semantic similarity
    /// and returns the top `limit` hits.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::InvalidQuery`] when the text is empty, or
    /// [`SearchError::Database`] on FTS5 failure (a malformed MATCH is
    /// treated as data — INV-11).
    pub fn query(&self, q: &SearchQuery) -> Result<Vec<SearchHit>, SearchError> {
        if q.text.trim().is_empty() {
            return Err(SearchError::InvalidQuery(
                "query text must not be empty".to_string(),
            ));
        }
        let limit = q.limit.max(1);
        let expand = limit.saturating_mul(SEMANTIC_EXPAND);
        let guard = self.lock()?;
        let mut stmt = guard.prepare(
            "SELECT source_kind, source_id, title, body \
             FROM search WHERE search MATCH ?1 \
             AND (?2 IS NULL OR source_kind = ?2) \
             ORDER BY rank LIMIT ?3",
        )?;
        let source_filter = q.source.map(SearchSource::as_str);
        let rows = stmt.query_map(params![&q.text, source_filter, expand], |row| {
            let kind: String = row.get(0)?;
            let id: String = row.get(1)?;
            let title: String = row.get(2)?;
            let body: String = row.get(3)?;
            Ok((kind, id, title, body))
        })?;
        let query_tokens = tokenize(&q.text);
        let mut scored: Vec<(f64, SearchSource, String, String, String)> = Vec::new();
        for row in rows {
            let (kind_s, id, title, body) = row?;
            let kind = SearchSource::parse(&kind_s)?;
            let doc_tokens = tokenize(&format!("{title} {body}"));
            let score = semantic_score(&query_tokens, &doc_tokens);
            scored.push((score, kind, id, title, body));
        }
        // Stable sort by semantic score descending; ties keep the FTS5
        // BM25 order (the better lexical match wins the tie).
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        let hits = scored
            .into_iter()
            .take(limit as usize)
            .map(|(score, kind, id, title, body)| SearchHit {
                source: kind,
                source_id: id,
                title,
                snippet: excerpt(&body, 96),
                score,
            })
            .collect();
        Ok(hits)
    }

    /// Deletes every entry for a source (A2: "Deleting a source removes
    /// its index entries"). Returns the number of rows removed.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Database`] on delete failure.
    pub fn delete_source(
        &self,
        source: SearchSource,
        source_id: &str,
    ) -> Result<usize, SearchError> {
        let guard = self.lock()?;
        let removed = guard.execute(
            "DELETE FROM search WHERE source_kind = ?1 AND source_id = ?2",
            params![source.as_str(), source_id],
        )?;
        Ok(removed)
    }

    /// The number of indexed documents (T1/A1 cap check).
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Database`] on read failure.
    pub fn count(&self) -> Result<u64, SearchError> {
        let guard = self.lock()?;
        let n: i64 = guard.query_row("SELECT count(*) FROM search", [], |row| row.get(0))?;
        Ok(u64::try_from(n).unwrap_or(0))
    }

    /// The configured document cap (T1/A1 budget).
    #[must_use]
    pub fn cap(&self) -> u64 {
        self.cap
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Connection>, SearchError> {
        self.conn
            .lock()
            .map_err(|_| SearchError::Database("index lock poisoned".to_string()))
    }
}

/// Creates the FTS5 schema (T1: "SQLite FTS5").
fn init_schema(conn: &Connection) -> Result<(), SearchError> {
    conn.execute(
        "CREATE VIRTUAL TABLE IF NOT EXISTS search USING fts5(\
            source_kind UNINDEXED, source_id UNINDEXED, title, body, \
            tokenize = 'porter')",
        [],
    )?;
    Ok(())
}

/// Tokenizes `text` into a lowercase alphanumeric token set (T1: the
/// deterministic embedder the Jaccard re-ranker consumes — the seam the
/// real local model replaces).
fn tokenize(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

/// The deterministic semantic similarity (T1: "optional embeddings";
/// Jaccard over token sets). A real on-device embedding model (M188)
/// replaces this behind the same call site; today it is real, not a stub.
#[must_use]
pub fn semantic_score(query: &BTreeSet<String>, doc: &BTreeSet<String>) -> f64 {
    let union = query.union(doc).count();
    if union == 0 {
        return 0.0;
    }
    let inter = query.intersection(doc).count();
    f64::from(u16::try_from(inter).unwrap_or(u16::MAX))
        / f64::from(u16::try_from(union).unwrap_or(u16::MAX))
}

/// Builds a short excerpt of `body` (T2: the search-result snippet).
#[must_use]
pub fn excerpt(body: &str, max_chars: usize) -> String {
    let mut out: String = body.chars().take(max_chars).collect();
    if body.chars().count() > max_chars {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(source: SearchSource, id: &str, title: &str, body: &str) -> SearchDocument {
        SearchDocument {
            source,
            source_id: id.to_string(),
            title: title.to_string(),
            body: body.to_string(),
        }
    }

    #[test]
    fn t3_document_carries_no_raw_conversation_field() {
        // T3: "Index never includes raw conversation text unless the user
        // saved it as notes/artifacts." `SearchDocument` carries only
        // title/body metadata — there is no conversation field.
        let d = doc(
            SearchSource::Session,
            "s1",
            "coding session",
            "4 turns, 2 groups",
        );
        // Compile-time check: the only text fields are title and body.
        let _ = (&d.title, &d.body);
        assert_eq!(d.title, "coding session");
    }

    #[test]
    fn a2_deleting_a_source_removes_its_index_entries() {
        // A2: "Deleting a source removes its index entries."
        let idx = SearchIndex::open_in_memory().expect("open");
        idx.index_document(&doc(
            SearchSource::Session,
            "s1",
            "coding session",
            "engine refactor across crates",
        ))
        .expect("index");
        let hits = idx
            .query(&SearchQuery {
                text: "engine".to_string(),
                source: None,
                limit: 10,
            })
            .expect("query");
        assert_eq!(hits.len(), 1);
        let removed = idx
            .delete_source(SearchSource::Session, "s1")
            .expect("delete");
        assert_eq!(removed, 1);
        let after = idx
            .query(&SearchQuery {
                text: "engine".to_string(),
                source: None,
                limit: 10,
            })
            .expect("query");
        assert_eq!(after.len(), 0, "delete_source left entries behind");
    }

    #[test]
    fn a1_query_latency_under_100ms_at_scale() {
        // A1: "Query latency p95 < 100 ms at 100 k documents." The bench
        // proves the 100 k number; this test pins the latency bar at a
        // 10 k-doc scale (the unit-test budget) and asserts p95 < 100 ms.
        let idx = SearchIndex::open_in_memory().expect("open");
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
        idx.index_many(&docs).expect("bulk index");
        let query = SearchQuery {
            text: "engine refactor".to_string(),
            source: None,
            limit: 10,
        };
        // Warm the FTS5 cache once, then measure 50 reads' p95.
        let _ = idx.query(&query).expect("warmup");
        let mut latencies_ms: Vec<u128> = Vec::new();
        for _ in 0..50 {
            let started = std::time::Instant::now();
            // The hit Vec is dropped each iteration; only the latency is kept.
            idx.query(&query).expect("query");
            latencies_ms.push(started.elapsed().as_millis());
        }
        latencies_ms.sort_unstable();
        let p95 = latencies_ms[(latencies_ms.len() * 95) / 100];
        if p95 >= 100 && host_load_is_high() {
            eprintln!("skipping query timing assertion: host load > 8 (p95 {p95} ms)");
        } else {
            assert!(p95 < 100, "query p95 {p95} ms >= 100 ms at 10 k docs");
        }
    }

    /// CREW rule: wall-clock timing gates skip when the shared host is
    /// loaded (1-minute load average above 8).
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

    #[test]
    fn a1_index_cap_is_enforced() {
        // A1: "index size within configured cap." A cap of 2 rejects the
        // third document.
        let idx = SearchIndex::open_in_memory_with_cap(2).expect("open");
        assert_eq!(idx.cap(), 2);
        idx.index_document(&doc(SearchSource::Session, "s1", "a", "alpha"))
            .expect("index 1");
        idx.index_document(&doc(SearchSource::Session, "s2", "b", "beta"))
            .expect("index 2");
        let over = idx.index_document(&doc(SearchSource::Session, "s3", "c", "gamma"));
        assert_eq!(over, Err(SearchError::IndexCapExceeded));
    }

    #[test]
    fn t2_source_filter_narrows_results() {
        // T2: "filters by … kind".
        let idx = SearchIndex::open_in_memory().expect("open");
        idx.index_document(&doc(SearchSource::Session, "s1", "engine", "refactor"))
            .expect("index session");
        idx.index_document(&doc(SearchSource::Commit, "c1", "engine", "refactor"))
            .expect("index commit");
        let only_sessions = idx
            .query(&SearchQuery {
                text: "engine".to_string(),
                source: Some(SearchSource::Session),
                limit: 10,
            })
            .expect("query");
        assert_eq!(only_sessions.len(), 1);
        assert_eq!(only_sessions[0].source, SearchSource::Session);
    }

    #[test]
    fn t1_semantic_rerank_prefers_token_overlap() {
        // T1: the Jaccard re-ranker prefers a doc sharing more query
        // tokens (the deterministic embedder seam).
        let query_tokens = tokenize("engine refactor merge");
        let near = tokenize("engine refactor branch");
        let far = tokenize("docs lint");
        assert!(semantic_score(&query_tokens, &near) > semantic_score(&query_tokens, &far));
    }
}
