//! The `braid artifacts` subcommand (M131 T3/T4, `docs/milestones/M131.md`):
//! the local CLI over the artifact service — list, inspect, ingest (the
//! T4 backwards-compatibility path for existing archive files), discard,
//! export, prune. Every verb runs against the private run directory's
//! CAS and the default store; nothing scans, uploads or deletes without
//! the explicit invocation (INV-12: the destructive prune needs `--yes`).

use anyhow::Result;
use braid_model::artifact::ArtifactKind;
use braid_store::artifacts::{ArtifactService, DesktopOpener, PruneReport};
use braid_store::{SqliteStore, default_db_path};
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The `braid artifacts` argument surface (T3/T4): one verb per
/// invocation, so the destructive one carries its own confirmation.
#[derive(Debug, Parser)]
#[command(name = "braid artifacts", about = "Manage the local artifact store")]
pub struct ArtifactsArgs {
    /// The verb to run.
    #[command(subcommand)]
    pub command: ArtifactsCommand,
    /// Emit machine-readable JSON instead of a human table.
    #[arg(long, global = true)]
    pub json: bool,
}

/// The `braid artifacts` verbs (T3 `list/get/discard/export` + the T2
/// retention `prune` + the T4 user-actioned `ingest`).
#[derive(Debug, Subcommand)]
pub enum ArtifactsCommand {
    /// List the stored artifacts (newest first).
    List,
    /// Ingest every archive in this directory (T4: an explicit user
    /// action — nothing scans on its own).
    Ingest {
        /// The directory whose archives ingest.
        #[arg(value_name = "DIR", value_hint = clap::ValueHint::AnyPath)]
        dir: PathBuf,
        /// The repository the ingested artifacts belong to.
        #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
        repo: Option<String>,
        /// The artifact kind the ingests carry (default `archive`).
        #[arg(long, value_name = "KIND")]
        kind: Option<String>,
    },
    /// Show one artifact's metadata document.
    Get {
        /// The artifact id.
        id: String,
    },
    /// Discard one artifact (state only; retention owns deletes).
    Discard {
        /// The artifact id.
        id: String,
    },
    /// Export one artifact's blob under its capture name.
    Export {
        /// The artifact id.
        id: String,
        /// The destination directory (default the current directory).
        #[arg(long, value_name = "DIR", value_hint = clap::ValueHint::AnyPath)]
        to: Option<PathBuf>,
    },
    /// Prune discarded artifacts past the retention horizon (destructive:
    /// needs `--yes`).
    Prune {
        /// The retention horizon in milliseconds.
        #[arg(long, value_name = "MS", default_value_t = 7 * 24 * 60 * 60 * 1000)]
        older_than_ms: u64,
        /// The explicit confirmation the delete demands (INV-12).
        #[arg(long)]
        yes: bool,
    },
}

/// Runs the `braid artifacts` invocation against the default store and
/// CAS root.
///
/// # Errors
///
/// [`anyhow::Error`] for usage problems and any storage failure.
pub fn run_artifacts_command(args: &[String]) -> Result<()> {
    let parsed: Vec<String> = std::iter::once("artifacts".to_string())
        .chain(args.iter().cloned())
        .collect();
    let args = ArtifactsArgs::try_parse_from(&parsed)
        .map_err(|err| anyhow::anyhow!("{}", err.render().ansi()))?;
    let (db, _notice) = SqliteStore::open(&default_db_path())?;
    let service = ArtifactService::new(
        &ArtifactService::default_root(),
        Arc::new(Mutex::new(Box::new(db))),
        None,
        Arc::new(DesktopOpener),
    )?;
    run_artifacts(&args, &service)
}

/// The injectable handler (tests run it against an in-memory store).
///
/// # Errors
///
/// [`anyhow::Error`] for usage problems and any storage failure.
pub fn run_artifacts(args: &ArtifactsArgs, service: &ArtifactService) -> Result<()> {
    match &args.command {
        ArtifactsCommand::List => list(service, args.json),
        ArtifactsCommand::Ingest { dir, repo, kind } => {
            ingest_dir(service, dir, repo.as_deref(), kind.as_deref())
        }
        ArtifactsCommand::Get { id } => get(service, id, args.json),
        ArtifactsCommand::Discard { id } => discard(service, id),
        ArtifactsCommand::Export { id, to } => {
            let dest = to
                .clone()
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
            export(service, id, &dest)
        }
        ArtifactsCommand::Prune { older_than_ms, yes } => prune(service, *older_than_ms, *yes),
    }
}

fn list(service: &ArtifactService, json: bool) -> Result<()> {
    let artifacts = service.list(100)?;
    if json {
        println!("{}", serde_json::to_string(&artifacts)?);
        return Ok(());
    }
    if artifacts.is_empty() {
        println!("no artifacts stored");
        return Ok(());
    }
    for artifact in artifacts {
        let traced = if artifact.is_unassigned() {
            "unassigned"
        } else {
            artifact
                .location
                .repo
                .as_deref()
                .or(artifact.source.session.as_deref())
                .unwrap_or("")
        };
        println!(
            "{} {:9} {:>9}B {:8} {}",
            artifact.id,
            artifact.kind.as_str(),
            artifact.size,
            artifact.state.as_str(),
            traced
        );
    }
    Ok(())
}

fn ingest_dir(
    service: &ArtifactService,
    dir: &Path,
    repo: Option<&str>,
    kind: Option<&str>,
) -> Result<()> {
    let kind = match kind {
        None => ArtifactKind::Archive,
        Some(name) => ArtifactKind::parse(name).ok_or_else(|| {
            anyhow::anyhow!("unknown kind {name:?} — archive|patch|file|code_block|context_pack")
        })?,
    };
    let results = service.ingest_directory(dir, repo, kind)?;
    let mut ingested = 0_usize;
    let mut deduped = 0_usize;
    let mut failed = Vec::new();
    for result in results {
        match result {
            Ok(artifact) => {
                ingested += 1;
                if artifact.deduped.is_existing() {
                    deduped += 1;
                }
            }
            Err(err) => failed.push(format!("{err}")),
        }
    }
    println!(
        "ingested {ingested} (deduped {deduped}) from {}",
        dir.display()
    );
    for failure in &failed {
        println!("  failed: {failure}");
    }
    Ok(())
}

fn get(service: &ArtifactService, id: &str, json: bool) -> Result<()> {
    let artifact = service
        .get(id)?
        .ok_or_else(|| anyhow::anyhow!("no artifact {id}"))?;
    if json {
        println!("{}", serde_json::to_string(&artifact)?);
    } else {
        println!(
            "{} {} {} {}B",
            artifact.id,
            artifact.kind.as_str(),
            artifact.state.as_str(),
            artifact.size
        );
        println!("  name: {}", artifact.name);
        println!("  sha256: {}", artifact.sha256);
        println!(
            "  session: {}",
            artifact.source.session.as_deref().unwrap_or("(unassigned)")
        );
        println!(
            "  repo: {}",
            artifact.location.repo.as_deref().unwrap_or("(unassigned)")
        );
    }
    Ok(())
}

fn discard(service: &ArtifactService, id: &str) -> Result<()> {
    let at_ms = braid_store::artifacts::now_ms();
    if service.discard(id, at_ms)? {
        println!("discarded {id} (retention owns the delete)");
    } else {
        println!("no artifact {id}");
    }
    Ok(())
}

fn export(service: &ArtifactService, id: &str, dest: &Path) -> Result<()> {
    let written = service.export(id, dest)?;
    println!("exported {id} to {}", written.display());
    Ok(())
}

fn prune(service: &ArtifactService, older_than_ms: u64, yes: bool) -> Result<()> {
    if !yes {
        // INV-12: destructive operations are confirmable.
        return Err(anyhow::anyhow!(
            "prune deletes artifacts — rerun with --yes (horizon {older_than_ms} ms)"
        ));
    }
    let report: PruneReport = service.prune(older_than_ms, braid_store::artifacts::now_ms())?;
    println!(
        "pruned {} rows and {} blobs",
        report.rows_removed, report.blobs_removed
    );
    Ok(())
}
