//! M150 demo (`docs/milestones/M150.md`): the agent hand-off pack builder
//! end to end — a structured hand-off is built from a goal, decisions, an
//! open question, a relevant file and a current diff (A1: no raw
//! conversation unless the user pastes it; content is previewed via the
//! manifest), then a source→target session link is recorded and listed
//! from *both* endpoints (A2: linked sessions visible in both timelines).
//!
//! Run: `cargo run -p braid-store --example handoff_demo`

use anyhow::Result;
use braid_store::InMemoryStore;
use braid_store::handoff::{DefaultHandoffBuilder, HandoffPackBuilder, HandoffRequest};
use braid_store::store::{BraidStore, StoredHandoffLink};

fn main() -> Result<()> {
    let builder = DefaultHandoffBuilder::default();
    let mut request =
        HandoffRequest::new("continue the off-lock streaming refactor in another agent");
    request
        .decisions
        .push("snapshot under the lock, stream outside it".to_string());
    request
        .open_questions
        .push("cancel token: tokio CancellationToken?".to_string());
    request
        .relevant_files
        .push("crates/braid-store/src/cas.rs".to_string());
    request.current_diff =
        Some("--- a/cas.rs\n+++ b/cas.rs\n@@\n-std::fs::read\n+streaming_read\n".to_string());
    request.source_session = Some("sess-claude".to_string());
    request.target_session = Some("sess-chatgpt".to_string());

    let pack = builder.build(&request)?;
    println!(
        "--- hand-off pack ({}, sha256 {}) ---",
        pack.manifest.estimated_tokens,
        &pack.manifest.sha256[..12]
    );
    println!("{}", String::from_utf8(pack.bytes.clone())?);
    println!("--- manifest (A1 preview) ---");
    for section in &pack.manifest.sections {
        println!(
            "  {} — {} bytes — {}…",
            section.kind.heading(),
            section.bytes,
            section.preview.lines().next().unwrap_or("")
        );
    }
    println!(
        "included_raw_conversation = {} (A1)",
        pack.manifest.included_raw_conversation
    );

    // T3: record the link and prove A2 (visible from both endpoints).
    let store = InMemoryStore::new();
    let link = StoredHandoffLink {
        source_session: "sess-claude".to_string(),
        target_session: "sess-chatgpt".to_string(),
        handoff_artifact_id: None,
        handoff_sha256: pack.manifest.sha256.clone(),
        created_ms: 1_000,
    };
    assert!(store.record_handoff_link(&link)?, "first record inserts");
    let from_source = store.handoff_links_for_session("sess-claude")?;
    let from_target = store.handoff_links_for_session("sess-chatgpt")?;
    assert_eq!(from_source.len(), 1, "A2: source timeline sees the link");
    assert_eq!(from_target.len(), 1, "A2: target timeline sees the link");
    println!(
        "--- A2: link visible from both endpoints ({}/{}) ---",
        from_source.len(),
        from_target.len()
    );
    Ok(())
}
