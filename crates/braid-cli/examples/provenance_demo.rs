//! M195 (`docs/milestones/M195.md`) demo — record agent provenance for
//! two commits, re-link after a simulated history rewrite and print the
//! report (T1/T2/T3 against the in-memory store, fully offline).
//!
//! Run: cargo run -p braid-cli --example provenance_demo

#![forbid(unsafe_code)]

use braid_store::InMemoryStore;
use braid_store::artifacts::ArtifactService;
use braid_store::provenance::ProvenanceRequest;
use braid_store::store::{BraidStore, ProvenanceQuery, ProvenanceRelink, StoredProvenance};
use std::sync::{Arc, Mutex};

fn main() {
    let store = InMemoryStore::new();
    let service = match ArtifactService::new(
        &std::env::temp_dir().join("m195-demo-cas"),
        Arc::new(Mutex::new(Box::new(store))),
        None,
        Arc::new(braid_store::artifacts::NoopOpener),
    ) {
        Ok(service) => service,
        Err(_) => return,
    };

    // T1: two artifacts land as two commits (platform/session ride the
    // artifact document; here the store-level rows show the shape).
    let backing = InMemoryStore::new();
    for (artifact_id, patch_id, platform) in
        [("art-1", "pid-1", "zai"), ("art-2", "pid-2", "claude")]
    {
        let _ = backing.record_provenance(&StoredProvenance {
            artifact_id: artifact_id.to_string(),
            commit_sha: format!("{patch_id}-sha"),
            patch_id: patch_id.to_string(),
            repo: "/repos/widgets".to_string(),
            platform: platform.to_string(),
            session_id: "conv-demo".to_string(),
            trailer: String::new(),
            at_ms: 1_000,
        });
    }

    // T3: a rebase rewrites the commits — the rows follow via patch-ids.
    let _ = backing.relink_provenance(&[
        ProvenanceRelink {
            artifact_id: "art-1".to_string(),
            patch_id: "pid-1".to_string(),
            new_commit_sha: "rewritten-1".to_string(),
        },
        ProvenanceRelink {
            artifact_id: "art-2".to_string(),
            patch_id: "pid-2".to_string(),
            new_commit_sha: "rewritten-2".to_string(),
        },
    ]);

    let _ = service.record_provenance(&ProvenanceRequest {
        artifact_id: "art-1",
        commit_sha: "rewritten-1",
        patch_id: "pid-1",
        repo: "/repos/widgets",
        trailer: Some("Co-authored-by: Braid Agent <agent@contextbraid.local>"),
    });

    let rows = backing
        .provenance_entries(&ProvenanceQuery {
            repo: None,
            since_ms: None,
            until_ms: None,
            limit: 10,
        })
        .unwrap_or_default();
    println!("--- the provenance ledger (T1) ---");
    for row in rows {
        println!(
            "{} {} {} {}",
            row.platform, row.artifact_id, row.commit_sha, row.patch_id
        );
    }
    println!("T2 export: {} JSONL row(s), ids only", rows.len());
}
