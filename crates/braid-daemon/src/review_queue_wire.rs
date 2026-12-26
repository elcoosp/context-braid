//! The `queue.*` wire methods (M159, `docs/milestones/M159.md`): the
//! review queue's protocol surface — the keyboard-driven triage queue for
//! finished agent work ("next artifact → review → apply/discard", T1).
//!
//! The queue is a derived view over the durable artifact store, not a
//! second ledger: the received/inspected/applied artifacts that are
//! neither discarded nor published *are* the queue (INV-15: the honest
//! state is computed from the single source of truth, so a decision made
//! in the artifact inbox, the CLI or the cockpit leaves the queue with no
//! reconciliation pass, and the queue survives restarts because the
//! artifacts table does — A2). The T1 ordering joins the store rows with
//! the dashboard snapshot's repo focus and M75 branch-CI signal through
//! the pure [`braid_model::review_queue::ReviewQueueItem::ordering_key`].
//!
//! - `queue.list` (Read) — the bounded page in the shared order + counts;
//! - `queue.view` (Read) — the T2 time-boxed review payload: the artifact
//!   document, the M134 safety verdict, the M142 test record and the M83
//!   diff stats side by side (absent panes are honest `null`s, INV-15);
//! - `queue.decide` (Act) — the one-key actions and the batch operations:
//!   apply rides [`crate::artifacts_wire::handle_artifact_apply`] (the
//!   M140/M141 pipeline, the INV-12 gates verbatim), discard rides
//!   [`crate::artifacts_wire::handle_artifact_discard`], run tests rides
//!   the M142 runner over the applied worktree — each id answers its own
//!   [`QueueDecisionOutcome`], a batch never stops at the first refusal
//!   (INV-14). T3: every accepted terminal decision records its queue
//!   wait on the [`REVIEW_DECISION_MS`] histogram — the input M186's
//!   completion notes explicitly deferred to this row.
//!
//! INV-01: every store/CAS/git touch runs inside `spawn_blocking`. The
//! service provider is a seam (the [`crate::artifacts_wire::default_service`]
//! construction); tests wire a temp-rooted service and an injectable
//! review runner (M24 discipline).

use crate::artifacts_wire::{default_service, handle_artifact_apply, handle_artifact_discard};
use crate::metrics::REVIEW_DECISION_MS;
use crate::protocol_v2::{RouteOutcome, V2Error, codes, params, result_envelope};
use anyhow::{Result, anyhow};
use braid_model::artifact::ArtifactState;
use braid_model::domain::ProjectWorkspace;
use braid_model::review_queue::{
    CiSignal, QueueDecision, REVIEW_TIMEBOX_BUDGET_MS, ReviewQueueItem,
};
use braid_proto::error_codes::{CodedError, ErrorCode};
use braid_proto::v2::{
    MAX_QUEUE_BATCH, QueueCounts, QueueDecideParams, QueueDecideResult, QueueDecisionOutcome,
    QueueDiffStats, QueueDiffSummary, QueueListParams, QueueListResult, QueueReviewSummary,
    QueueViewParams, QueueViewResult,
};
use braid_store::StoredArtifactApply;
use braid_store::artifacts::ArtifactService;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

/// The ledger scan bound for the published set (INV-13): the queue reads
/// the newest 4096 ledger rows to learn which artifacts are already
/// published — the M144 retention prunes older rows anyway, so a bounded
/// scan is consistent with the ledger's own design.
const QUEUE_LEDGER_SCAN: usize = 4096;

/// The T1 ordering inputs the route assembles from the dashboard snapshot
/// ("priority by repo focus, CI status, age"); the handlers take them
/// explicitly so the tests pin the join without a live registry.
#[derive(Debug, Clone, Default)]
pub struct QueueInputs {
    /// The repo labels/paths with a focused tab right now.
    pub focused_repos: BTreeSet<String>,
    /// The folded CI signal per repo label/path (M75 `branch_ci`).
    pub ci_by_repo: BTreeMap<String, CiSignal>,
}

impl QueueInputs {
    /// Assembles the inputs from one dashboard snapshot (T1: a repo is
    /// focused when one of its tabs is; the CI signal folds the M75
    /// payload's state token). Both the repo name and the path index the
    /// maps — the artifacts carry labels, the projects carry both.
    #[must_use]
    pub fn from_projects(projects: &[ProjectWorkspace]) -> Self {
        let mut inputs = Self::default();
        for project in projects {
            if project.tabs.iter().any(|tab| tab.is_focused) {
                inputs.focused_repos.insert(project.repo_name.clone());
                inputs.focused_repos.insert(project.repo_path.clone());
            }
            let Some(ci) = project.branch_ci.as_ref() else {
                continue;
            };
            let signal = CiSignal::fold(&ci.state);
            inputs.ci_by_repo.insert(project.repo_name.clone(), signal);
            inputs.ci_by_repo.insert(project.repo_path.clone(), signal);
        }
        inputs
    }

    /// The (focused, ci) pair for one artifact's repo label — unknown
    /// labels are unfocused with the honest [`CiSignal::Unknown`].
    #[must_use]
    pub fn for_repo(&self, repo: Option<&str>) -> (bool, CiSignal) {
        let Some(repo) = repo else {
            return (false, CiSignal::Unknown);
        };
        (
            self.focused_repos.contains(repo),
            self.ci_by_repo
                .get(repo)
                .copied()
                .unwrap_or(CiSignal::Unknown),
        )
    }
}

/// The `queue.*` catalogue arm (M159): one place, like the other
/// catalogue groups. The registry supplies the focus/CI snapshot; the
/// service provider resolves only after the params validate (REQ-022).
pub(crate) async fn route_review_queue(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &serde_json::Value,
    registry: &crate::actors::daemon::RegistryHandle,
) -> Result<RouteOutcome, V2Error> {
    route_review_queue_with(v, id, method, raw_params, registry, default_service).await
}

/// The routed arm over an injectable service provider (the test seam —
/// the `route_artifacts_with` convention): lib tests wire a temp-rooted
/// service and drive the routed arm over a real registry.
pub(crate) async fn route_review_queue_with<P, Fut>(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &serde_json::Value,
    registry: &crate::actors::daemon::RegistryHandle,
    provider: P,
) -> Result<RouteOutcome, V2Error>
where
    P: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Arc<ArtifactService>>>,
{
    match method {
        "queue.list" => {
            let p: QueueListParams = params(raw_params)?;
            if !p.limit_bounded() {
                return Err(V2Error::new(
                    codes::PARAMS_INVALID,
                    format!(
                        "queue.list limit exceeds the page budget (max {})",
                        braid_proto::v2::MAX_QUEUE_LIST_LIMIT
                    ),
                ));
            }
            let service = provider().await.map_err(V2Error::from)?;
            let inputs = snapshot_inputs(registry).await?;
            let result = handle_queue_list(&service, &inputs, &p)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "queue.view" => {
            let p: QueueViewParams = params(raw_params)?;
            if !p.fields_bounded() {
                return Err(V2Error::new(
                    codes::PARAMS_INVALID,
                    "queue.view id exceeds the wire field bound",
                ));
            }
            let service = provider().await.map_err(V2Error::from)?;
            let inputs = snapshot_inputs(registry).await?;
            let result = handle_queue_view(&service, &inputs, &p)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "queue.decide" => {
            let p: QueueDecideParams = params(raw_params)?;
            if !p.params_bounded() || p.ids.is_empty() {
                return Err(V2Error::new(
                    codes::PARAMS_INVALID,
                    format!(
                        "queue.decide needs 1..={MAX_QUEUE_BATCH} bounded ids (a one-key action is a batch of one)"
                    ),
                ));
            }
            if let Some(mode) = p.mode.as_deref()
                && braid_git::apply::ApplyMode::parse(mode).is_none()
            {
                return Err(V2Error::new(
                    codes::PARAMS_INVALID,
                    format!("unknown mode {mode:?} — overlay|replace|patch_only"),
                ));
            }
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_queue_decide(&service, &p)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        _ => Err(V2Error::new(
            codes::UNKNOWN_METHOD,
            format!("unknown queue method {method:?}"),
        )),
    }
}

/// The T1 inputs from the registry's published dashboard snapshot (the
/// M11 O(1) Arc load — the route never recomposes the dashboard).
async fn snapshot_inputs(
    registry: &crate::actors::daemon::RegistryHandle,
) -> Result<QueueInputs, V2Error> {
    let projects = crate::snapshot::dashboard_snapshot(registry)
        .await
        .map_err(V2Error::from)?;
    Ok(QueueInputs::from_projects(&projects))
}

/// Builds one triage row from the joined facts (the single row builder —
/// `queue.list` and `queue.view` render the same shape, INV-04).
fn queue_row(
    artifact: &braid_model::artifact::Artifact,
    branch: Option<String>,
    review_status: Option<String>,
    focused: bool,
    ci: CiSignal,
) -> ReviewQueueItem {
    ReviewQueueItem {
        artifact_id: artifact.id.clone(),
        name: artifact.name.clone(),
        kind: artifact.kind,
        state: artifact.state,
        repo: artifact.location.repo.clone(),
        branch,
        review_status,
        safety_verdict: artifact.safety_report.verdict,
        created_at_ms: artifact.created_at_ms,
        focused,
        ci,
    }
}

/// The queued page in the T1 order (T1): the derived view over the store
/// — non-discarded, non-published artifacts, the applied rows joined with
/// their M140 mapping, every row joined with its M142 verdict, sorted by
/// the one ordering key.
fn list_in_process(
    service: &ArtifactService,
    inputs: &QueueInputs,
    limit: u32,
) -> Result<QueueListResult> {
    let page = service.list(usize::try_from(limit).unwrap_or(usize::MAX))?;
    let published = published_ids(service)?;
    let mut items = Vec::with_capacity(page.len());
    for artifact in &page {
        if artifact.state == ArtifactState::Discarded || published.contains(&artifact.id) {
            continue;
        }
        let (focused, ci) = inputs.for_repo(artifact.location.repo.as_deref());
        let branch = if artifact.state == ArtifactState::Applied {
            service
                .apply_record(&artifact.id)?
                .map(|mapping| mapping.branch)
        } else {
            None
        };
        let review_status = service
            .review_record(&artifact.id)?
            .map(|record| record.status);
        items.push(queue_row(artifact, branch, review_status, focused, ci));
    }
    items.sort_by_key(ReviewQueueItem::ordering_key);
    let counts = QueueCounts {
        queued: u32::try_from(items.len()).unwrap_or(u32::MAX),
        focused: u32::try_from(items.iter().filter(|item| item.focused).count())
            .unwrap_or(u32::MAX),
        failing: u32::try_from(
            items
                .iter()
                .filter(|item| item.ci == CiSignal::Failing)
                .count(),
        )
        .unwrap_or(u32::MAX),
    };
    Ok(QueueListResult { items, counts })
}

/// The published artifact ids from the bounded ledger scan (the queue's
/// exclusion set — a published artifact left the triage flow for good).
fn published_ids(service: &ArtifactService) -> Result<HashSet<String>> {
    let ledger = service.ledger(QUEUE_LEDGER_SCAN)?;
    Ok(ledger
        .into_iter()
        .filter(|entry| entry.operation == "publish")
        .map(|entry| entry.artifact_id)
        .collect())
}

/// `queue.list` (Read): the bounded page in the T1 order + counts (INV-01:
/// the store reads run off the async runtime).
///
/// # Errors
///
/// [`anyhow::Error`] for storage failures.
pub async fn handle_queue_list(
    service: &Arc<ArtifactService>,
    inputs: &QueueInputs,
    p: &QueueListParams,
) -> Result<QueueListResult> {
    let limit = p.limit.unwrap_or(braid_proto::v2::DEFAULT_QUEUE_LIST_LIMIT);
    let service = Arc::clone(service);
    let inputs = inputs.clone();
    tokio::task::spawn_blocking(move || list_in_process(&service, &inputs, limit))
        .await
        .map_err(|err| anyhow!("queue.list task panicked: {err}"))?
}

/// The coded `not queued` answer (the E4000 state family): the id is
/// known-but-outside-the-queue, with the honest reason.
fn coded_not_queued(id: &str, reason: &str) -> CodedError {
    CodedError::new(
        ErrorCode::StateConflict,
        format!("artifact {id} is not in the review queue: {reason}"),
    )
}

/// The M83 diff stats over the applied branch's base..head pair —
/// content-free (the patch text stays on `diff.get`). A vanished
/// worktree or an unreadable repo propagates: the caller renders the
/// honest absence (INV-15).
fn diff_summary(mapping: &StoredArtifactApply) -> Result<QueueDiffSummary> {
    let result = braid_git::diff::DiffService::global().diff_trees(
        std::path::Path::new(&mapping.repo),
        &mapping.base_sha,
        &mapping.head_sha,
        braid_git::diff::DiffRequest::default(),
    )?;
    Ok(QueueDiffSummary {
        stats: QueueDiffStats {
            files_changed: result.stats.files_changed,
            additions: result.stats.additions,
            deletions: result.stats.deletions,
        },
        from_tree: result.from_tree.clone(),
        to_tree: result.to_tree.clone(),
    })
}

/// The T2 review payload for one queued id (INV-01): the row, the
/// document, the M142 record and the M83 diff stats side by side.
fn view_in_process(
    service: &ArtifactService,
    inputs: &QueueInputs,
    id: &str,
) -> Result<QueueViewResult> {
    let artifact = service
        .get(id)?
        .ok_or_else(|| anyhow::Error::new(coded_not_queued(id, "no artifact carries this id")))?;
    if artifact.state == ArtifactState::Discarded {
        return Err(anyhow::Error::new(coded_not_queued(
            id,
            "the artifact is discarded — it left the queue",
        )));
    }
    if published_ids(service)?.contains(id) {
        return Err(anyhow::Error::new(coded_not_queued(
            id,
            "the artifact is published — it left the queue",
        )));
    }
    let (focused, ci) = inputs.for_repo(artifact.location.repo.as_deref());
    let mapping = if artifact.state == ArtifactState::Applied {
        service.apply_record(id)?
    } else {
        None
    };
    let branch = mapping.as_ref().map(|record| record.branch.clone());
    let review_status = service
        .review_record(id)?
        .map(|record| record.status.clone());
    let item = queue_row(&artifact, branch, review_status, focused, ci);
    let review = service.review_record(id)?.map(|record| QueueReviewSummary {
        status: record.status,
        summary: record.summary,
        first_failure: record.first_failure,
        duration_ms: record.duration_ms,
        reviewed_ms: record.reviewed_ms,
    });
    let diff = mapping.as_ref().and_then(|record| {
        diff_summary(record)
            .inspect_err(
                |err| tracing::debug!(artifact = %id, error = %err, "queue.view diff unavailable"),
            )
            .ok()
    });
    Ok(QueueViewResult {
        item,
        artifact: Some(artifact),
        review,
        diff,
        timebox_budget_ms: REVIEW_TIMEBOX_BUDGET_MS,
    })
}

/// `queue.view` (Read): the time-boxed review payload (T2).
///
/// # Errors
///
/// The coded `StateConflict` for an id outside the queue;
/// [`anyhow::Error`] for storage failures.
pub async fn handle_queue_view(
    service: &Arc<ArtifactService>,
    inputs: &QueueInputs,
    p: &QueueViewParams,
) -> Result<QueueViewResult> {
    let service = Arc::clone(service);
    let inputs = inputs.clone();
    let id = p.id.clone();
    tokio::task::spawn_blocking(move || view_in_process(&service, &inputs, &id))
        .await
        .map_err(|err| anyhow!("queue.view task panicked: {err}"))?
}

/// `queue.decide` (Act): the one-key actions and the batch operations
/// (T1) — apply, discard, run tests; one [`QueueDecisionOutcome`] per id
/// in request order (INV-14: each id decided exactly once, refusals ride
/// their own rows). T3: accepted terminal decisions record their queue
/// wait on the [`REVIEW_DECISION_MS`] histogram.
///
/// # Errors
///
/// [`anyhow::Error`] for storage failures — per-id refusals are outcomes,
/// not errors.
pub async fn handle_queue_decide(
    service: &Arc<ArtifactService>,
    p: &QueueDecideParams,
) -> Result<QueueDecideResult> {
    handle_queue_decide_with_runner(service, p, production_queue_runner()).await
}

/// The decide handler over an injectable review runner (the T decision's
/// test seam — the `ReviewTriggerPolicy` worker convention): production
/// resolves the real M142 loop, tests inject a recording closure.
///
/// # Errors
///
/// [`anyhow::Error`] for storage failures — per-id refusals are outcomes,
/// not errors.
pub async fn handle_queue_decide_with_runner(
    service: &Arc<ArtifactService>,
    p: &QueueDecideParams,
    runner: crate::review_triggers::ReviewRunner,
) -> Result<QueueDecideResult> {
    // REQ-022 defense-in-depth: the route validates the params, and so
    // does the handler — a direct caller never bypasses the INV-13 bound.
    if !p.params_bounded() || p.ids.is_empty() {
        return Err(anyhow::Error::new(CodedError::new(
            ErrorCode::ParamsInvalid,
            format!("queue.decide needs 1..={MAX_QUEUE_BATCH} bounded ids"),
        )));
    }
    let mut outcomes = Vec::with_capacity(p.ids.len());
    for id in &p.ids {
        let outcome = match p.decision {
            QueueDecision::Apply => decide_apply(service, id, p).await,
            QueueDecision::Discard => decide_discard(service, id).await,
            QueueDecision::RunTests => decide_run_tests(service, Arc::clone(&runner), id).await,
        };
        if outcome.accepted && matches!(p.decision, QueueDecision::Apply | QueueDecision::Discard) {
            record_decision_metric(service, id, p.decision.as_str()).await;
        }
        outcomes.push(outcome);
    }
    Ok(QueueDecideResult { results: outcomes })
}

/// The production runner closure (the `review_triggers` construction —
/// detect the plan in the mapped worktree and run it under the scrubbed
/// options).
fn production_queue_runner() -> crate::review_triggers::ReviewRunner {
    Arc::new(|artifact_id: &str, mapping: &StoredArtifactApply| {
        crate::review_triggers::production_review_runner(artifact_id, mapping)
    })
}

/// The A decision (T1): the M140/M141 pipeline through
/// [`handle_artifact_apply`] — the repo target resolves from the params,
/// then the artifact's own capture label (the peer may also name the repo
/// explicitly; the artifact label is the daemon-joined default).
async fn decide_apply(
    service: &Arc<ArtifactService>,
    id: &str,
    p: &QueueDecideParams,
) -> QueueDecisionOutcome {
    let refused = |detail: String| QueueDecisionOutcome {
        id: id.to_string(),
        decision: QueueDecision::Apply,
        accepted: false,
        detail: Some(detail),
    };
    let lookup = {
        let service = Arc::clone(service);
        let id = id.to_string();
        tokio::task::spawn_blocking(move || service.get(&id))
            .await
            .map_err(|err| anyhow!("queue decide lookup task panicked: {err}"))
            .and_then(|inner| inner)
    };
    let document = match lookup {
        Ok(Some(document)) => document,
        Ok(None) => return refused(format!("no artifact {id}")),
        Err(err) => return refused(format!("the store refused the read: {err:#}")),
    };
    if document.state == ArtifactState::Discarded {
        return refused("the artifact is discarded — un-discard it before applying".to_string());
    }
    let repo_path = p
        .repo_path
        .clone()
        .or_else(|| document.location.repo.clone());
    let Some(repo_path) = repo_path.filter(|repo| !repo.trim().is_empty()) else {
        return refused(
            "no repo target — the capture carries no repo label, pass repo_path".to_string(),
        );
    };
    let apply = braid_proto::v2::ArtifactApplyParams {
        id: id.to_string(),
        repo_path,
        mode: p.mode.clone().unwrap_or_else(|| "overlay".to_string()),
        dry_run: p.dry_run.unwrap_or(false),
        confirm_sensitive: p.confirm_sensitive,
        confirm_pipeline_critical: p.confirm_pipeline_critical,
    };
    match handle_artifact_apply(service, &apply).await {
        Ok(result) if result.applied => QueueDecisionOutcome {
            id: id.to_string(),
            decision: QueueDecision::Apply,
            accepted: true,
            detail: result.branch.map(|branch| {
                let worktree = result
                    .worktree_path
                    .clone()
                    .unwrap_or_else(|| "dry run".to_string());
                format!("applied on {branch} → {worktree}")
            }),
        },
        Ok(_) => QueueDecisionOutcome {
            id: id.to_string(),
            decision: QueueDecision::Apply,
            accepted: false,
            detail: Some("dry run — the plan previewed, nothing written (INV-12)".to_string()),
        },
        Err(err) => refused(format!("the apply pipeline refused: {err:#}")),
    }
}

/// The D decision (T1): the M132 lifecycle move through
/// [`handle_artifact_discard`] — idempotent, the honest `false` rides the
/// outcome detail (INV-14).
async fn decide_discard(service: &Arc<ArtifactService>, id: &str) -> QueueDecisionOutcome {
    let outcome = QueueDecisionOutcome {
        id: id.to_string(),
        decision: QueueDecision::Discard,
        accepted: false,
        detail: None,
    };
    // INV-14: exactly-once user-visible effects — an already-discarded
    // artifact is the honest no-op, never a second lifecycle event.
    let existing = {
        let service = Arc::clone(service);
        let id = id.to_string();
        tokio::task::spawn_blocking(move || service.get(&id))
            .await
            .map_err(|err| anyhow!("queue decide lookup task panicked: {err}"))
            .and_then(|inner| inner)
    };
    if let Ok(Some(document)) = existing
        && document.state == ArtifactState::Discarded
    {
        return QueueDecisionOutcome {
            detail: Some("already discarded — nothing to do".to_string()),
            ..outcome
        };
    }
    let params = braid_proto::v2::ArtifactDiscardParams { id: id.to_string() };
    match handle_artifact_discard(service, &params).await {
        Ok(result) if result.discarded => QueueDecisionOutcome {
            accepted: true,
            detail: Some("discarded".to_string()),
            ..outcome
        },
        Ok(_) => QueueDecisionOutcome {
            detail: Some("already discarded or unknown — nothing to do".to_string()),
            ..outcome
        },
        Err(err) => QueueDecisionOutcome {
            detail: Some(format!("the store refused the discard: {err:#}")),
            ..outcome
        },
    }
}

/// The T decision (T1): the M142 loop over the applied worktree — refused
/// honestly when no M140 mapping exists (INV-15: the queue never guesses
/// a repo), accepted as a detached run otherwise (the record lands via
/// `artifact.reviewed`; a five-second client never waits on a test suite).
async fn decide_run_tests(
    service: &Arc<ArtifactService>,
    runner: crate::review_triggers::ReviewRunner,
    id: &str,
) -> QueueDecisionOutcome {
    let outcome = QueueDecisionOutcome {
        id: id.to_string(),
        decision: QueueDecision::RunTests,
        accepted: false,
        detail: None,
    };
    let lookup = {
        let service = Arc::clone(service);
        let id = id.to_string();
        tokio::task::spawn_blocking(move || {
            Ok::<_, anyhow::Error>(service.get(&id)?.zip(service.apply_record(&id)?))
        })
        .await
        .map_err(|err| anyhow!("queue decide lookup task panicked: {err}"))
        .and_then(|inner| inner)
    };
    let Ok(Some((document, mapping))) = lookup else {
        return QueueDecisionOutcome {
            detail: Some(run_tests_refusal(&lookup)),
            ..outcome
        };
    };
    if document.state == ArtifactState::Discarded {
        return QueueDecisionOutcome {
            detail: Some("the artifact is discarded — nothing to test".to_string()),
            ..outcome
        };
    }
    let branch = mapping.branch.clone();
    spawn_review_run(Arc::clone(service), runner, id.to_string(), mapping);
    QueueDecisionOutcome {
        accepted: true,
        detail: Some(format!(
            "review started on {branch} — the record lands via artifact.reviewed"
        )),
        ..outcome
    }
}

/// The honest refusal reason for the T decision's failed lookup (INV-15).
fn run_tests_refusal(
    lookup: &Result<Option<(braid_model::artifact::Artifact, StoredArtifactApply)>>,
) -> String {
    match lookup {
        Ok(None) => {
            "no artifact carries the id, or none carries an apply mapping — run tests after the A apply lands a worktree".to_string()
        }
        Ok(Some(_)) => "the lookup succeeded".to_string(),
        Err(err) => format!("the store refused the lookup: {err:#}"),
    }
}

/// The T decision's detached loop: the M142 runner over the applied
/// worktree (INV-01: the run is blocking, so it goes to `spawn_blocking`
/// inside a detached task), the report recorded through the same store
/// seam the trigger worker uses, the outcome traced. A runner failure is
/// a trace, never a panic — the next T press retries.
fn spawn_review_run(
    service: Arc<ArtifactService>,
    runner: crate::review_triggers::ReviewRunner,
    id: String,
    mapping: StoredArtifactApply,
) {
    tokio::spawn(async move {
        let run_id = id.clone();
        let run = tokio::task::spawn_blocking(move || runner(&id, &mapping))
            .await
            .map_err(|err| anyhow!("review runner task panicked: {err}"))
            .and_then(|inner| inner);
        match run {
            Ok(report) => {
                if let Err(err) =
                    crate::review_triggers::record_report(service, &run_id, &report).await
                {
                    tracing::warn!(error = %err, artifact = %run_id, "queue run_tests: recording the report failed");
                } else {
                    tracing::info!(artifact = %run_id, "queue run_tests: review recorded");
                }
            }
            Err(err) => {
                tracing::warn!(error = %err, artifact = %run_id, "queue run_tests: the review loop failed");
            }
        }
    });
}

/// T3: records the queue wait (capture → accepted decision) on the
/// [`REVIEW_DECISION_MS`] histogram, labeled with the decision. The
/// conversion clamps at `u32::MAX` ms (≈49 days of wait — far past any
/// honest triage); a metric failure never fails the decision it observes.
async fn record_decision_metric(service: &Arc<ArtifactService>, id: &str, decision: &str) {
    let wait_ms = {
        let service = Arc::clone(service);
        let id = id.to_string();
        let wait = tokio::task::spawn_blocking(move || {
            Ok::<_, anyhow::Error>(
                service
                    .get(&id)?
                    .map(|document| document.created_at_ms)
                    .map(|created| {
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
                        now.saturating_sub(created)
                    }),
            )
        })
        .await
        .map_err(|err| anyhow!("queue metric lookup task panicked: {err}"))
        .and_then(|inner| inner);
        match wait {
            Ok(Some(wait)) => wait,
            _ => return,
        }
    };
    crate::metrics::record_duration_ms(
        REVIEW_DECISION_MS,
        &[("decision", decision)],
        f64::from(u32::try_from(wait_ms).unwrap_or(u32::MAX)),
    );
}
