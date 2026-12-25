//! The `artifact.*` wire methods (M132, `docs/milestones/M132.md`): the
//! protocol surface for the M131 artifact store — the in-process surface
//! the browser capture milestone serves.
//!
//! M131's completion notes pin the contract ("the protocol `artifact.*`
//! wire methods land with M132 — the M131 APIs are the in-process surface
//! those methods serve"): the capture pipeline (the extension's queue, the
//! Drop Inbox sink, `artifact.zip_fetch`) lands captures through the
//! [`ArtifactService`]; this module serves the honest catalogue reads and
//! the user-action discard to every local client:
//!
//! - `artifact.list` — one bounded page over the captures (Read scope);
//! - `artifact.get` — one document, or an honest `null` (INV-15);
//! - `artifact.discard` — the lifecycle move (Act scope, INV-14 idempotent).
//!
//! M139 (`docs/milestones/M139.md`) extends the group with the artifact
//! inbox UI's surface: `artifact.preview` (the bounded tree/text payload,
//! Read), `artifact.path` (the stored path for copy/drag-out, Read) and
//! the file actions `artifact.open` / `artifact.reveal` / `artifact.export`
//! (Act scope over the daemon's opener seam; the export destination is the
//! daemon's Downloads directory — the peer never names a path).
//!
//! INV-01: every store/CAS touch runs inside `spawn_blocking` — the store
//! is sync SQLite plus filesystem. INV-10: the untrusted peer fields are
//! validated before any service is built (a rejected request never touches
//! the filesystem). The service provider is a seam: production resolves
//! [`default_service`] (the private run dir, the same construction as the
//! review-trigger worker), tests wire a temp-rooted service (M24
//! discipline).

use crate::protocol_v2::{RouteOutcome, V2Error, codes, error_envelope, params, result_envelope};
use anyhow::{Context as _, Result, anyhow};
use braid_proto::error_codes::{CodedError, ErrorCode};
use braid_proto::v2::{
    ArtifactApplyParams, ArtifactApplyPlanEntry, ArtifactApplyResult, ArtifactDiscardParams,
    ArtifactDiscardResult, ArtifactExportParams, ArtifactExportResult, ArtifactGetParams,
    ArtifactGetResult, ArtifactListParams, ArtifactListResult, ArtifactOpenParams,
    ArtifactOpenResult, ArtifactPathParams, ArtifactPathResult, ArtifactPreviewEntry,
    ArtifactPreviewParams, ArtifactPreviewResult, ArtifactRevealParams, ArtifactRevealResult,
    DEFAULT_ARTIFACT_LIST_LIMIT, MAX_ARTIFACT_PREVIEW_ENTRIES, MAX_ARTIFACT_PREVIEW_TEXT_BYTES,
    MAX_ARTIFACT_WIRE_FIELD_LEN,
};
use braid_store::artifacts::ArtifactService;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The production service provider (INV-01: the store opens off the async
/// runtime) — the same construction as the review-trigger worker: one
/// second SQLite handle on the private run dir over the default CAS root.
///
/// # Errors
///
/// [`anyhow::Error`] when the store or the CAS root fails to open.
pub async fn default_service() -> Result<Arc<ArtifactService>> {
    tokio::task::spawn_blocking(|| -> Result<Arc<ArtifactService>> {
        let (db, _notice) = braid_store::SqliteStore::open(&braid_store::default_db_path())?;
        let service = ArtifactService::new(
            &ArtifactService::default_root(),
            Arc::new(Mutex::new(Box::new(db))),
            None,
            Arc::new(braid_store::artifacts::DesktopOpener),
        )?;
        Ok(Arc::new(service))
    })
    .await
    .map_err(|err| anyhow!("artifact service task panicked: {err}"))?
}

/// The `artifact.*` catalogue arm (M132): one place, like the other
/// catalogue groups. The provider seam resolves the service only after the
/// params validate (REQ-022: params validated before side effects).
pub(crate) async fn route_artifacts(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &Value,
) -> Result<RouteOutcome, V2Error> {
    route_artifacts_with(v, id, method, raw_params, default_service).await
}

/// The routed arm over an injectable service provider (the test seam).
pub(crate) async fn route_artifacts_with<P, Fut>(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &Value,
    provider: P,
) -> Result<RouteOutcome, V2Error>
where
    P: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Arc<ArtifactService>>>,
{
    match method {
        "artifact.list" => {
            let p: ArtifactListParams = params(raw_params)?;
            if !p.limit_bounded() {
                return Err(V2Error::new(
                    codes::PARAMS_INVALID,
                    format!(
                        "artifact.list limit exceeds the page budget (max {})",
                        braid_proto::v2::MAX_ARTIFACT_LIST_LIMIT
                    ),
                ));
            }
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_artifact_list(&service, &p)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "artifact.get" => {
            let p: ArtifactGetParams = params(raw_params)?;
            validate_id_bounded(p.fields_bounded(), "artifact.get id")?;
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_artifact_get(&service, &p)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "artifact.discard" => {
            let p: ArtifactDiscardParams = params(raw_params)?;
            validate_id_bounded(p.fields_bounded(), "artifact.discard id")?;
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_artifact_discard(&service, &p)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "artifact.apply" => {
            let p: ArtifactApplyParams = params(raw_params)?;
            validate_id_bounded(
                p.id.chars().count() <= MAX_ARTIFACT_WIRE_FIELD_LEN,
                "artifact.apply id",
            )?;
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_artifact_apply(&service, &p)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        // M139 (`docs/milestones/M139.md`): the artifact inbox UI's reads
        // and actions — the bounded preview (T1) and the file actions (T2),
        // all gated and validated before the service is ever built.
        "artifact.preview" => {
            let p: ArtifactPreviewParams = params(raw_params)?;
            validate_id_bounded(p.fields_bounded(), "artifact.preview id")?;
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_artifact_preview(&service, &p)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "artifact.path" => {
            let p: ArtifactPathParams = params(raw_params)?;
            validate_id_bounded(p.fields_bounded(), "artifact.path id")?;
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_artifact_path(&service, &p)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "artifact.open" => {
            let p: ArtifactOpenParams = params(raw_params)?;
            validate_id_bounded(p.fields_bounded(), "artifact.open id")?;
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_artifact_open(&service, &p)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "artifact.reveal" => {
            let p: ArtifactRevealParams = params(raw_params)?;
            validate_id_bounded(p.fields_bounded(), "artifact.reveal id")?;
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_artifact_reveal(&service, &p)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "artifact.export" => {
            let p: ArtifactExportParams = params(raw_params)?;
            validate_id_bounded(p.fields_bounded(), "artifact.export id")?;
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_artifact_export(&service, &p)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        // Unreachable: the router arm matches exactly these methods.
        _ => Ok(RouteOutcome::Reply(error_envelope(
            v,
            id,
            codes::UNKNOWN_METHOD,
            &format!("unknown method '{method}' (see docs/protocol/v2.md §5)"),
        ))),
    }
}

/// `artifact.list` (M132): the bounded page over the captured artifacts,
/// newest first (the store's order). Blocking store work stays off the
/// async runtime (INV-01).
///
/// # Errors
///
/// The coded `E3004` error for an oversized limit; [`anyhow::Error`] for
/// storage failures.
pub async fn handle_artifact_list(
    service: &Arc<ArtifactService>,
    p: &ArtifactListParams,
) -> Result<ArtifactListResult> {
    if !p.limit_bounded() {
        return Err(anyhow::Error::new(coded_params(format!(
            "artifact.list limit exceeds the page budget (max {})",
            braid_proto::v2::MAX_ARTIFACT_LIST_LIMIT
        ))));
    }
    let limit = p.limit.map_or(
        usize::try_from(DEFAULT_ARTIFACT_LIST_LIMIT).unwrap_or(50),
        |value| usize::try_from(value).unwrap_or(50),
    );
    let artifacts = tokio::task::spawn_blocking({
        let service = Arc::clone(service);
        move || service.list(limit)
    })
    .await
    .map_err(|err| anyhow!("artifact.list task panicked: {err}"))?
    .context("artifact.list failed")?;
    Ok(ArtifactListResult { artifacts })
}

/// `artifact.get` (M132): the document, or an honest `null` (INV-15).
///
/// # Errors
///
/// [`anyhow::Error`] for storage failures.
pub async fn handle_artifact_get(
    service: &Arc<ArtifactService>,
    p: &ArtifactGetParams,
) -> Result<ArtifactGetResult> {
    validate_id(p.fields_bounded(), "artifact.get id")?;
    let id = p.id.clone();
    let service = Arc::clone(service);
    let artifact = tokio::task::spawn_blocking(move || service.get(&id))
        .await
        .map_err(|err| anyhow!("artifact.get task panicked: {err}"))?
        .context("artifact.get failed")?;
    Ok(ArtifactGetResult { artifact })
}

/// `artifact.apply` (M95 T2, `docs/milestones/M95.md`: the detail view's
/// "apply artifact" action): the M140/M141 pipeline over the protocol —
/// the same in-process seams the `braid artifacts apply` verb drives
/// (the M131 store read, the M133-bounded archive extraction, the M140
/// worktree apply, the M141 patch flow), without the app shelling out
/// (ADR 0020). INV-01: every git/store touch runs inside
/// `spawn_blocking`. INV-12: the dry run previews the plan and writes
/// nothing; sensitive and pipeline-critical paths refuse until
/// confirmed (the M141 T3/M158 T2 gates ride the options verbatim).
///
/// # Errors
///
/// The coded `E3004` error for an oversized id; [`anyhow::Error`] for
/// unknown artifacts, refused paths and git failures.
pub async fn handle_artifact_apply(
    service: &Arc<ArtifactService>,
    p: &ArtifactApplyParams,
) -> Result<ArtifactApplyResult> {
    validate_id(
        p.id.chars().count() <= MAX_ARTIFACT_WIRE_FIELD_LEN,
        "artifact.apply id",
    )?;
    let mode = braid_git::apply::ApplyMode::parse(&p.mode)
        .ok_or_else(|| anyhow!("unknown mode {:?} — overlay|replace|patch_only", p.mode))?;
    let repo = std::path::PathBuf::from(p.repo_path.trim());
    let service = Arc::clone(service);
    let params = p.clone();
    let outcome =
        tokio::task::spawn_blocking(move || apply_in_process(&service, &params, mode, &repo))
            .await
            .map_err(|err| anyhow!("artifact.apply task panicked: {err}"))??;
    Ok(outcome)
}

/// The applied-branch facts one successful pipeline run returns
/// (branch, worktree, base sha, head sha, the numstat summary).
type AppliedFacts = (String, std::path::PathBuf, String, String, Option<String>);

/// The blocking M140/M141 pipeline (one place, the CLI's `apply` shape
/// without the rendering). Returns the wire result; the dry run answers
/// the bounded plan and never records a mapping (INV-12).
fn apply_in_process(
    service: &ArtifactService,
    p: &ArtifactApplyParams,
    mode: braid_git::apply::ApplyMode,
    repo: &std::path::Path,
) -> Result<ArtifactApplyResult> {
    use braid_git::apply::{
        ApplyLimits, ApplyOptions, PlannedFile, apply_artifact, extract_archive,
    };
    use braid_git::health::ScanOptions;
    use braid_git::patch::{PatchOptions, apply_patch};
    use braid_model::artifact::{ArtifactKind, ArtifactState};

    let document = service
        .get(&p.id)?
        .ok_or_else(|| CodedError::new(ErrorCode::TargetNotFound, format!("no artifact {}", p.id)))
        .map_err(anyhow::Error::from)?;
    if document.state == ArtifactState::Discarded {
        anyhow::bail!(
            "artifact {} is discarded — un-discard it before applying",
            p.id
        );
    }
    let bytes = service.read_blob(&p.id)?;
    let session = document
        .source
        .session
        .clone()
        .unwrap_or_else(|| "wire".to_string());
    let short: String = document.sha256.chars().take(7).collect();
    let confirms = (p.confirm_sensitive, p.confirm_pipeline_critical);

    let result: Result<Option<AppliedFacts>> =
        if document.kind == ArtifactKind::Patch || document.kind == ArtifactKind::CodeBlock {
            // M141: the response text places through the patch flow (the
            // dry run is byte-exact — M141 A2).
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let options = PatchOptions {
                session_slug: &session,
                short: &short,
                mode,
                parent_dir: None,
                scan: ScanOptions::default(),
                confirm_sensitive: confirms.0,
                confirm_pipeline_critical: confirms.1,
                limits: braid_git::patch::PatchLimits::default(),
                dry_run: p.dry_run,
                fuzz: braid_git::patch::DEFAULT_FUZZ,
            };
            let report = apply_patch(repo, &text, &options)?;
            Ok(report
                .branch
                .clone()
                .zip(report.worktree_path.clone())
                .map(|(branch, worktree)| {
                    (
                        branch,
                        worktree,
                        report.base_sha.clone(),
                        report.head_sha.clone().unwrap_or_default(),
                        None,
                    )
                }))
        } else {
            // M140: archives extract through the bounded reader; single
            // files carry their capture name as the target path (refused
            // when hostile).
            let planned: Vec<PlannedFile> = if document.kind == ArtifactKind::Archive {
                extract_archive(&bytes, &ApplyLimits::default())?
            } else {
                let path = braid_git::apply::normalize_entry_path(&document.name)?;
                vec![PlannedFile {
                    path,
                    bytes: Some(bytes),
                }]
            };
            if p.dry_run {
                return Ok(ArtifactApplyResult {
                    applied: false,
                    branch: None,
                    worktree_path: None,
                    base_sha: None,
                    head_sha: None,
                    diff_stat: None,
                    plan: bounded_plan(&planned),
                });
            }
            let options = ApplyOptions {
                session_slug: &session,
                short: &short,
                mode,
                parent_dir: None,
                scan: ScanOptions::default(),
                confirm_sensitive: confirms.0,
                confirm_pipeline_critical: confirms.1,
                limits: ApplyLimits::default(),
            };
            let applied = apply_artifact(repo, &planned, &options)?;
            Ok(Some((
                applied.branch,
                applied.worktree_path,
                applied.base_sha,
                applied.head_sha,
                Some(applied.diff_stat),
            )))
        };

    let Some((branch, worktree_path, base_sha, head_sha, diff_stat)) = result? else {
        // The patch dry run answers the honest "nothing applied" result —
        // the patch report's plan rides nowhere on the wire (the M141
        // preview is the caller's `dry_run` loop).
        return Ok(ArtifactApplyResult {
            applied: false,
            branch: None,
            worktree_path: None,
            base_sha: None,
            head_sha: None,
            diff_stat: None,
            plan: Vec::new(),
        });
    };

    // M195's durable mapping rides the same `StoredArtifactApply` record
    // the CLI's `finish_apply` builds — the repair the unfinished
    // artifacts_wire refactor left at this call site (the function
    // signature moved to the record shape; the caller had not).
    record_apply_mapping(
        service,
        &braid_store::StoredArtifactApply {
            artifact_id: p.id.clone(),
            repo: repo.display().to_string(),
            branch: branch.clone(),
            worktree: worktree_path.display().to_string(),
            base_sha: base_sha.clone(),
            head_sha: head_sha.clone(),
            mode: mode.as_str().to_string(),
            applied_ms: braid_store::artifacts::now_ms(),
        },
        repo,
    );
    Ok(ArtifactApplyResult {
        applied: true,
        branch: Some(branch),
        worktree_path: Some(worktree_path.display().to_string()),
        base_sha: Some(base_sha),
        head_sha: Some(head_sha),
        diff_stat,
        plan: Vec::new(),
    })
}

/// The dry-run preview: the first planned paths, bounded (INV-13's page
/// shape — the wire never carries the full tree).
fn bounded_plan(planned: &[braid_git::apply::PlannedFile]) -> Vec<ArtifactApplyPlanEntry> {
    planned
        .iter()
        .take(50)
        .map(|file| ArtifactApplyPlanEntry {
            path: file.path.display().to_string(),
        })
        .collect()
}

/// The durable apply mapping (the CLI's `finish_apply` shape): the
/// `artifact_applies` upsert plus the best-effort M195 patch-id
/// provenance — a provenance failure never undoes the mapping.
fn record_apply_mapping(
    service: &ArtifactService,
    record: &braid_store::StoredArtifactApply,
    repo: &std::path::Path,
) {
    let Ok(recorded) = service.mark_applied(record) else {
        return;
    };
    let head_sha = record.head_sha.as_str();
    if recorded
        && !head_sha.is_empty()
        && let Ok(patch_id) =
            braid_git::provenance::commit_patch_id(std::path::Path::new(&record.worktree), head_sha)
        && !patch_id.is_empty()
    {
        // Best-effort provenance record: a store write failure here must
        // not fail the ingest answer (the provenance is re-recordable via
        // the artifact's re-capture path; the store keeps its own audit).
        let _ = service.record_provenance(&braid_store::ProvenanceRequest {
            artifact_id: &record.artifact_id,
            commit_sha: head_sha,
            patch_id: &patch_id,
            repo: &repo.display().to_string(),
            trailer: None,
        });
    }
}

/// `artifact.discard` (M132): the lifecycle move (Act scope); `false` when
/// the state already moved or the id is unknown (INV-14 idempotent).
///
/// # Errors
///
/// The coded `E3004` error for an oversized id; [`anyhow::Error`] for
/// storage failures.
pub async fn handle_artifact_discard(
    service: &Arc<ArtifactService>,
    p: &ArtifactDiscardParams,
) -> Result<ArtifactDiscardResult> {
    validate_id(p.fields_bounded(), "artifact.discard id")?;
    let id = p.id.clone();
    let service = Arc::clone(service);
    let discarded = tokio::task::spawn_blocking(move || {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        service.discard(&id, now_ms)
    })
    .await
    .map_err(|err| anyhow!("artifact.discard task panicked: {err}"))?
    .context("artifact.discard failed")?;
    Ok(ArtifactDiscardResult { discarded })
}

/// `artifact.preview` (M139 T1, `docs/milestones/M139.md`: "preview (tree,
/// diff, markdown, text) via Quick Look components"): the bounded preview
/// payload — archives answer the M134 central-directory tree (a page of
/// [`MAX_ARTIFACT_PREVIEW_ENTRIES`] rows plus the honest total/truncated
/// flags), patches answer `diff` and the text-flavored kinds answer
/// `markdown`/`text` with the content capped at
/// [`MAX_ARTIFACT_PREVIEW_TEXT_BYTES`]; non-UTF-8 bytes answer the honest
/// `unsupported` (INV-15). Unknown ids are the coded `TargetNotFound`
/// (the `artifact.get` null convention stays the existence check).
///
/// # Errors
///
/// The coded `E3004` error for an oversized id, the coded
/// `TargetNotFound` for an unknown id; [`anyhow::Error`] for storage or
/// inspection failures.
pub async fn handle_artifact_preview(
    service: &Arc<ArtifactService>,
    p: &ArtifactPreviewParams,
) -> Result<ArtifactPreviewResult> {
    validate_id(p.fields_bounded(), "artifact.preview id")?;
    let id = p.id.clone();
    let service = Arc::clone(service);
    let preview = tokio::task::spawn_blocking(move || preview_in_process(&service, &id))
        .await
        .map_err(|err| anyhow!("artifact.preview task panicked: {err}"))??;
    Ok(preview)
}

/// The blocking preview build (INV-01): one store read + one bounded
/// inspection/text slice — the A1 budget ("< 300 ms" for a 5 000-entry
/// archive) is pinned by `tests/artifacts_wire.rs` and
/// `benches/artifact_preview_criterion.rs`.
fn preview_in_process(service: &ArtifactService, id: &str) -> Result<ArtifactPreviewResult> {
    use braid_model::artifact::ArtifactKind;
    use braid_store::inspection::{ArchiveInspector as _, InspectionLimits, ZipInspector};
    use std::io::Cursor;

    let document = service
        .get(id)?
        .ok_or_else(|| anyhow::Error::new(coded_missing(id)))?;
    let bytes = service.read_blob(id)?;
    if document.kind == ArtifactKind::Archive {
        let inspector = ZipInspector::new(InspectionLimits::default());
        let report = inspector.inspect(Box::new(Cursor::new(&bytes)))?;
        let entries = report
            .entries
            .iter()
            .take(MAX_ARTIFACT_PREVIEW_ENTRIES)
            .map(|entry| ArtifactPreviewEntry {
                name: entry.name.clone(),
                size: entry.uncompressed_size,
                is_dir: entry.is_dir,
            })
            .collect::<Vec<_>>();
        let entries_truncated =
            report.entries.len() > MAX_ARTIFACT_PREVIEW_ENTRIES || report.truncated;
        return Ok(ArtifactPreviewResult {
            artifact_id: id.to_string(),
            preview_kind: "tree".to_string(),
            entries,
            total_entries: u64::try_from(report.claimed_entries).unwrap_or(u64::MAX),
            entries_truncated,
            text: None,
            text_truncated: false,
        });
    }
    // The text-flavored kinds: `diff` for patches, `markdown`/`text` by the
    // capture name for the rest (the honest `unsupported` for non-UTF-8).
    let text_truncated = bytes.len() > MAX_ARTIFACT_PREVIEW_TEXT_BYTES;
    let end = bytes.len().min(MAX_ARTIFACT_PREVIEW_TEXT_BYTES);
    let mut bounded = end;
    // Step back off any UTF-8 continuation bytes so the slice ends on a
    // char boundary (a multi-byte tail never splits mid-character).
    while bounded < bytes.len() && (bytes[bounded] & 0xC0) == 0x80 {
        bounded -= 1;
    }
    let text = std::str::from_utf8(&bytes[..bounded])
        .ok()
        .map(str::to_string);
    let preview_kind = if text.is_none() {
        "unsupported"
    } else if document.kind == ArtifactKind::Patch {
        "diff"
    } else if document.name.to_ascii_lowercase().ends_with(".md") {
        "markdown"
    } else {
        "text"
    };
    Ok(ArtifactPreviewResult {
        artifact_id: id.to_string(),
        preview_kind: preview_kind.to_string(),
        entries: Vec::new(),
        total_entries: 0,
        entries_truncated: false,
        text,
        text_truncated,
    })
}

/// `artifact.path` (M139 T2 "Copy path"/drag-out): the stored file path
/// without side effects; an honest `null` for an unknown id (INV-15).
///
/// # Errors
///
/// The coded `E3004` error for an oversized id; [`anyhow::Error`] for
/// storage failures.
pub async fn handle_artifact_path(
    service: &Arc<ArtifactService>,
    p: &ArtifactPathParams,
) -> Result<ArtifactPathResult> {
    validate_id(p.fields_bounded(), "artifact.path id")?;
    let id = p.id.clone();
    let service = Arc::clone(service);
    let path = tokio::task::spawn_blocking(move || -> Result<Option<PathBuf>> {
        let Some(document) = service.get(&id)? else {
            return Ok(None);
        };
        Ok(Some(service.cas().blob_path(&document.sha256)?))
    })
    .await
    .map_err(|err| anyhow!("artifact.path task panicked: {err}"))??;
    Ok(ArtifactPathResult {
        path: path.map(|blob| blob.display().to_string()),
    })
}

/// `artifact.open` (M139 T2 "Open in editor"): the daemon's opener seam
/// opens the stored file; the answer carries the path for the UI's
/// copy/status affordance. Unknown ids are the coded `TargetNotFound`.
///
/// # Errors
///
/// The coded `E3004` error for an oversized id, the coded
/// `TargetNotFound` for an unknown id; [`anyhow::Error`] when the
/// platform spawn fails.
pub async fn handle_artifact_open(
    service: &Arc<ArtifactService>,
    p: &ArtifactOpenParams,
) -> Result<ArtifactOpenResult> {
    validate_id(p.fields_bounded(), "artifact.open id")?;
    let id = p.id.clone();
    let service = Arc::clone(service);
    let path = tokio::task::spawn_blocking(move || -> Result<PathBuf> {
        service.open(&id)?;
        let document = service
            .get(&id)?
            .ok_or_else(|| anyhow::Error::new(coded_missing(&id)))?;
        service.cas().blob_path(&document.sha256)
    })
    .await
    .map_err(|err| anyhow!("artifact.open task panicked: {err}"))??;
    Ok(ArtifactOpenResult {
        path: path.display().to_string(),
    })
}

/// `artifact.reveal` (M139 T2 "Reveal"): the daemon's opener seam reveals
/// the stored file in the platform file manager. Unknown ids are the
/// coded `TargetNotFound`.
///
/// # Errors
///
/// The coded `E3004` error for an oversized id, the coded
/// `TargetNotFound` for an unknown id; [`anyhow::Error`] when the
/// platform spawn fails.
pub async fn handle_artifact_reveal(
    service: &Arc<ArtifactService>,
    p: &ArtifactRevealParams,
) -> Result<ArtifactRevealResult> {
    validate_id(p.fields_bounded(), "artifact.reveal id")?;
    let id = p.id.clone();
    let service = Arc::clone(service);
    let path = tokio::task::spawn_blocking(move || -> Result<PathBuf> {
        service.reveal(&id)?;
        let document = service
            .get(&id)?
            .ok_or_else(|| anyhow::Error::new(coded_missing(&id)))?;
        service.cas().blob_path(&document.sha256)
    })
    .await
    .map_err(|err| anyhow!("artifact.reveal task panicked: {err}"))??;
    Ok(ArtifactRevealResult {
        path: path.display().to_string(),
    })
}

/// `artifact.export` (M139 T2 "Export"): copies the blob out of the CAS
/// into the daemon's Downloads directory (the sanitized capture name, the
/// service's staged `.part` → atomic rename). The peer never names the
/// destination (INV-10/INV-12); tests drive the dest-injected seam.
///
/// # Errors
///
/// The coded `E3004` error for an oversized id; [`anyhow::Error`] for
/// storage or filesystem failures.
pub async fn handle_artifact_export(
    service: &Arc<ArtifactService>,
    p: &ArtifactExportParams,
) -> Result<ArtifactExportResult> {
    validate_id(p.fields_bounded(), "artifact.export id")?;
    let dest = dirs::download_dir()
        .ok_or_else(|| anyhow!("could not resolve the Downloads directory for the export"))?;
    handle_artifact_export_with_dest(service, p, &dest).await
}

/// The dest-injected export seam (the test deterministic path; M24).
///
/// # Errors
///
/// See [`handle_artifact_export`].
pub async fn handle_artifact_export_with_dest(
    service: &Arc<ArtifactService>,
    p: &ArtifactExportParams,
    dest: &Path,
) -> Result<ArtifactExportResult> {
    validate_id(p.fields_bounded(), "artifact.export id")?;
    let id = p.id.clone();
    let service = Arc::clone(service);
    let dest = dest.to_path_buf();
    let path = tokio::task::spawn_blocking(move || service.export(&id, &dest))
        .await
        .map_err(|err| anyhow!("artifact.export task panicked: {err}"))?
        .context("artifact.export failed")?;
    Ok(ArtifactExportResult {
        path: path.display().to_string(),
    })
}

/// The coded `TargetNotFound` for an unknown artifact id (the action
/// verbs' honest missing answer, `docs/protocol/v2.md` §9).
fn coded_missing(id: &str) -> CodedError {
    CodedError::new(ErrorCode::TargetNotFound, format!("no artifact {id}"))
}

/// The INV-10 id guard (route level): an oversized untrusted id is the
/// coded validation error, rejected before any store touch (REQ-022).
fn validate_id_bounded(bounded: bool, field: &str) -> Result<(), V2Error> {
    if bounded {
        return Ok(());
    }
    Err(V2Error::new(
        codes::PARAMS_INVALID,
        format!(
            "{field} exceeds the field budget (max {} chars)",
            braid_proto::v2::MAX_ARTIFACT_WIRE_FIELD_LEN
        ),
    ))
}

/// The INV-10 id guard (handler level): the coded `E3004` validation error
/// so the typed handlers stay `anyhow`-typed for direct callers.
fn validate_id(bounded: bool, field: &str) -> Result<()> {
    if bounded {
        return Ok(());
    }
    Err(anyhow::Error::new(coded_params(format!(
        "{field} exceeds the field budget (max {} chars)",
        braid_proto::v2::MAX_ARTIFACT_WIRE_FIELD_LEN
    ))))
}

/// The coded `E3004` validation error (`docs/protocol/v2.md` §9).
fn coded_params(message: String) -> CodedError {
    CodedError::new(ErrorCode::ParamsInvalid, message)
}

#[cfg(test)]
mod tests {
    use super::{ArtifactService, handle_artifact_list};
    use braid_proto::v2::ArtifactListParams;
    use braid_store::InMemoryStore;
    use braid_store::artifacts::NoopOpener;
    use std::sync::{Arc, Mutex};

    fn temp_service() -> anyhow::Result<ArtifactService> {
        let tmp = tempfile::tempdir()?;
        let cas_root = tmp.path().join("cas");
        std::mem::forget(tmp);
        ArtifactService::new(
            &cas_root,
            Arc::new(Mutex::new(Box::new(InMemoryStore::new()))),
            None,
            Arc::new(NoopOpener),
        )
    }

    /// The route-level budget rejection never builds the service (REQ-022)
    /// — covered in `tests/artifacts_wire.rs`; here the typed handler's
    /// honest default page rides through.
    #[tokio::test]
    async fn list_defaults_to_the_catalogue_page_size() -> anyhow::Result<()> {
        let service = Arc::new(temp_service()?);
        let empty = handle_artifact_list(&service, &ArtifactListParams { limit: None }).await?;
        assert!(empty.artifacts.is_empty(), "the fresh store lists nothing");
        Ok(())
    }
}
