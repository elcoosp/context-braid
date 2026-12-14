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
use braid_git::provenance::{relink_plan, scan_patch_ids};
use braid_git::response::{parse_blocks_json, plan_patch_text};
use braid_model::artifact::{Artifact, ArtifactKind, ArtifactState};
use braid_store::artifacts::{ArtifactService, DesktopOpener, PruneReport};
use braid_store::provenance::{ProvenanceRequest, aggregate_report, export_jsonl};
use braid_store::store::{ProvenanceQuery, ProvenanceRelink};
use braid_store::{SqliteStore, StoredArtifactApply, StoredArtifactReview, default_db_path};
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
        /// Confirm pipeline-critical paths — CI config, custom hooks dirs
        /// and shell rc files (M158 T2: blocked by default).
        #[arg(long)]
        confirm_pipeline_critical: bool,
        /// Run the M142 review loop in the fresh worktree right after the
        /// mapping lands (T3's "on apply" trigger) and record the result.
        #[arg(long)]
        review: bool,
    },
    /// Review one applied artifact (M142 T3's manual trigger,
    /// `docs/milestones/M142.md`): runs the worktree's detected checks
    /// (build → lint → test) under the scrubbed-env tier and records the
    /// pass/fail status with the first failure excerpt.
    Review {
        /// The artifact id (its apply mapping names the worktree).
        id: String,
        /// The per-step deadline in milliseconds (default 120 s).
        #[arg(long, value_name = "MS", default_value_t = 120_000)]
        timeout_ms: u64,
    },
    /// Undo one applied artifact (M144 T1, `docs/milestones/M144.md`):
    /// the one-click revert — deletes the branch/worktree behind the
    /// safety checks (protected branches, uncommitted work) and records
    /// the `undo` entry in the provenance ledger.
    Undo {
        /// The artifact id (its apply mapping names the branch/worktree).
        id: String,
        /// Confirm the discard of uncommitted work in the worktree
        /// (INV-12: nothing is silently destroyed).
        #[arg(long)]
        confirm_dirty: bool,
    },
    /// The "what did this agent change?" view (M144 T2): one artifact's
    /// operations — apply, review, publish, undo — with the commits and
    /// worktree each touched.
    History {
        /// The artifact id.
        id: String,
    },
    /// The audit log (M144 T3): list the provenance ledger, export it
    /// as JSONL, or prune it past the retention horizon (destructive:
    /// needs `--yes`).
    Ledger {
        /// Export the ledger to this JSONL file instead of printing.
        #[arg(long, value_name = "FILE", value_hint = clap::ValueHint::FilePath)]
        export: Option<PathBuf>,
        /// Prune entries older than this many ms (destructive: needs
        /// `--yes`).
        #[arg(long, value_name = "MS")]
        prune_ms: Option<u64>,
        /// The explicit confirmation the prune demands (INV-12).
        #[arg(long)]
        yes: bool,
    },
    /// Publish one applied artifact (M143 T1/T2/T3,
    /// `docs/milestones/M143.md`): amend the tip (the M84 draft), push
    /// the artifact branch to `origin` and open the PR with provenance.
    /// Protected branches demand `--confirm-protected` (T2); the
    /// attribution trailer is off by default (T3).
    Publish {
        /// The artifact id (its apply mapping names the worktree).
        id: String,
        /// The PR base branch (default `main`).
        #[arg(long, value_name = "BRANCH", default_value = "main")]
        base: String,
        /// The PR title (default: the drafted conventional subject).
        #[arg(long, value_name = "TEXT")]
        title: Option<String>,
        /// The attribution trailer, e.g. `Co-authored-by: Braid Agent
        /// <agent@contextbraid.local>` (T3; off by default).
        #[arg(long, value_name = "TRAILER")]
        trailer: Option<String>,
        /// The PR labels (repeatable; T1 defaults).
        #[arg(long, value_name = "LABEL")]
        label: Vec<String>,
        /// The PR assignees (repeatable; T1 defaults).
        #[arg(long, value_name = "USER")]
        assignee: Vec<String>,
        /// Plan everything, touch nothing (T2).
        #[arg(long)]
        dry_run: bool,
        /// Confirm the protected-branch push (T2).
        #[arg(long)]
        confirm_protected: bool,
    },
    /// Apply the sanitized blocks of an agent's last response (M148 T3,
    /// `docs/milestones/M148.md`): the extension's `EXTRACT_LAST_RESPONSE`
    /// export (a JSON document of `{kind, language, path_hint, text}`
    /// blocks) renders into the M141 patch pipeline's path-annotated
    /// fences. Command blocks are data — they are skipped and never
    /// executed (T2). Store-free by design (A2: the response is persisted
    /// only when the user saves an artifact); `braid artifacts apply`
    /// covers the saved-artifact path.
    ApplyResponse {
        /// The repository to apply into.
        #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
        repo: PathBuf,
        /// The JSON file holding the sanitized blocks; `-` reads stdin.
        #[arg(long, value_name = "FILE", value_hint = clap::ValueHint::FilePath)]
        blocks: PathBuf,
        /// The deletion semantics (`patch_only` honors the fences; the
        /// overlay/replace archive semantics do not apply to fences).
        #[arg(long, value_name = "MODE", default_value = "patch_only")]
        mode: String,
        /// Preview the plan without writing anything (INV-12).
        #[arg(long)]
        dry_run: bool,
        /// Confirm credential-shaped paths (the M141 T3 gate).
        #[arg(long)]
        confirm_sensitive: bool,
        /// Confirm pipeline-critical paths — CI config, custom hooks dirs
        /// and shell rc files (M158 T2: blocked by default).
        #[arg(long)]
        confirm_pipeline_critical: bool,
    },
    /// The agent provenance report (M195 T1, `docs/milestones/M195.md`):
    /// which agent produced which commits, per platform/repo.
    ProvenanceReport {
        /// Only rows for this repository.
        #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
        repo: Option<String>,
        /// Only rows recorded at or after this epoch-ms.
        #[arg(long, value_name = "MS")]
        since_ms: Option<u64>,
        /// Only rows recorded at or before this epoch-ms.
        #[arg(long, value_name = "MS")]
        until_ms: Option<u64>,
        /// The newest-first read cap (INV-13).
        #[arg(long, value_name = "N", default_value_t = 100)]
        limit: usize,
    },
    /// The provenance audit export (M195 T2): one JSON line per row,
    /// ids/shas/platform labels only — privacy-safe by default.
    ProvenanceExport {
        /// The destination JSONL file.
        #[arg(long, value_name = "FILE", value_hint = clap::ValueHint::FilePath)]
        out: PathBuf,
        /// Only rows for this repository.
        #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
        repo: Option<String>,
        /// Only rows recorded at or after this epoch-ms.
        #[arg(long, value_name = "MS")]
        since_ms: Option<u64>,
        /// Only rows recorded at or before this epoch-ms.
        #[arg(long, value_name = "MS")]
        until_ms: Option<u64>,
        /// The newest-first read cap (INV-13).
        #[arg(long, value_name = "N", default_value_t = 10_000)]
        limit: usize,
    },
    /// Re-links the provenance ledger after a history rewrite (M195 T3):
    /// the repo's commits are scanned for their stable patch-ids and the
    /// rows follow their rewritten commits (A1: >= 95 % re-linked).
    ProvenanceRebuild {
        /// The repository whose commits are scanned.
        #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
        repo: PathBuf,
        /// The scan bound (INV-13).
        #[arg(long, value_name = "N", default_value_t = braid_git::provenance::DEFAULT_REBUILD_MAX_COMMITS)]
        max_commits: usize,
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
            confirm_pipeline_critical,
            review,
        } => apply(
            service,
            id,
            repo,
            mode,
            *dry_run,
            ApplyConfirms {
                confirm_sensitive: *confirm_sensitive,
                confirm_pipeline_critical: *confirm_pipeline_critical,
            },
            *review,
        ),
        ArtifactsCommand::Review { id, timeout_ms } => review(service, id, *timeout_ms),
        ArtifactsCommand::Undo { id, confirm_dirty } => undo_verb(service, id, *confirm_dirty),
        ArtifactsCommand::History { id } => history_verb(service, id),
        ArtifactsCommand::Ledger {
            export,
            prune_ms,
            yes,
        } => ledger_verb(service, export.as_deref(), *prune_ms, *yes),
        ArtifactsCommand::Publish {
            id,
            base,
            title,
            trailer,
            label,
            assignee,
            dry_run,
            confirm_protected,
        } => publish_artifact_verb(
            service,
            &PublishVerbArgs {
                id,
                base,
                title: title.as_deref(),
                trailer: trailer.as_deref(),
                labels: label,
                assignees: assignee,
                dry_run: *dry_run,
                confirm_protected: *confirm_protected,
            },
        ),
        ArtifactsCommand::ApplyResponse {
            repo,
            blocks,
            mode,
            dry_run,
            confirm_sensitive,
            confirm_pipeline_critical,
        } => apply_response(
            repo,
            blocks,
            mode,
            *dry_run,
            ApplyConfirms {
                confirm_sensitive: *confirm_sensitive,
                confirm_pipeline_critical: *confirm_pipeline_critical,
            },
        ),
        ArtifactsCommand::ProvenanceReport {
            repo,
            since_ms,
            until_ms,
            limit,
        } => provenance_report(
            service,
            repo.as_deref(),
            *since_ms,
            *until_ms,
            *limit,
            args.json,
        ),
        ArtifactsCommand::ProvenanceExport {
            out,
            repo,
            since_ms,
            until_ms,
            limit,
        } => provenance_export(
            service,
            out,
            &ProvenanceQuery {
                repo: repo.clone(),
                since_ms: *since_ms,
                until_ms: *until_ms,
                limit: *limit,
            },
        ),
        ArtifactsCommand::ProvenanceRebuild { repo, max_commits } => {
            provenance_rebuild(service, repo, *max_commits)
        }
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
        // T2: the render joins the review status when one exists (the
        // review rides its own record; the M6 schema stays untouched).
        let review = service.review_record(id)?;
        println!("{}", artifact_status_json(&artifact, review.as_ref())?);
        return Ok(());
    }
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
    if let Some(review) = service.review_record(id)? {
        println!("  review: {} ({} ms)", review.status, review.duration_ms);
        if let Some(excerpt) = &review.first_failure {
            println!("  first failure: {}", excerpt.replace('\n', " | "));
        }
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

/// The M141/M158 confirm flags the apply verbs thread through: the
/// credential override (M141 T3) and the pipeline-critical override
/// (M158 T2) stay independent — an artifact may confirm one class and
/// not the other.
#[derive(Debug, Clone, Copy, Default)]
struct ApplyConfirms {
    /// Confirm credential-shaped paths (M141 T3).
    confirm_sensitive: bool,
    /// Confirm pipeline-critical paths (M158 T2).
    confirm_pipeline_critical: bool,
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
    confirms: ApplyConfirms,
    review: bool,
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
            confirm_sensitive: confirms.confirm_sensitive,
            confirm_pipeline_critical: confirms.confirm_pipeline_critical,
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
        return finish_apply(service, id, repo, mode, dry_run, applied.as_ref(), review);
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
        confirm_sensitive: confirms.confirm_sensitive,
        confirm_pipeline_critical: confirms.confirm_pipeline_critical,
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
        review,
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
/// T3 store seam the cockpit reads the applied state from. When
/// `run_review` is set (T3's "on apply" trigger), the M142 loop runs in
/// the fresh worktree right after the mapping lands.
fn finish_apply(
    service: &ArtifactService,
    id: &str,
    repo: &Path,
    mode: ApplyMode,
    dry_run: bool,
    applied: Option<&AppliedBranch>,
    run_review: bool,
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
        // M195 T1 (`docs/milestones/M195.md`): the mapping lands with its
        // agent provenance — the patch-id is the stable identity that
        // survives history rewrites (T3's re-link key). Best-effort: a
        // missing git plumbing failure must not undo the mapping.
        if !applied.head_sha.is_empty() {
            match braid_git::provenance::commit_patch_id(&applied.worktree, &applied.head_sha) {
                Ok(patch_id) if !patch_id.is_empty() => {
                    match service.record_provenance(&ProvenanceRequest {
                        artifact_id: id,
                        commit_sha: &applied.head_sha,
                        patch_id: &patch_id,
                        repo: &repo.display().to_string(),
                        trailer: None,
                    }) {
                        // Both boolean outcomes are accepted (recorded vs.
                        // already-present); only transport errors warn.
                        Ok(_) => {}
                        Err(error) => {
                            tracing::warn!(artifact = %id, error = %error, "provenance recording skipped (M195 T1)");
                        }
                    }
                }
                _ => {
                    tracing::warn!(artifact = %id, "patch-id unavailable; provenance row skipped (M195 T1)");
                }
            }
        }
    } else {
        anyhow::bail!("artifact {id} vanished while applying");
    }
    if run_review {
        review(service, id, REVIEW_DEFAULT_TIMEOUT_MS)?;
    }
    Ok(())
}

/// The SHA-256 short the response branch name carries (the patch text's
/// identity, the CAS convention's mirror for a store-free payload).
fn response_short(patch_text: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(patch_text.as_bytes());
    braid_model::plugins::hex_encode(&digest)
        .chars()
        .take(7)
        .collect()
}

/// **M148 T3** — applies the sanitized blocks of an agent's last
/// response (`docs/milestones/M148.md`): parse the JSON document with
/// bounds (INV-13), plan the patch text (commands are skipped, never
/// executed — T2), and drive the M141 `apply_patch` pipeline. Store-free
/// by design (A2: a full response is persisted only when the user saves
/// an artifact — the blocks file itself is the not-saved path).
///
/// # Errors
///
/// [`anyhow::Error`] for unreadable/malformed block documents (`E3004`),
/// a commands-only plan (the honest refusal), unknown modes, and any
/// pipeline failure.
fn apply_response(
    repo: &Path,
    blocks_path: &Path,
    mode: &str,
    dry_run: bool,
    confirms: ApplyConfirms,
) -> Result<()> {
    let json = if blocks_path.as_os_str() == "-" {
        let mut buffer = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut buffer)
            .map_err(|error| anyhow::anyhow!("E3004: reading the blocks from stdin: {error}"))?;
        buffer
    } else {
        std::fs::read_to_string(blocks_path)
            .map_err(|error| anyhow::anyhow!("E3004: reading {}: {error}", blocks_path.display()))?
    };
    let blocks = parse_blocks_json(&json)?;
    let mode = ApplyMode::parse(mode)
        .ok_or_else(|| anyhow::anyhow!("unknown mode {mode:?} — overlay|replace|patch_only"))?;
    let plan = plan_patch_text(&blocks);
    if plan.applied_blocks == 0 {
        anyhow::bail!(
            "E3004: no applicable code blocks — {} command(s) are never executed, {} block(s) had no path hint",
            plan.skipped_commands,
            plan.skipped_hintless
        );
    }
    println!(
        "planned {} block(s): {} applied, {} command(s) skipped (never executed), {} without a path hint",
        plan.applied_blocks + plan.skipped_commands + plan.skipped_hintless,
        plan.applied_blocks,
        plan.skipped_commands,
        plan.skipped_hintless
    );
    let patch_text = plan.patch_text.clone();
    let short = response_short(&patch_text);
    let options = PatchOptions {
        session_slug: "response",
        short: &short,
        mode,
        parent_dir: None,
        scan: ScanOptions::default(),
        confirm_sensitive: confirms.confirm_sensitive,
        confirm_pipeline_critical: confirms.confirm_pipeline_critical,
        limits: braid_git::patch::PatchLimits::default(),
        dry_run,
        fuzz: braid_git::patch::DEFAULT_FUZZ,
    };
    let report = apply_patch(repo, &patch_text, &options)?;
    render_patch_report(&report);
    Ok(())
}

/// **M195 T1** — the provenance report: per-platform/per-repo counts and
/// the rows themselves (A2: the report derives from the same rows the
/// store returns).
///
/// # Errors
///
/// [`anyhow::Error`] for storage failures.
fn provenance_report(
    service: &ArtifactService,
    repo: Option<&str>,
    since_ms: Option<u64>,
    until_ms: Option<u64>,
    limit: usize,
    json: bool,
) -> Result<()> {
    let query = ProvenanceQuery {
        repo: repo.map(str::to_string),
        since_ms,
        until_ms,
        limit,
    };
    let entries = service.provenance(&query)?;
    let report = aggregate_report(entries);
    if json {
        println!("{}", serde_json::to_string(&report)?);
        return Ok(());
    }
    println!("provenance: {} commit(s)", report.total);
    for (platform, count) in &report.per_platform {
        println!("  {platform}: {count}");
    }
    for (repo, count) in &report.per_repo {
        println!("  {repo}: {count}");
    }
    for entry in &report.entries {
        println!(
            "  {} {} {} {}",
            entry.at_ms, entry.platform, entry.artifact_id, entry.commit_sha
        );
    }
    Ok(())
}

/// **M195 T2** — the audit export: one JSON line per row; the shape has
/// no content field, so the privacy default is structural.
///
/// # Errors
///
/// [`anyhow::Error`] for storage or file failures.
fn provenance_export(service: &ArtifactService, out: &Path, query: &ProvenanceQuery) -> Result<()> {
    let entries = service.provenance(query)?;
    std::fs::write(out, export_jsonl(&entries))
        .map_err(|error| anyhow::anyhow!("E3004: writing {}: {error}", out.display()))?;
    println!(
        "exported {} provenance row(s) to {}",
        entries.len(),
        out.display()
    );
    Ok(())
}

/// **M195 T3** — the rebuild: scan the repo's commits for their stable
/// patch-ids, match the ledger rows and re-link them to the rewritten
/// commits (A1: >= 95 % of entries re-link after a rebase).
///
/// # Errors
///
/// [`anyhow::Error`] for git or storage failures.
fn provenance_rebuild(service: &ArtifactService, repo: &Path, max_commits: usize) -> Result<()> {
    let identities = service.provenance_patch_ids()?;
    let rows: Vec<(String, String, String)> = identities
        .iter()
        .map(|row| {
            (
                row.artifact_id.clone(),
                row.patch_id.clone(),
                row.commit_sha.clone(),
            )
        })
        .collect();
    let scan = scan_patch_ids(repo, max_commits)?;
    let candidates = relink_plan(&rows, &scan);
    let updates: Vec<ProvenanceRelink> = candidates
        .iter()
        .filter_map(|candidate| {
            identities
                .iter()
                .find(|row| row.patch_id == candidate.patch_id)
                .map(|row| ProvenanceRelink {
                    artifact_id: row.artifact_id.clone(),
                    patch_id: candidate.patch_id.clone(),
                    new_commit_sha: candidate.new_commit_sha.clone(),
                })
        })
        .collect();
    println!(
        "rebuild: scanned {} commit(s), {} of {} row(s) re-linked",
        scan.len(),
        candidates.len(),
        rows.len()
    );
    let moved = service.relink_provenance(&updates)?;
    for update in &updates {
        println!("  {} → {}", update.patch_id, update.new_commit_sha);
    }
    println!("re-linked {moved} row(s)");
    Ok(())
}

/// The default per-step deadline (M142 T1: long enough for a workspace
/// test run, short enough that a hung step cannot wedge the verb).
pub const REVIEW_DEFAULT_TIMEOUT_MS: u64 = 120_000;

/// **M142 T3 (manual)** — reviews one applied artifact: the worktree
/// comes from the durable apply mapping, the plan from detection (or the
/// per-repo `.braid-review.toml`), the run from the scrubbed-env loop;
/// the verdict records as the artifact's review status.
///
/// # Errors
///
/// [`anyhow::Error`] for unknown/unapplied artifacts (an honest refusal:
/// there is no worktree to check yet), the loop's cancel/missing-worktree
/// errors, and any storage failure.
fn review(service: &ArtifactService, id: &str, timeout_ms: u64) -> Result<()> {
    let report = run_review_for_artifact(service, id, timeout_ms)?;
    println!(
        "review {}: {} step(s), {} ms",
        report.status.as_str(),
        report.steps.len(),
        report.duration_ms
    );
    for step in &report.steps {
        println!(
            "  {} {} ({} ms)",
            step.label,
            step.status.as_str(),
            step.duration_ms
        );
    }
    if let Some(excerpt) = &report.first_failure {
        println!("  first failure:");
        for line in excerpt.lines() {
            println!("    {line}");
        }
    }
    Ok(())
}

/// The shared review runner behind the manual verb and the on-apply
/// trigger: resolves the worktree from the apply mapping, detects the
/// plan, runs the loop and records the result through the store seam.
fn run_review_for_artifact(
    service: &ArtifactService,
    id: &str,
    timeout_ms: u64,
) -> Result<braid_git::review::ReviewReport> {
    let mapping = service.apply_record(id)?.ok_or_else(|| {
        anyhow::anyhow!(
            "artifact {id} has no apply mapping — review needs an applied artifact (apply it first)"
        )
    })?;
    let worktree = PathBuf::from(&mapping.worktree);
    let plan = braid_git::review::detect_commands(&worktree)?;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mut options = braid_git::review::ReviewOptions::new(&cancel);
    options.per_step_timeout =
        std::time::Duration::from_millis(timeout_ms.clamp(1, REVIEW_DEFAULT_TIMEOUT_MS * 60));
    let report = braid_git::review::run_review(&worktree, &plan.steps, &options, &mut |_| {})?;
    let summary = match report.status {
        braid_git::review::ReviewStatus::NoCommands => "no review commands detected".to_string(),
        _ => format!(
            "{} of {} step(s) passed",
            report
                .steps
                .iter()
                .filter(|step| matches!(step.status, braid_git::review::StepStatus::Passed))
                .count(),
            report.steps.len()
        ),
    };
    let record = StoredArtifactReview {
        artifact_id: id.to_string(),
        status: report.status.as_str().to_string(),
        summary,
        first_failure: report.first_failure.clone(),
        log: report.steps.iter().fold(String::new(), |mut acc, step| {
            acc.push_str("$ ");
            acc.push_str(&step.program);
            acc.push('\n');
            acc.push_str(&step.log);
            acc.push('\n');
            acc
        }),
        duration_ms: report.duration_ms,
        reviewed_ms: braid_store::artifacts::now_ms(),
    };
    if !service.mark_reviewed(&record)? {
        anyhow::bail!("artifact {id} vanished while recording the review");
    }
    Ok(report)
}

/// The T2 render: the artifact document joined with its review status as
/// one JSON object ("show results as a status on the artifact"). The
/// review rides its own record — the M6 wire schema stays untouched.
///
/// # Errors
///
/// [`anyhow::Error`] when serialization fails.
pub fn artifact_status_json(
    document: &Artifact,
    review: Option<&StoredArtifactReview>,
) -> Result<String> {
    #[derive(serde::Serialize)]
    struct ReviewStatusView<'a> {
        status: &'a str,
        summary: &'a str,
        first_failure: &'a Option<String>,
        duration_ms: u64,
        reviewed_ms: u64,
    }
    #[derive(serde::Serialize)]
    struct DocumentView<'a> {
        #[serde(flatten)]
        document: &'a Artifact,
        review: Option<ReviewStatusView<'a>>,
    }
    let view = DocumentView {
        document,
        review: review.map(|record| ReviewStatusView {
            status: record.status.as_str(),
            summary: record.summary.as_str(),
            first_failure: &record.first_failure,
            duration_ms: record.duration_ms,
            reviewed_ms: record.reviewed_ms,
        }),
    };
    Ok(serde_json::to_string(&view)?)
}

/// The M143 publish verb (T1/T2/T3): resolves the applied mapping, the
/// drafts and the forge provider, runs the pipeline and records the
/// `artifact.published` event with the PR URL.
///
/// # Errors
///
/// [`anyhow::Error`] for unknown/unapplied artifacts, the pipeline's
/// actionable refusals (protected branch, auth, hooks) and the forge's
/// typed errors.
/// The publish verb's argument bundle (the M0 lint convention: no
/// `#[allow]` outside the lints config, so the ten verb arguments ride
/// one struct).
struct PublishVerbArgs<'a> {
    id: &'a str,
    base: &'a str,
    title: Option<&'a str>,
    trailer: Option<&'a str>,
    labels: &'a [String],
    assignees: &'a [String],
    dry_run: bool,
    confirm_protected: bool,
}

fn publish_artifact_verb(service: &ArtifactService, args: &PublishVerbArgs<'_>) -> Result<()> {
    use braid_git::PublishOptions;
    use braid_git::forge_registry::{
        ForgeHostOverrides, forge_for_remote, parse_remote_for_registry,
    };
    let PublishVerbArgs {
        id,
        base,
        title,
        trailer,
        labels,
        assignees,
        dry_run,
        confirm_protected,
    } = args;
    let mapping = service.apply_record(id)?.ok_or_else(|| {
        anyhow::anyhow!("artifact {id} has no apply mapping — publish needs an applied artifact (apply it first)")
    })?;
    let worktree = PathBuf::from(&mapping.worktree);
    let repo = PathBuf::from(&mapping.repo);
    let document = service
        .get(id)?
        .ok_or_else(|| anyhow::anyhow!("no artifact {id}"))?;
    let short = document.sha256.chars().take(7).collect::<String>();
    let default_title = format!("braid: publish artifact {short}");
    let title = title.unwrap_or(default_title.as_str());
    let diff = std::process::Command::new("git")
        .args(["diff", "--stat", &format!("{}...HEAD", mapping.base_sha)])
        .current_dir(&worktree)
        .output()
        .map_or_else(
            |_| String::new(),
            |out| String::from_utf8_lossy(&out.stdout).into_owned(),
        );
    let body = format!(
        "Automated publish of artifact {id} (`{}`)\n\n```\n{}\n```",
        document.name,
        diff.trim()
    );
    let protected_branches: Vec<String> = std::process::Command::new("git")
        .args(["config", "--get-all", "braid.protectedBranches"])
        .current_dir(&repo)
        .output()
        .map_or_else(
            |_| Vec::new(),
            |out| {
                String::from_utf8_lossy(&out.stdout)
                    .split_whitespace()
                    .map(str::to_string)
                    .collect()
            },
        );
    let amend_message = trailer.is_some().then(|| format!("braid: publish artifact {short}\n\nAutomated publish of the artifact's reviewed change."));
    let options = PublishOptions {
        repo: repo.as_path(),
        worktree: worktree.as_path(),
        branch: mapping.branch.as_str(),
        base_branch: base,
        title,
        body: body.as_str(),
        pr_labels: labels.to_vec(),
        pr_assignees: assignees.to_vec(),
        trailer: trailer.map(str::to_string),
        amend_message,
        dry_run: *dry_run,
        confirm_protected: *confirm_protected,
        protected_branches,
        forge_ref: None,
    };
    // The forge client resolves from the repo's origin through the M79
    // registry; the runtime drives the async trait call off the
    // command's sync surface (INV-01).
    let outcome = tokio::runtime::Runtime::new()?.block_on(async {
        let remote_url = std::process::Command::new("git")
            .args(["remote", "get-url", "origin"])
            .current_dir(&repo)
            .output()
            .map_or_else(|_| String::new(), |out| String::from_utf8_lossy(&out.stdout).into_owned());
        let Some(parsed) = parse_remote_for_registry(remote_url.trim()) else {
            anyhow::bail!(
                "the origin remote ({}) does not resolve to a forge repository — publish needs a forge-backed remote",
                remote_url.trim()
            );
        };
        let overrides = ForgeHostOverrides::from_config_v2(&braid_model::config_v2::ForgeV2::default());
        let forge = forge_for_remote(&parsed, &overrides);
        braid_git::publish_artifact(&options, forge.as_ref()).await
    })?;
    if *dry_run {
        println!(
            "dry run: the publish would push {} and open the PR",
            mapping.branch
        );
        return Ok(());
    }
    println!(
        "published {} → PR #{} ({})",
        id, outcome.pr_number, outcome.pr_url
    );
    println!(
        "commit {} (signing {})",
        outcome.commit_sha, outcome.signing
    );
    if service.mark_published(id, &outcome.pr_url, &outcome.commit_sha)? {
        println!("recorded the artifact.published event");
    }
    Ok(())
}

/// **M144 T1 (one-click revert)** — undoes one applied artifact: the
/// safety checks run first (protected branches from the repo's
/// `braid.protectedBranches` config, uncommitted work), then the
/// worktree/branch removal, then the ledger's `undo` entry.
///
/// # Errors
///
/// [`anyhow::Error`] for unknown/unapplied artifacts and the pipeline's
/// typed refusals (protected, dirty, missing worktree).
fn undo_verb(service: &ArtifactService, id: &str, confirm_dirty: bool) -> Result<()> {
    use braid_git::undo::{UndoOptions, undo_apply};
    let mapping = service.apply_record(id)?.ok_or_else(|| {
        anyhow::anyhow!("artifact {id} has no apply mapping — undo needs an applied artifact")
    })?;
    let repo = PathBuf::from(&mapping.repo);
    let protected_branches: Vec<String> = std::process::Command::new("git")
        .args(["config", "--get-all", "braid.protectedBranches"])
        .current_dir(&repo)
        .output()
        .map_or_else(
            |_| Vec::new(),
            |out| {
                String::from_utf8_lossy(&out.stdout)
                    .split_whitespace()
                    .map(str::to_string)
                    .collect()
            },
        );
    let outcome = undo_apply(
        &repo,
        &mapping.branch,
        &UndoOptions {
            protected_branches,
            confirm_dirty,
        },
    )?;
    if service.mark_undone(id, &mapping.branch, &outcome.base_sha)? {
        println!(
            "undone {}: removed {} (base {}); the ledger records the revert",
            id, mapping.branch, outcome.base_sha
        );
    }
    Ok(())
}

/// **M144 T2** — the aggregation view: one artifact's operations
/// (apply → review → publish → undo), each with the commits and the
/// worktree it touched, oldest first.
///
/// # Errors
///
/// [`anyhow::Error`] for unknown artifacts and storage failures.
fn history_verb(service: &ArtifactService, id: &str) -> Result<()> {
    let document = service
        .get(id)?
        .ok_or_else(|| anyhow::anyhow!("no artifact {id}"))?;
    println!(
        "{} {} {}",
        document.id,
        document.kind.as_str(),
        document.state.as_str()
    );
    if let Some(mapping) = service.apply_record(id)? {
        println!(
            "  apply: {} base {} → {} in {}",
            mapping.branch, mapping.base_sha, mapping.head_sha, mapping.worktree
        );
    }
    let entries: Vec<_> = service
        .ledger(512)?
        .into_iter()
        .filter(|entry| entry.artifact_id == id)
        .collect();
    for entry in entries.iter().rev() {
        println!(
            "  {} [{}] {} (base {} → {})",
            entry.operation, entry.at_ms, entry.detail, entry.base_sha, entry.result_sha
        );
    }
    if let Some(review) = service.review_record(id)? {
        println!(
            "  review status: {} ({} ms)",
            review.status, review.duration_ms
        );
    }
    Ok(())
}

/// **M144 T3** — the audit log surface: print the newest entries,
/// export them as JSONL, or prune past the retention horizon
/// (destructive: needs `--yes`, INV-12).
///
/// # Errors
///
/// [`anyhow::Error`] for IO and storage failures.
fn ledger_verb(
    service: &ArtifactService,
    export: Option<&Path>,
    prune_ms: Option<u64>,
    yes: bool,
) -> Result<()> {
    if let Some(ms) = prune_ms {
        if !yes {
            anyhow::bail!("the ledger prune is destructive — rerun with --yes (INV-12)");
        }
        let pruned = service.prune_ledger(ms, braid_store::artifacts::now_ms())?;
        println!("pruned {pruned} ledger entries");
        return Ok(());
    }
    let entries = service.ledger(512)?;
    if let Some(dest) = export {
        let mut lines = String::new();
        for entry in &entries {
            lines.push_str(&serde_json::to_string(entry)?);
            lines.push('\n');
        }
        std::fs::write(dest, lines)?;
        println!("exported {} entries to {}", entries.len(), dest.display());
        return Ok(());
    }
    for entry in &entries {
        println!(
            "{} [{}] {} {} {} {} {}",
            entry.at_ms,
            entry.operation,
            entry.artifact_id,
            entry.detail,
            entry.base_sha,
            entry.result_sha,
            entry.worktree
        );
    }
    Ok(())
}
