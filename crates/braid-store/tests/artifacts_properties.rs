//! M131 A3 — property suite for the artifact store
//! (`docs/milestones/M131.md`).
//!
//! Pins the plan line (M131 **A3**): "Store operations are covered by
//! property tests (no orphan blobs, no leaks)."
//!
//! For every generated ingestion/discard/prune script the run asserts the
//! two store invariants after each step:
//! - **No orphan blobs** — every CAS blob is referenced by at least one
//!   artifact row (content-addressed ingestion never strands bytes).
//! - **No leaks** — every artifact row's blob exists (a discarded-but-
//!   unpruned row keeps its blob; a pruned row's blob is gone), and the
//!   `.part` staging directory never leaks a file.

use braid_model::artifact::{ArtifactKind, ArtifactOrigin};
use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::{BraidStore, InMemoryStore};
use proptest::prelude::*;
use std::sync::{Arc, Mutex};

/// Archive payloads the ingestions cycle through (8 distinct blobs, so
/// dedupe and multi-reference paths both run).
const PAYLOADS: usize = 8;

/// The generated operation the property script executes.
#[derive(Debug, Clone)]
enum Op {
    Ingest {
        payload: usize,
        name: usize,
        session: Option<usize>,
        repo: Option<usize>,
    },
    Discard {
        slot: usize,
        at_ms: u64,
    },
    Prune {
        horizon_ms: u64,
        now_ms: u64,
    },
}

/// The `usize` narrowing the strategies use (never an `as` cast).
fn bounded(value: u64) -> usize {
    usize::try_from(value).unwrap_or(0)
}

fn any_op() -> impl Strategy<Value = Op> {
    prop_oneof![
        6 => (
            0..u64::try_from(PAYLOADS).unwrap_or(1),
            0..6_u64,
            prop::option::of(0..3_u64),
            prop::option::of(0..3_u64),
        )
            .prop_map(|(payload, name, session, repo)| Op::Ingest {
                payload: bounded(payload),
                name: bounded(name),
                session: session.map(bounded),
                repo: repo.map(bounded),
            }),
        2 => (0..32_u64, 0..2_000_u64).prop_map(|(slot, at_ms)| Op::Discard {
            slot: bounded(slot),
            at_ms,
        }),
        1 => (0..2_000_u64, 0..4_000_u64).prop_map(|(horizon_ms, now_ms)| Op::Prune {
            horizon_ms,
            now_ms,
        }),
    ]
}

/// A deterministic artifact name for the slot (names share blobs so the
/// multi-row-per-blob path runs).
fn artifact_name(name: usize) -> String {
    format!("artifact-{name}.zip")
}

/// Session ids cycle over three values; `None` marks the unassigned case.
fn session_id(session: Option<usize>) -> Option<String> {
    session.map(|index| format!("cli:codex|run-{index}"))
}

/// Repo paths cycle over three values; `None` marks the unassigned case.
fn repo_path(repo: Option<usize>) -> Option<String> {
    repo.map(|index| format!("/work/app-{index}"))
}

/// Runs one generated script against a fresh service and asserts the
/// store invariants after every step.
fn run_script(ops: &[Op]) -> Result<(), TestCaseError> {
    let tmp = match tempfile::tempdir() {
        Ok(tmp) => tmp,
        Err(err) => return Err(TestCaseError::fail(format!("tempdir: {err}"))),
    };
    let cas_root = tmp.path().join("cas");
    let store: Arc<Mutex<Box<dyn BraidStore>>> =
        Arc::new(Mutex::new(Box::new(InMemoryStore::new())));
    let service = match ArtifactService::new(&cas_root, store, None, Arc::new(NoopOpener)) {
        Ok(service) => service,
        Err(err) => return Err(TestCaseError::fail(format!("open: {err}"))),
    };
    // The discarded-but-unpruned rows the script can target again.
    let mut ingested: Vec<(String, u64)> = Vec::new();
    for (step, op) in ops.iter().enumerate() {
        match op {
            Op::Ingest {
                payload,
                name,
                session,
                repo,
            } => {
                let mut bytes = vec![b'P', b'K', 0x03, 0x04];
                bytes.extend(std::iter::repeat_n(
                    u8::try_from(*payload).unwrap_or(0),
                    64 + payload * 7,
                ));
                let request = IngestRequest {
                    name: artifact_name(*name),
                    kind: ArtifactKind::Archive,
                    bytes,
                    session: session_id(*session),
                    platform: "codex".to_string(),
                    url: None,
                    repo: repo_path(*repo),
                    worktree: None,
                    origin: ArtifactOrigin::CliIngest,
                };
                match service.ingest(&request) {
                    Ok(artifact) => {
                        ingested.push((artifact.id, artifact.document.created_at_ms));
                    }
                    Err(err) => {
                        return Err(TestCaseError::fail(format!("step {step} ingest: {err}")));
                    }
                }
            }
            Op::Discard { slot, at_ms } => {
                if let Some((id, _)) = ingested.get(*slot) {
                    let id = id.clone();
                    // Discard is idempotent; a false result only means the
                    // row was pruned earlier — the invariants below hold.
                    let _ = service.discard(&id, *at_ms);
                }
            }
            Op::Prune { horizon_ms, now_ms } => {
                if let Err(err) = service.prune(*horizon_ms, *now_ms) {
                    return Err(TestCaseError::fail(format!("step {step} prune: {err}")));
                }
                ingested.retain(|(id, _)| service.get(id).ok().flatten().is_some());
            }
        }
        assert_invariants(&service, &cas_root, step)?;
    }
    Ok(())
}

/// The A3 invariants: no orphan blobs, no leaks, no staging leftovers.
fn assert_invariants(
    service: &ArtifactService,
    cas_root: &std::path::Path,
    step: usize,
) -> Result<(), TestCaseError> {
    let blobs: std::collections::BTreeSet<String> = service
        .cas()
        .blobs()
        .map_err(|err| TestCaseError::fail(format!("step {step} blobs: {err}")))?
        .into_iter()
        .collect();
    let rows = service
        .list(1_000)
        .map_err(|err| TestCaseError::fail(format!("step {step} list: {err}")))?;
    let row_shas: std::collections::BTreeSet<String> =
        rows.iter().map(|row| row.sha256.clone()).collect();
    let orphaned: Vec<&String> = blobs.difference(&row_shas).collect();
    prop_assert!(
        orphaned.is_empty(),
        "step {step}: orphan blobs {orphaned:?} with {row_shas:?}"
    );
    let missing: Vec<&String> = row_shas.difference(&blobs).collect();
    prop_assert!(
        missing.is_empty(),
        "step {step}: rows leak missing blobs {missing:?}"
    );
    let staging = cas_root.join(".part");
    let leaked = std::fs::read_dir(&staging).map_or(0, |entries| entries.flatten().count());
    prop_assert_eq!(leaked, 0, "step {}: .part staging leaked files", step);
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// **M131 A3** — "no orphan blobs, no leaks" for every generated
    /// ingestion/discard/prune script.
    #[test]
    fn store_invariants_hold_for_any_script(ops in proptest::collection::vec(any_op(), 0..40)) {
        run_script(&ops)?;
    }
}
