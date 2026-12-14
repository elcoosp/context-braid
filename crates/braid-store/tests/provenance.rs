//! M195 (`docs/milestones/M195.md`) — agent provenance ledger: the store
//! seam that links artifacts → commits (hashes) → agents/platforms.
//!
//! Roadmap tasks/acceptance criteria pinned here (quoted for
//! plan-fidelity):
//! > **T1.** "Ledger linking artifacts → commits (hashes) →
//! > agents/platforms; optional commit trailers; reports per repo/time
//! > range."
//! > **T2.** "Export for audit; privacy-safe by default (no prompts)."
//! > **A2.** "Reports match raw data."
//!
//! The scenario runs against both stores (the M12 T3 convention): the
//! SQLite WAL store and the in-memory store must agree row-for-row.
//! Privacy: rows carry ids, shas, platform labels and repo paths only —
//! never prompt or response content (the M144 A2 ledger discipline).

#![forbid(unsafe_code)]

use anyhow::Context as _;
use braid_store::store::{
    BraidStore, ProvenancePatchId, ProvenanceQuery, ProvenanceRelink, StoredProvenance,
};

/// One scenario exercised against every store backend.
fn exercise_provenance<S: BraidStore + 'static>(store: &S) -> anyhow::Result<()> {
    let entries = vec![
        StoredProvenance {
            artifact_id: "art-1".to_string(),
            commit_sha: "1111111111111111111111111111111111111111".to_string(),
            patch_id: "pid-1".to_string(),
            repo: "/repos/widgets".to_string(),
            platform: "zai".to_string(),
            session_id: "conv-1".to_string(),
            trailer: "Co-authored-by: Braid Agent <agent@contextbraid.local>".to_string(),
            at_ms: 1_000,
        },
        StoredProvenance {
            artifact_id: "art-2".to_string(),
            commit_sha: "2222222222222222222222222222222222222222".to_string(),
            patch_id: "pid-2".to_string(),
            repo: "/repos/widgets".to_string(),
            platform: "claude".to_string(),
            session_id: "conv-2".to_string(),
            trailer: String::new(),
            at_ms: 2_000,
        },
        StoredProvenance {
            artifact_id: "art-3".to_string(),
            commit_sha: "3333333333333333333333333333333333333333".to_string(),
            patch_id: "pid-3".to_string(),
            repo: "/repos/other".to_string(),
            platform: "zai".to_string(),
            session_id: "conv-1".to_string(),
            trailer: String::new(),
            at_ms: 3_000,
        },
    ];
    for entry in &entries {
        store.record_provenance(entry)?;
    }

    // T1: the ledger links artifact → commit → agent, newest first.
    let all = store.provenance_entries(&ProvenanceQuery {
        repo: None,
        since_ms: None,
        until_ms: None,
        limit: 10,
    })?;
    assert_eq!(all.len(), 3, "every entry lands");
    assert_eq!(all[0].artifact_id, "art-3", "newest first");
    assert_eq!(all[0].platform, "zai");
    assert_eq!(
        all[2].trailer,
        "Co-authored-by: Braid Agent <agent@contextbraid.local>"
    );

    // T1: reports per repo / time range.
    let repo_scoped = store.provenance_entries(&ProvenanceQuery {
        repo: Some("/repos/widgets".to_string()),
        since_ms: None,
        until_ms: None,
        limit: 10,
    })?;
    assert_eq!(repo_scoped.len(), 2, "repo filter");
    let window = store.provenance_entries(&ProvenanceQuery {
        repo: None,
        since_ms: Some(1_500),
        until_ms: Some(2_500),
        limit: 10,
    })?;
    assert_eq!(window.len(), 1, "time-range filter");
    assert_eq!(window[0].artifact_id, "art-2");

    // A2: the raw rows and the report aggregate agree (the CLI report
    // derives from the same query path).
    let report = braid_store::provenance::aggregate_report(all);
    assert_eq!(report.total, 3);
    let zai = report
        .per_platform
        .iter()
        .find(|(platform, _)| platform == "zai")
        .map_or(0, |(_, count)| *count);
    assert_eq!(zai, 2, "per-platform counts match the raw rows");
    let widgets = report
        .per_repo
        .iter()
        .find(|(repo, _)| repo == "/repos/widgets")
        .map_or(0, |(_, count)| *count);
    assert_eq!(widgets, 2, "per-repo counts match the raw rows");

    // T3: the rebase re-link — the patch-id is the stable identity; the
    // commit sha moves and the row updates in place.
    let patched = store.provenance_patch_ids()?;
    assert_eq!(patched.len(), 3);
    let relinked = store.relink_provenance(&[ProvenanceRelink {
        artifact_id: "art-2".to_string(),
        patch_id: "pid-2".to_string(),
        new_commit_sha: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
    }])?;
    assert_eq!(relinked, 1, "exactly one row re-links");
    let after = store.provenance_entries(&ProvenanceQuery {
        repo: None,
        since_ms: None,
        until_ms: None,
        limit: 10,
    })?;
    let art2 = after
        .iter()
        .find(|entry| entry.artifact_id == "art-2")
        .context("art-2 survives the re-link")?;
    assert_eq!(art2.commit_sha, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
    assert_eq!(art2.patch_id, "pid-2", "the patch-id is unchanged");

    // INV-14: re-recording the same (artifact, patch-id) identity is an
    // update, never a duplicate.
    store.record_provenance(&StoredProvenance {
        artifact_id: "art-2".to_string(),
        commit_sha: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_string(),
        patch_id: "pid-2".to_string(),
        repo: "/repos/widgets".to_string(),
        platform: "claude".to_string(),
        session_id: "conv-2".to_string(),
        trailer: String::new(),
        at_ms: 4_000,
    })?;
    let deduped = store.provenance_entries(&ProvenanceQuery {
        repo: None,
        since_ms: None,
        until_ms: None,
        limit: 10,
    })?;
    assert_eq!(deduped.len(), 3, "the identity is upserted, not duplicated");
    let art2 = deduped
        .iter()
        .find(|entry| entry.artifact_id == "art-2")
        .context("art-2 present")?;
    assert_eq!(art2.commit_sha, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");

    // T2: the audit export is JSONL with one line per row, ids only.
    let jsonl = braid_store::provenance::export_jsonl(&deduped);
    let lines: Vec<&str> = jsonl.lines().collect();
    assert_eq!(lines.len(), 3, "one JSON line per row");
    for line in lines {
        let value: serde_json::Value = serde_json::from_str(line)?;
        assert!(
            value.get("prompt").is_none() && value.get("text").is_none(),
            "the export carries no content fields"
        );
    }
    Ok(())
}

#[test]
fn the_in_memory_store_keeps_the_provenance_ledger() -> anyhow::Result<()> {
    exercise_provenance(&InMemoryStore::new())
}

#[test]
fn the_sqlite_store_keeps_the_provenance_ledger() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let db_path = dir.path().join("provenance.db");
    let (store, _notice) = SqliteStore::open(&db_path)?;
    exercise_provenance(&store)
}

use braid_store::{InMemoryStore, SqliteStore};

/// The patch-id lookup seed the relink plan consumes (compile-time shape
/// pin: the lookup rows carry exactly the three identity fields).
#[test]
fn the_patch_id_lookup_row_has_the_identity_fields() {
    let row = ProvenancePatchId {
        artifact_id: "art-1".to_string(),
        commit_sha: "1111111111111111111111111111111111111111".to_string(),
        patch_id: "pid-1".to_string(),
    };
    assert_eq!(row.patch_id, "pid-1");
}
