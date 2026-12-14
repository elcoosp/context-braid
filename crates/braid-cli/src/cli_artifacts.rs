//! The `braid artifacts` subcommand (M131 T3/T4, `docs/milestones/M131.md`):
//! the local CLI over the artifact service — list, inspect, ingest (the
//! T4 backwards-compatibility path for existing archive files), discard,
//! export, prune, apply (the M140 pipeline into an isolated worktree,
//! with the M141 patch/code-block flow riding the same verb). Every verb
//! runs against the private run directory's CAS and the default store;
//! nothing scans, uploads or deletes without the explicit invocation
//! (INV-12: the destructive prune needs `--yes`, the apply is previewable
//! with `--dry-run` and refuses sensitive paths unless confirmed).

use anyhow::Result;
use braid_git::apply::{
    ApplyLimits, ApplyMode, ApplyOptions, PlannedFile, apply_artifact, extract_archive,
};
use braid_git::health::ScanOptions;
use braid_git::patch::{PatchOptions, apply_patch};
use braid_model::artifact::{ArtifactKind, ArtifactState};
use braid_store::artifacts::{ArtifactService, DesktopOpener, PruneReport};
use braid_store::{SqliteStore, StoredArtifactApply, default_db_path};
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
    /// Apply one artifact into an isolated worktree on
    /// `braid/<session>/<short>` (M140 T1; patch/code-block artifacts ride
    /// the M141 flow). Never touches the user's checkout (A1).
    Apply {
        /// The artifact id.
        id: String,
        /// The repository to apply into.
        #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
        repo: PathBuf,
        /// The deletion semantics (`overlay` keeps unrelated files,
        /// `replace` mirrors the artifact's tree, `patch_only` honours the
        /// patch's own deletions).
        #[arg(long, value_name = "MODE", default_value = "overlay")]
        mode: String,
        /// Preview the plan without writing anything (INV-12; for patch
        /// artifacts the preview is byte-exact — M141 A2).
        #[arg(long)]
        dry_run: bool,
        /// Confirm credential-shaped paths (M141 T3: "refuse sensitive
        /// paths unless confirmed").
        #[arg(long)]
        confirm_sensitive: bool,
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
        ArtifactsCommand::Apply {
            id,
            repo,
            mode,
            dry_run,
            confirm_sensitive,
        } => apply(service, id, repo, mode, *dry_run, *confirm_sensitive),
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

/// **M140/M141** — applies one artifact into its isolated worktree
/// (`docs/milestones/M140.md` T1, `docs/milestones/M141.md` T1-T3):
/// archives extract through the bounded reader, patch/code-block
/// artifacts ride the M141 placement flow, and the outcome records the
/// durable artifact ↔ worktree ↔ branch mapping plus the `applied` state.
///
/// # Errors
///
/// [`anyhow::Error`] for unknown artifacts/modes and every refusal the
/// pipelines surface (hostile/sensitive paths, the secret gate, git).
fn apply(
    service: &ArtifactService,
    id: &str,
    repo: &Path,
    mode: &str,
    dry_run: bool,
    confirm_sensitive: bool,
) -> Result<()> {
    let mode = ApplyMode::parse(mode)
        .ok_or_else(|| anyhow::anyhow!("unknown mode {mode:?} — overlay|replace|patch_only"))?;
    let document = service
        .get(id)?
        .ok_or_else(|| anyhow::anyhow!("no artifact {id}"))?;
    if document.state == ArtifactState::Discarded {
        anyhow::bail!("artifact {id} is discarded — un-discard it before applying");
    }
    let bytes = service.read_blob(id)?;
    let session = document
        .source
        .session
        .clone()
        .unwrap_or_else(|| "cli".to_string());
    let short = document.sha256.chars().take(7).collect::<String>();

    if document.kind == ArtifactKind::Patch || document.kind == ArtifactKind::CodeBlock {
        // M141: the response text places through the patch flow (A2: the
        // dry run is byte-exact).
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let options = PatchOptions {
            session_slug: &session,
            short: &short,
            mode,
            parent_dir: None,
            scan: ScanOptions::default(),
            confirm_sensitive,
            limits: braid_git::patch::PatchLimits::default(),
            dry_run,
            fuzz: braid_git::patch::DEFAULT_FUZZ,
        };
        let report = apply_patch(repo, &text, &options)?;
        render_patch_report(&report);
        let applied =
            report
                .branch
                .clone()
                .zip(report.worktree_path.clone())
                .map(|(branch, worktree)| AppliedBranch {
                    branch,
                    worktree,
                    base_sha: report.base_sha.clone(),
                    head_sha: report.head_sha.clone().unwrap_or_default(),
                });
        return finish_apply(service, id, repo, mode, dry_run, applied.as_ref());
    }

    // M140: archives extract through the bounded reader; single files
    // carry their capture name as the target path (refused when hostile).
    let planned: Vec<PlannedFile> = if document.kind == ArtifactKind::Archive {
        extract_archive(&bytes, &ApplyLimits::default())?
    } else {
        let path = braid_git::apply::normalize_entry_path(&document.name)?;
        vec![PlannedFile {
            path,
            bytes: Some(bytes),
        }]
    };
    if dry_run {
        println!(
            "dry run: {} file(s) would land on branch braid/{session}/{short} (mode {})",
            planned.len(),
            mode.as_str()
        );
        for file in planned.iter().take(10) {
            println!("  {}", file.path.display());
        }
        if planned.len() > 10 {
            println!("  … {} more", planned.len() - 10);
        }
        return Ok(());
    }
    let options = ApplyOptions {
        session_slug: &session,
        short: &short,
        mode,
        parent_dir: None,
        scan: ScanOptions::default(),
        confirm_sensitive,
        limits: ApplyLimits::default(),
    };
    let outcome = apply_artifact(repo, &planned, &options)?;
    println!(
        "applied {} onto {} (worktree {}, +{} files, −{} files{})",
        id,
        outcome.branch,
        outcome.worktree_path.display(),
        outcome.files_written,
        outcome.files_deleted,
        if outcome.committed {
            String::new()
        } else {
            ", no changes".to_string()
        }
    );
    println!("{}", outcome.diff_stat);
    finish_apply(
        service,
        id,
        repo,
        mode,
        dry_run,
        Some(&AppliedBranch {
            branch: outcome.branch,
            worktree: outcome.worktree_path,
            base_sha: outcome.base_sha,
            head_sha: outcome.head_sha,
        }),
    )
}

/// Renders the M141 patch report (the plan the dry run previews and the
/// apply realizes — byte-identical, A2).
fn render_patch_report(report: &braid_git::patch::PatchReport) {
    let verb = if report.dry_run { "dry run" } else { "applied" };
    println!(
        "{verb}: {} file(s) applied, {} conflict(s)",
        report.applied_count, report.conflict_count
    );
    for file in &report.files {
        match &file.status {
            braid_git::patch::PatchStatus::Applied => {
                println!("  {} ({:?})", file.path, file.confidence);
                for warning in &file.warnings {
                    println!("    warning: {warning}");
                }
            }
            braid_git::patch::PatchStatus::Conflict { reason } => {
                println!("  {} CONFLICT: {reason}", file.path);
            }
        }
    }
}

/// The apply pipelines' shared result: where the artifact landed and the
/// commits that identify the branch state (the mapping's payload).
struct AppliedBranch {
    branch: String,
    worktree: PathBuf,
    base_sha: String,
    head_sha: String,
}

/// Records the durable mapping after a real (non-dry) apply — the M140
/// T3 store seam the cockpit reads the applied state from.
fn finish_apply(
    service: &ArtifactService,
    id: &str,
    repo: &Path,
    mode: ApplyMode,
    dry_run: bool,
    applied: Option<&AppliedBranch>,
) -> Result<()> {
    if dry_run {
        return Ok(());
    }
    let Some(applied) = applied else {
        anyhow::bail!("the apply produced no worktree to record");
    };
    // The base/head commits the pipelines report are authoritative; a
    // reused branch (T3 re-apply) refreshes the same mapping row.
    let record = StoredArtifactApply {
        artifact_id: id.to_string(),
        repo: repo.display().to_string(),
        branch: applied.branch.clone(),
        worktree: applied.worktree.display().to_string(),
        base_sha: applied.base_sha.clone(),
        head_sha: applied.head_sha.clone(),
        mode: mode.as_str().to_string(),
        applied_ms: braid_store::artifacts::now_ms(),
    };
    if service.mark_applied(&record)? {
        println!("recorded the apply mapping for {id}");
    } else {
        anyhow::bail!("artifact {id} vanished while applying");
    }
    Ok(())
}
