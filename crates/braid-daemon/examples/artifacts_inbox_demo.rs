//! M139 demo (`docs/milestones/M139.md`): the artifact inbox UI's verbs —
//! the protocol surface the native app and the Raycast command consume.
//! One temp store is seeded with an archive and a markdown note (the M131
//! ingest), then the five wire handlers answer over it: the bounded
//! preview (`artifact.preview`, tree and text), the stored-path read
//! (`artifact.path`), the opener actions (`artifact.open` / `artifact.
//! reveal`, the Noop opener in the demo) and the Downloads export
//! (`artifact.export`), with the results printed as the wire sees them.
//!
//! ```sh
//! cargo run -p braid-daemon --example artifacts_inbox_demo
//! ```

use braid_daemon::artifacts_wire::{
    handle_artifact_export_with_dest, handle_artifact_open, handle_artifact_path,
    handle_artifact_preview, handle_artifact_reveal,
};
use braid_proto::v2::{
    ArtifactOpenParams, ArtifactPathParams, ArtifactPreviewParams, ArtifactRevealParams,
};
use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::{BraidStore, InMemoryStore};
use std::io::Cursor;
use std::sync::{Arc, Mutex};

/// A small real ZIP (the preview's tree comes from the M134 central
/// directory, so the fixture must be a real archive).
fn real_zip() -> Vec<u8> {
    let mut buffer = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        for name in ["src/main.rs", "src/lib.rs", "README.md"] {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .expect("entry writes cleanly");
            std::io::Write::write_all(&mut writer, b"fn main() {}\n").expect("contents write");
        }
        writer.finish().expect("central directory writes");
    }
    buffer.into_inner()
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

    let archive = service.ingest(&IngestRequest {
        name: "my-repo--build.zip".to_string(),
        kind: braid_model::artifact::ArtifactKind::Archive,
        bytes: real_zip(),
        session: Some("sess-demo".to_string()),
        platform: "zai".to_string(),
        url: None,
        repo: Some("/tmp/demo".to_string()),
        worktree: None,
        origin: braid_model::artifact::ArtifactOrigin::Adapter,
    })?;
    let note = service.ingest(&IngestRequest {
        name: "notes.md".to_string(),
        kind: braid_model::artifact::ArtifactKind::File,
        bytes: b"# Session notes\n\n- tried the cache first".to_vec(),
        session: Some("sess-demo".to_string()),
        platform: "zai".to_string(),
        url: None,
        repo: Some("/tmp/demo".to_string()),
        worktree: None,
        origin: braid_model::artifact::ArtifactOrigin::Adapter,
    })?;

    // T1: the archive previews as the bounded tree.
    let tree = handle_artifact_preview(
        &service,
        &ArtifactPreviewParams {
            id: archive.id.clone(),
        },
    )
    .await?;
    println!(
        "artifact.preview  {} -> {} ({} entries, total {})",
        tree.artifact_id,
        tree.preview_kind,
        tree.entries.len(),
        tree.total_entries
    );

    // T1: the note previews as markdown text.
    let text = handle_artifact_preview(
        &service,
        &ArtifactPreviewParams {
            id: note.id.clone(),
        },
    )
    .await?;
    println!(
        "artifact.preview  {} -> {} ({} bytes, truncated={})",
        text.artifact_id,
        text.preview_kind,
        text.text.as_ref().map_or(0, std::string::String::len),
        text.text_truncated
    );

    // T2 "Copy path": the stored path, no side effects.
    let path = handle_artifact_path(
        &service,
        &ArtifactPathParams {
            id: archive.id.clone(),
        },
    )
    .await?;
    println!("artifact.path     {} -> {:?}", archive.id, path.path);

    // T2 "Open in editor" / "Reveal": the daemon's opener seam (the Noop
    // opener here; production wires `DesktopOpener`).
    let opened = handle_artifact_open(
        &service,
        &ArtifactOpenParams {
            id: archive.id.clone(),
        },
    )
    .await?;
    println!("artifact.open     {} -> {}", archive.id, opened.path);
    let revealed = handle_artifact_reveal(
        &service,
        &ArtifactRevealParams {
            id: archive.id.clone(),
        },
    )
    .await?;
    println!("artifact.reveal   {} -> {}", archive.id, revealed.path);

    // T2 "Export": the staged copy into an explicit destination (the wire
    // verb resolves the daemon's Downloads directory; the demo injects the
    // temp root the way the tests do).
    let dest = tmp.path().join("downloads");
    let exported = handle_artifact_export_with_dest(
        &service,
        &braid_proto::v2::ArtifactExportParams { id: archive.id },
        &dest,
    )
    .await?;
    println!("artifact.export   -> {}", exported.path);
    Ok(())
}
