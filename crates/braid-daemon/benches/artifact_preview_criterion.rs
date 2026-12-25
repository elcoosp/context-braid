//! Criterion preview bench (M139 A1, `docs/milestones/M139.md`): "Opening
//! a 5 k-file archive preview takes < 300 ms." The benched unit is the
//! daemon's preview build over the real M134 inspector — the central-
//! directory parse, the INV-13 entry page and the wire projection — plus
//! the bounded text slice for the text-flavored kinds. Runs with
//! `cargo bench -p braid-daemon --bench artifact_preview_criterion`.

use braid_daemon::artifacts_wire::handle_artifact_preview;
use braid_proto::v2::ArtifactPreviewParams;
use braid_store::artifacts::{ArtifactService, IngestRequest, IngestedArtifact, NoopOpener};
use braid_store::{BraidStore, InMemoryStore};
use criterion::{Criterion, criterion_group, criterion_main};
use std::io::Cursor;
use std::sync::{Arc, Mutex};

/// Exits the bench process on error (expect/panic stay denied outside
/// tests; criterion closures cannot `?`).
fn bench_exit<T>(result: Result<T, anyhow::Error>) -> T {
    match result {
        Ok(value) => value,
        Err(err) => {
            eprintln!("bench failed: {err}");
            std::process::exit(1);
        }
    }
}

/// A real ZIP archive with `count` stored entries (the A1 fixture shape).
fn real_zip(count: usize) -> Result<Vec<u8>, anyhow::Error> {
    let mut buffer = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        for index in 0..count {
            let name = format!("pkg/file-{index:05}.rs");
            writer.start_file(name, zip::write::SimpleFileOptions::default())?;
            std::io::Write::write_all(&mut writer, b"fn main() {}\n")?;
        }
        writer.finish()?;
    }
    Ok(buffer.into_inner())
}

fn temp_service(tag: &str) -> Result<Arc<ArtifactService>, anyhow::Error> {
    let tmp = tempfile::tempdir()?;
    let cas_root = tmp.path().join(format!("cas-{tag}"));
    std::mem::forget(tmp);
    Ok(Arc::new(ArtifactService::new(
        &cas_root,
        Arc::new(Mutex::new(
            Box::new(InMemoryStore::new()) as Box<dyn BraidStore>
        )),
        None,
        Arc::new(NoopOpener),
    )?))
}

fn ingest(
    service: &ArtifactService,
    name: &str,
    kind: braid_model::artifact::ArtifactKind,
    bytes: Vec<u8>,
) -> Result<IngestedArtifact, anyhow::Error> {
    service.ingest(&IngestRequest {
        name: name.to_string(),
        kind,
        bytes,
        session: Some("sess-bench".to_string()),
        platform: "zai".to_string(),
        url: None,
        repo: Some("/tmp/demo".to_string()),
        worktree: None,
        origin: braid_model::artifact::ArtifactOrigin::Adapter,
    })
}

fn bench_preview(c: &mut Criterion) {
    let runtime = bench_exit(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|err| anyhow::anyhow!("bench runtime: {err}")),
    );
    let _guard = runtime.enter();

    // A1's exact shape: one 5 000-entry archive preview.
    let archive_service = bench_exit(temp_service("a1"));
    let archive = bench_exit(ingest(
        &archive_service,
        "monorepo.zip",
        braid_model::artifact::ArtifactKind::Archive,
        bench_exit(real_zip(5000)),
    ));
    c.bench_function("preview/5000_entry_tree", |b| {
        b.iter(|| {
            let _ = runtime
                .block_on(handle_artifact_preview(
                    &archive_service,
                    &ArtifactPreviewParams {
                        id: archive.id.clone(),
                    },
                ))
                .map_or(0, |preview| preview.entries.len());
        });
    });

    // The text slice at the INV-13 budget edge (256 KiB + the truncation).
    let text_service = bench_exit(temp_service("text"));
    let text = bench_exit(ingest(
        &text_service,
        "big.log",
        braid_model::artifact::ArtifactKind::File,
        {
            let mut bytes = b"line of session output\n".repeat(12_000);
            bytes.truncate(256 * 1024 + 999);
            bytes
        },
    ));
    c.bench_function("preview/256kib_text_slice", |b| {
        b.iter(|| {
            let _ = runtime
                .block_on(handle_artifact_preview(
                    &text_service,
                    &ArtifactPreviewParams {
                        id: text.id.clone(),
                    },
                ))
                .map_or(0, |preview| usize::from(preview.text_truncated));
        });
    });
}

criterion_group!(benches, bench_preview);
criterion_main!(benches);
