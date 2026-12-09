//! M131 demo (`docs/milestones/M131.md`): the artifact store end to end —
//! the same ZIP twice stores one blob (A1), corruption is detected on
//! read (A1), artifacts are traceable or explicitly unassigned (A2),
//! discard/prune keeps the CAS orphan-free, and the bulk ingest stays an
//! explicit user action (T4).
//!
//! Run: `cargo run -p braid-store --example artifacts_demo`

use braid_model::artifact::{ArtifactKind, ArtifactOrigin};
use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::{BraidStore, InMemoryStore};
use std::sync::{Arc, Mutex};

use anyhow::{Result, ensure};

/// A plausible ZIP payload with a deterministic tail.
fn zip_bytes(seed: u8) -> Vec<u8> {
    let mut bytes = vec![b'P', b'K', 0x03, 0x04, seed];
    bytes.extend(std::iter::repeat_n(seed, 512));
    bytes
}

/// One ingest request with the given content and traceability halves.
fn request(name: &str, seed: u8, session: Option<&str>, repo: Option<&str>) -> IngestRequest {
    IngestRequest {
        name: name.to_string(),
        kind: ArtifactKind::Archive,
        bytes: zip_bytes(seed),
        session: session.map(String::from),
        platform: "drop-inbox".to_string(),
        url: None,
        repo: repo.map(String::from),
        worktree: None,
        origin: ArtifactOrigin::DropInbox,
    }
}

fn main() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cas_root = tmp.path().join("artifacts").join("cas");
    let store: Arc<Mutex<Box<dyn BraidStore>>> =
        Arc::new(Mutex::new(Box::new(InMemoryStore::new())));
    let service = ArtifactService::new(&cas_root, store, None, Arc::new(NoopOpener))?;

    // T2/A1: the same ZIP twice — one blob, one id, the second dedupes.
    let first = service.ingest(&request(
        "build.zip",
        1,
        Some("cli:codex|run-9"),
        Some("/work/app"),
    ))?;
    let second = service.ingest(&request(
        "build.zip",
        1,
        Some("cli:codex|run-9"),
        Some("/work/app"),
    ))?;
    println!(
        "ingest     first new={} second deduped={} id={}",
        first.deduped.is_new(),
        second.deduped.is_existing(),
        first.id
    );
    ensure!(
        service.cas().blobs()?.len() == 1,
        "A1 violated: one content hash must mean one blob"
    );

    // A2: traceable vs explicitly unassigned.
    let unassigned = service.ingest(&request("loose.zip", 2, None, None))?;
    println!(
        "traceable  assigned={} unassigned={}",
        !first.document.is_unassigned(),
        unassigned.document.is_unassigned()
    );

    // A1: corruption is detected on read, never returned silently.
    let blob_path = cas_root.join(&first.sha256);
    std::fs::write(&blob_path, b"tampered")?;
    let failed = service.read_blob(&first.id).is_err();
    println!("integrity  tampered-blob-rejected={failed}");
    std::fs::write(&blob_path, zip_bytes(1))?;
    let verified = service.read_blob(&first.id)?.len();
    println!("integrity  verified-bytes={verified}");

    // T3: discard → prune removes the row and the (now unreferenced) blob.
    service.discard(&second.id, 1_000)?;
    let report = service.prune(500, 2_000)?;
    println!(
        "retention  rows={} blobs={} (the live artifact survives)",
        report.rows_removed, report.blobs_removed
    );
    ensure!(
        service.cas().has(&first.sha256),
        "the live blob must survive"
    );

    // T4: the bulk ingest is an explicit user action over a directory.
    let downloads = tmp.path().join("Downloads");
    std::fs::create_dir_all(&downloads)?;
    std::fs::write(downloads.join("old-capture.zip"), zip_bytes(3))?;
    std::fs::write(downloads.join("notes.txt"), b"not an archive")?;
    let results = service.ingest_directory(&downloads, None, ArtifactKind::Archive)?;
    let ingested = results.iter().filter(|r| r.is_ok()).count();
    println!("bulk       ingested={ingested} of 2 files (notes.txt skipped)");
    Ok(())
}
