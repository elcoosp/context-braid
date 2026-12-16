//! M132 demo (`docs/milestones/M132.md`): the `artifact.*` wire methods —
//! the protocol surface the browser capture milestone serves. One temp
//! store is seeded the way the pipeline lands captures (the M131 ingest),
//! then the three wire handlers answer over it: the catalogue page
//! (`artifact.list`), the honest single read (`artifact.get`, with the
//! unknown-id `null`) and the idempotent user action (`artifact.discard`),
//! with the results printed as the wire sees them.
//!
//! ```sh
//! cargo run -p braid-daemon --example artifacts_wire_demo
//! ```

use braid_daemon::artifacts_wire::{
    handle_artifact_discard, handle_artifact_get, handle_artifact_list,
};
use braid_proto::v2::{ArtifactDiscardParams, ArtifactGetParams, ArtifactListParams};
use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::{BraidStore, InMemoryStore};
use std::sync::{Arc, Mutex};

/// A plausible ZIP header + deterministic payload (the CAS hashes bytes;
/// the archive format is M134's job).
fn zip_bytes(seed: u8) -> Vec<u8> {
    let mut bytes = vec![b'P', b'K', 0x03, 0x04, seed];
    bytes.extend(std::iter::repeat_n(seed, 512));
    bytes
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async_main())
}

async fn async_main() -> anyhow::Result<()> {
    // The service over a temp root (the demo's stand-in for the private
    // run dir — `artifacts_wire::default_service` is the production
    // provider; INV-01: both open off the async runtime).
    let tmp = tempfile::tempdir()?;
    let service = Arc::new(ArtifactService::new(
        &tmp.path().join("cas"),
        Arc::new(Mutex::new(
            Box::new(InMemoryStore::new()) as Box<dyn BraidStore>
        )),
        None,
        Arc::new(NoopOpener),
    )?);

    // The pipeline's landings: two captures the browser queue reported
    // (M132 T4's events carry the same idempotency grammar).
    let first = service.ingest(&IngestRequest {
        name: "build-output.zip".to_string(),
        kind: braid_model::artifact::ArtifactKind::Archive,
        bytes: zip_bytes(1),
        session: Some("sess-demo".to_string()),
        platform: "zai".to_string(),
        url: Some("https://chat.z.ai/api/files/build-output.zip".to_string()),
        repo: None,
        worktree: None,
        origin: braid_model::artifact::ArtifactOrigin::Adapter,
    })?;
    let second = service.ingest(&IngestRequest {
        name: "review-report.zip".to_string(),
        kind: braid_model::artifact::ArtifactKind::Archive,
        bytes: zip_bytes(2),
        session: Some("sess-demo".to_string()),
        platform: "zai".to_string(),
        url: Some("https://chat.z.ai/api/files/review-report.zip".to_string()),
        repo: None,
        worktree: None,
        origin: braid_model::artifact::ArtifactOrigin::Adapter,
    })?;

    // `artifact.list` — the bounded catalogue page.
    let listed = handle_artifact_list(&service, &ArtifactListParams { limit: Some(10) }).await?;
    println!("artifact.list -> {} artifact(s)", listed.artifacts.len());
    for artifact in &listed.artifacts {
        println!(
            "  {}  kind={}  state={}  {} bytes",
            artifact.id,
            artifact.kind.as_str(),
            artifact.state.as_str(),
            artifact.size
        );
    }

    // `artifact.get` — the hit and the honest null (INV-15).
    let hit = handle_artifact_get(
        &service,
        &ArtifactGetParams {
            id: first.id.clone(),
        },
    )
    .await?;
    println!(
        "artifact.get({}) -> {}",
        first.id,
        hit.artifact
            .as_ref()
            .map_or("<absent>", |a| a.name.as_str())
    );
    let miss = handle_artifact_get(
        &service,
        &ArtifactGetParams {
            id: "art-000000000000-unknown".to_string(),
        },
    )
    .await?;
    println!(
        "artifact.get(art-000000000000-unknown) -> {}",
        miss.artifact
            .as_ref()
            .map_or("null (honest)", |_| "present")
    );

    // `artifact.discard` — the idempotent user action (INV-14).
    let moved = handle_artifact_discard(
        &service,
        &ArtifactDiscardParams {
            id: second.id.clone(),
        },
    )
    .await?;
    let again = handle_artifact_discard(
        &service,
        &ArtifactDiscardParams {
            id: second.id.clone(),
        },
    )
    .await?;
    println!(
        "artifact.discard({}) -> discarded={} (re-discard still reports {})",
        second.id, moved.discarded, again.discarded
    );
    Ok(())
}
