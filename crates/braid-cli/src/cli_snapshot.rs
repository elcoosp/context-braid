//! The `braid snapshot` subcommand (M147 T1–T3, `docs/milestones/M147.md`):
//! the local CLI over the snapshot exporter — a clean, deterministic,
//! secret-scanned repo archive with a manifest the next export can diff
//! against. "Changed files since commit" is resolved with the M83 diff
//! service; the `file_upload` capability (M147 T3) is consulted from the
//! forge matrix only when `--forge` names the provider, and stays
//! conservatively undeclared otherwise (INV-15).

use anyhow::Result;
use braid_git::diff::{DiffRequest, DiffService};
use braid_git::forge_capabilities::{ForgeCapability, capabilities_by_name};
use braid_git::health::{ScanOptions, scan_text};
use braid_store::inspection::EntrySecretScanner;
use braid_store::snapshot_export::{
    SnapshotExporter, SnapshotLimits, SnapshotManifest, SnapshotMode, SnapshotRequest,
    ZipSnapshotExporter,
};
use clap::{Parser, ValueEnum};
use std::path::PathBuf;
use std::sync::Arc;

/// The export mode (T1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SnapshotModeArg {
    /// The whole rule-respecting tree.
    Full,
    /// Only the explicitly selected paths (`--path`).
    Selected,
}

/// The `braid snapshot` argument surface (T1).
#[derive(Debug, Parser)]
#[command(name = "braid snapshot", about = "Export a clean repo snapshot (M147)")]
pub struct SnapshotArgs {
    /// The repository root to snapshot (default: the current directory).
    #[arg(value_name = "REPO", value_hint = clap::ValueHint::AnyPath, default_value = ".")]
    pub repo: PathBuf,
    /// The export mode (default full).
    #[arg(long, value_enum, value_name = "MODE", default_value = "full")]
    pub mode: SnapshotModeArg,
    /// Include this path in a selected export (repeatable).
    #[arg(long = "path", value_name = "PATH")]
    pub paths: Vec<String>,
    /// Export the files changed since this commit (the M83 diff service
    /// resolves base..HEAD; implies a selected export).
    #[arg(long, value_name = "REV")]
    pub base_commit: Option<String>,
    /// Write the archive here (default `<repo>-snapshot.zip`).
    #[arg(long, value_name = "FILE", value_hint = clap::ValueHint::AnyPath)]
    pub out: Option<PathBuf>,
    /// Export incrementally relative to this previous snapshot zip (T2:
    /// only the changed files ride the archive).
    #[arg(long, value_name = "FILE", value_hint = clap::ValueHint::AnyPath)]
    pub incremental_from: Option<PathBuf>,
    /// Consult the forge capability matrix for this provider (T3: e.g.
    /// `github`) — the manifest records whether file upload is ready.
    #[arg(long, value_name = "NAME")]
    pub forge: Option<String>,
    /// Extra ignore glob (repeatable; `.gitignore`/`.braidignore` apply).
    #[arg(long = "ignore", value_name = "GLOB")]
    pub ignores: Vec<String>,
    /// The repository display name (default: the directory name).
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
    /// Print the manifest JSON instead of the archive.
    #[arg(long)]
    pub json: bool,
}

/// The M85 scanner adapter (T1: "secret scanning").
struct M85Scanner;

impl EntrySecretScanner for M85Scanner {
    fn scan_entry(&self, entry_name: &str, text: &str) -> Vec<braid_store::inspection::SecretHint> {
        let options = ScanOptions::default();
        let report = scan_text(text, entry_name, &options);
        report
            .findings
            .iter()
            .map(|finding| braid_store::inspection::SecretHint {
                rule_id: finding.rule_id.clone(),
                entry: entry_name.to_string(),
            })
            .collect()
    }
}

/// Runs the `braid snapshot` invocation.
///
/// # Errors
///
/// [`anyhow::Error`] for usage problems and any export failure.
pub fn run_snapshot_command(args: &[String]) -> Result<()> {
    let parsed: Vec<String> = std::iter::once("snapshot".to_string())
        .chain(args.iter().cloned())
        .collect();
    let args = SnapshotArgs::try_parse_from(&parsed)
        .map_err(|err| anyhow::anyhow!("{}", err.render().ansi()))?;
    run_snapshot(&args)
}

/// The injectable handler.
///
/// # Errors
///
/// [`anyhow::Error`] for usage problems and any export failure.
pub fn run_snapshot(args: &SnapshotArgs) -> Result<()> {
    let mut request = SnapshotRequest::new(&args.repo, args.repo_name());
    request.extra_ignores.clone_from(&args.ignores);
    if let Some(previous) = &args.incremental_from {
        request.incremental_from = Some(SnapshotManifest::from_zip_bytes(&read_file(previous)?)?);
    }
    if let Some(forge) = &args.forge {
        let caps = capabilities_by_name(forge)
            .ok_or_else(|| anyhow::anyhow!("unknown forge preset {forge}"))?;
        request.upload_ready = caps.supports(ForgeCapability::FileUpload);
    }
    if let Some(base) = &args.base_commit {
        let diff =
            DiffService::global().diff_trees(&args.repo, base, "HEAD", DiffRequest::default())?;
        let paths = diff
            .files
            .iter()
            .filter(|file| file.kind != braid_git::diff::FileChangeKind::Deleted)
            .map(|file| file.path.clone())
            .collect();
        request.mode = SnapshotMode::Selected {
            paths,
            base_commit: Some(base.clone()),
        };
    } else if args.mode == SnapshotModeArg::Selected {
        request.mode = SnapshotMode::Selected {
            paths: args.paths.clone(),
            base_commit: None,
        };
    }
    let exporter = ZipSnapshotExporter::new(SnapshotLimits::default())
        .with_secret_scanner(Arc::new(M85Scanner));
    let output = exporter.export(&request)?;
    if args.json {
        println!("{}", String::from_utf8_lossy(&output.manifest.to_json()?));
        return Ok(());
    }
    let out = args.out.clone().unwrap_or_else(|| {
        let mut name = args.repo_name();
        name.push_str("-snapshot.zip");
        PathBuf::from(name)
    });
    std::fs::write(&out, &output.zip_bytes)?;
    println!(
        "# snapshot: {} bytes; sha256 {}; {} files, {} excluded{}; wrote {}",
        output.zip_bytes.len(),
        output.manifest.sha256,
        output.manifest.files.len(),
        output.manifest.excluded.len(),
        if output.manifest.truncated {
            "; truncated"
        } else {
            ""
        },
        out.display()
    );
    Ok(())
}

impl SnapshotArgs {
    /// The repository display name.
    fn repo_name(&self) -> String {
        self.name.clone().unwrap_or_else(|| {
            self.repo.file_name().map_or_else(
                || "repo".to_string(),
                |name| name.to_string_lossy().into_owned(),
            )
        })
    }
}

/// Reads a file (bounded by the OS file size; the manifest parse bounds
/// the rest).
fn read_file(path: &PathBuf) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|err| anyhow::anyhow!("read {}: {err}", path.display()))
}
