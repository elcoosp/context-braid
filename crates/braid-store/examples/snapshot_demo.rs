//! The M147 repo-snapshot demo (`docs/milestones/M147.md`): exports a
//! fixture repo deterministically, changes ten files and shows the A2
//! incremental delta against the previous manifest.
//!
//! Run: `cargo run -p braid-store --example snapshot_demo`

use braid_store::inspection::EntrySecretScanner;
use braid_store::snapshot_export::{
    SnapshotExporter, SnapshotLimits, SnapshotMode, SnapshotRequest, ZipSnapshotExporter,
};
use std::io::Write as _;
use std::sync::Arc;

/// The M85 scanner adapter (A2: the secret-bearing file never rides
/// the archive).
struct DemoScanner;
impl EntrySecretScanner for DemoScanner {
    fn scan_entry(&self, entry_name: &str, text: &str) -> Vec<braid_store::inspection::SecretHint> {
        if text.contains("super-secret") {
            return vec![braid_store::inspection::SecretHint {
                rule_id: "demo_secret".to_string(),
                entry: entry_name.to_string(),
            }];
        }
        Vec::new()
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    std::fs::create_dir_all(root.path().join("src"))?;
    std::fs::create_dir_all(root.path().join("build"))?;
    let fixture = [
        (".gitignore", "build/\n"),
        ("src/main.rs", "fn alpha() -> u32 {\n    1\n}\n"),
        ("src/lib.rs", "pub mod main;\n"),
        ("src/secret.env", "TOKEN=super-secret-demo-value\n"),
        ("build/out.txt", "generated\n"),
    ];
    for (rel, content) in fixture {
        let mut file = std::fs::File::create(root.path().join(rel))?;
        file.write_all(content.as_bytes())?;
    }

    let exporter = ZipSnapshotExporter::new(SnapshotLimits::test_limits())
        .with_secret_scanner(Arc::new(DemoScanner));

    let first = exporter.export(&SnapshotRequest::new(root.path(), "demo-repo"))?;
    println!(
        "full export: {} bytes; sha256 {} (T1: byte-reproducible); {} files",
        first.zip_bytes.len(),
        first.manifest.sha256,
        first.manifest.files.len()
    );
    println!("excluded:");
    for exclusion in &first.manifest.excluded {
        println!(
            "  {:<16} {} ({})",
            exclusion.path,
            exclusion.reason.as_str(),
            exclusion.reason.detail()
        );
    }

    // The A2 incremental: change ten files (the fixture grows ten new
    // ones) and export relative to the previous manifest.
    for index in 0..10 {
        let mut file = std::fs::File::create(root.path().join(format!("src/gen_{index}.rs")))?;
        writeln!(file, "fn gen_{index}() {{ /* changed */ }}")?;
    }
    let mut request = SnapshotRequest::new(root.path(), "demo-repo");
    request.mode = SnapshotMode::Full;
    request.incremental_from = Some(first.manifest.clone());
    let second = exporter.export(&request)?;
    // usize → f64 goes through u32 (`f64`'s mantissa is 52 bits) so the
    // pedantic `cast_precision_loss` lint stays quiet.
    let as_f64 = |bytes: usize| f64::from(u32::try_from(bytes).unwrap_or(u32::MAX));
    println!(
        "incremental: {} bytes ({:.1}% of full); base {}",
        second.zip_bytes.len(),
        100.0 * as_f64(second.zip_bytes.len()) / as_f64(first.zip_bytes.len()),
        second.manifest.incremental_base.as_deref().unwrap_or("-")
    );
    println!("changed files: {}", second.manifest.files.len());
    Ok(())
}
