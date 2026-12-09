//! M134 archive-inspection demo (`docs/milestones/M134.md`): builds a
//! small hostile archive in memory (zip-slip name, executable, hidden
//! `.env`), runs the [`ZipInspector`] over it and prints the report —
//! the same flow the Drop Inbox gate and the artifact ingest use.
//!
//! Run: `cargo run -p braid-store --example inspection_demo`

use braid_store::inspection::{ArchiveInspector, InspectionLimits, ZipInspector};
use std::io::Cursor;
use zip::CompressionMethod::Deflated;
use zip::write::SimpleFileOptions;

fn hostile_archive() -> anyhow::Result<Vec<u8>> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        for (name, mode, payload) in [
            (
                "src/main.rs",
                0o644,
                "fn main() -> Result<(), Box<dyn std::error::Error>> {}",
            ),
            ("run.sh", 0o755, "#!/bin/sh\necho hi"),
            (".env", 0o644, "TOKEN=redacted"),
            ("../escape.txt", 0o644, "traversal"),
        ] {
            writer.start_file(
                name,
                SimpleFileOptions::default()
                    .compression_method(Deflated)
                    .unix_permissions(mode),
            )?;
            std::io::Write::write_all(&mut writer, payload.as_bytes())?;
        }
        writer.finish()?;
    }
    Ok(buf.into_inner())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = hostile_archive()?;
    let inspector = ZipInspector::new(InspectionLimits::default());
    match inspector.inspect(Box::new(Cursor::new(bytes))) {
        Ok(report) => {
            println!("level: {:?}", report.level);
            println!(
                "entries: {}",
                report
                    .entries
                    .iter()
                    .map(|entry| format!("{} ({} B)", entry.name, entry.uncompressed_size))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            for finding in &report.findings {
                println!(
                    "  [{:?}] {} {} — {}",
                    finding.severity,
                    finding.code.as_str(),
                    finding.entry.as_deref().unwrap_or("-"),
                    finding.detail
                );
            }
            println!("verdict: {:?}", report.verdict());
            println!("model notes: {}", report.to_model_report().notes);
        }
        Err(error) => println!("rejected (fail closed): {error}"),
    }
    Ok(())
}
