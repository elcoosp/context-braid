//! Git engine for `ContextBraid`: per-repository status, commit-velocity
//! sparklines, the repository discovery engine (M66), the watched git
//! state engine (M67), worktrees as first-class workspaces (M68) and the
//! async forge abstraction with its GitHub provider (M73), the GitLab
//! provider with its per-host registry (M78), the capability-reporting
//! seam and the Bitbucket Cloud / Gitea-Forgejo / Azure DevOps providers
//! (M79), the credential vault with its device flow (M74), the commit/PR
//! drafting seam with its conventions engine and template renderer (M84)
//! and the M109 graphics service: themed @1x/@2x chart rendering behind
//! the [`graphics::GraphicsService`] seam with a content-addressed,
//! LRU-capped cache.
//!
//! Extracted from the former `crates/braid/src/macos.rs` by the workspace
//! restructure (`docs/milestones/M1.md`). Since M67
//! (`docs/milestones/M67.md`) the daemon's status reads go through the
//! fingerprint-gated [`GitEngine`] instead of the 4-second TTL reader in
//! [`crate::status`].

/// The M140 apply pipeline (`docs/milestones/M140.md`): artifact →
/// isolated worktree with mode semantics, secret gate and rollback.
pub mod apply;
mod apply_archive;
/// The M158 pipeline guard (`docs/milestones/M158.md` T2): the
/// sensitive/pipeline-critical path classification, the Unicode-path
/// refusals and the file-mode restriction the apply/patch flows consume.
pub mod apply_guard;
/// The M66 T1 auto-detection sources (`docs/milestones/M66.md`): editor
/// workspaces and shell cwd history feed candidate directories into the
/// discovery engine's auto stage, where every candidate is validated like
/// any root or pin.
pub mod auto_detect;
/// The M153 CLI turn-boundary capture plumbing (`docs/milestones/M153.md`):
/// read-only working-tree snapshots against a session base.
pub mod cli_capture;
pub mod device_flow;
pub mod diff;
mod diff_hunks;
pub mod discovery;
/// The M84 commit/PR drafting seam (`docs/milestones/M84.md`).
pub mod draft;
/// The M84 T1 conventions detection (the `draft` half, split for the M1
/// A3 source-file budget).
mod draft_conventions;
/// The M84 T3 change-set input builder (the `draft` half).
mod draft_input;
/// The M84 T1 template engine (the `draft` half).
mod draft_template;
pub mod engine;
pub mod forge;
pub mod forge_azure;
mod forge_azure_maps;
pub mod forge_bitbucket;
pub mod forge_capabilities;
pub mod forge_freshness;
pub mod forge_gitea;
pub mod forge_github;
pub mod forge_gitlab;
pub mod forge_http;
pub mod forge_registry;
pub mod forge_runs;
pub mod forge_worker;
mod forge_write;
/// The M109 graphics service (`docs/milestones/M109.md`): tiny-skia
/// chart rendering, light/dark × @1x/@2x variants, content-addressed
/// 0700 cache with an LRU byte cap.
pub mod graphics;
pub mod health;
mod health_secrets;
mod health_signals;
pub mod issue_connectors;
pub mod monorepo;
pub mod nested;
/// The M141 patch seam (`docs/milestones/M141.md`): unified diffs,
/// SEARCH/REPLACE blocks and path-annotated fences → fuzzy placement →
/// the M140 apply pipeline.
pub mod patch;
mod patch_parse;
mod patch_place;
/// The M143 publish pipeline (`docs/milestones/M143.md`): amend →
/// protected gate → push → PR create with the provenance footer, under
/// the scrubbed-env tier and the explicit-confirmation gates.
/// The M195 rebuild seam (docs/milestones/M195.md): patch-id identities
/// under the scrubbed-env tier, the bounded scan and the pure re-link matcher.
pub mod provenance;
pub mod publish;
/// M210 (`docs/milestones/M210.md`): remote-workspace → repo/forge resolver.
pub mod remote_workspace;
/// The M148 response seam (`docs/milestones/M148.md`): the extension's
/// sanitized last-response blocks → bounded parsing (INV-13) → path-hint
/// normalization → M141 patch text; commands are data, never actions.
pub mod response;
/// The M142 review loop (`docs/milestones/M142.md`): detect the
/// worktree's build/lint/test commands, run them under the scrubbed-env
/// tier with deadlines and bounded ANSI-stripped logs, and report the
/// pass/fail status with the first failure excerpt.
pub mod review;
pub mod safe_ops;
mod safe_ops_exec;
/// The M154 disposable verification sandboxes (`docs/milestones/M154.md`):
/// tiered, honest execution constraints for untrusted runs.
pub mod sandbox;
pub mod sparkline;
pub mod status;
/// The M144 undo seam (`docs/milestones/M144.md`): the one-click revert
/// (delete branch/worktree, reset to base) behind the protected-branch
/// and dirty-worktree safety checks.
pub mod undo;
pub mod vault;
pub mod worktrees;

pub use diff::{
    DiffRequest, DiffResult, DiffService, DiffServiceStats, DiffStats, FileChangeKind, FileDiff,
    Hunk, HunkLine, MAX_INLINE_BYTES, paginate_files,
};
pub use discovery::{DiscoveredRepo, DiscoveryReport, RepoRoot, discover, repo_pairs};
pub use draft::{
    CaseRule, CommitDraft, DraftConventions, DraftFileChange, DraftInput, FileGroup,
    MAX_DRAFT_FILES, MAX_GROUPS, PrDraft, ScopeUsage, SubjectRefiner, TemplateRender, TemplateVars,
    detect_conventions, draft_commit, draft_pr, group_files, render_template, summarize,
    working_changes,
};
pub use engine::{
    DirtyBreakdown, GitEngine, InProgressOp, RepoGitState, compute_git_state, repo_fingerprint,
};
pub use forge::{
    ForgeError, ForgeIssue, ForgeIssueState, ForgePrActions, ForgePullRequest, ForgeRepoRef,
    ForgeRunActions, PrEvent, PrEventKind, PrMergeState, PrReviewDecision, PrState, parse_remote,
    pr_events, remote_to_github_url,
};
pub use forge_capabilities::{
    ForgeCapabilities, ForgeCapability, capabilities_by_name, capability_matrix_markdown,
};
pub use forge_freshness::{
    Field, ForgeFreshness, FreshnessReason, FreshnessTracker, forge_offline,
    refresh_receipts_allowed, set_forge_offline,
};
pub use forge_registry::{
    ForgeHostOverride, ForgeHostOverrides, ForgeProviderKind, api_base_for_host,
    capabilities_payload_for_remote, forge_for_remote as forge_provider_for_remote,
    parse_remote_for_registry, provider_kind_for_host,
};
pub use forge_runs::{
    CiRunEvent, ForgeRunJob, RunsCache, WorkflowMonitor, cached_ci_run_events,
    cached_workflow_runs, ci_run_events, ci_run_payload, next_poll_delay,
};
pub use forge_worker::{
    IssueCache, MergedPrReceipt, PrCache, cached_branch_ci, cached_branch_issues, cached_branch_pr,
    cached_branch_pr_events, cached_pr_receipts, issue_link_payloads, pr_event_payloads,
    pr_payload, receipts_stale, refresh_receipts_if_due, set_forge_host_overrides,
    set_issue_link_settings, trigger_async_pr_fetch,
};
pub use forge_write::{ForgePrCreate, ForgePrDraft};
pub use graphics::{
    ChartRender, ChartRequest, ChartScale, ChartTheme, DEFAULT_CACHE_CAP_BYTES, GraphicsService,
    TinySkiaCharts, default_service,
};
pub use health::{
    AllowListEntry, HealthReport, HealthSignal, HealthSignalKind, MAX_FINDINGS, MAX_SCAN_BYTES,
    ScanOptions, ScanStats, SecretFinding, SecretRule, UNTRACKED_LARGE_BYTES, fingerprint,
    repo_health, repo_health_report, scan_diff, scan_text,
};
pub use nested::{ChildKind, ChildRepoSummary, child_repos};
pub use patch::{
    DEFAULT_FUZZ, MAX_PATCH_BYTES, MAX_PATCH_FILES, PatchConfidence, PatchDocument, PatchEdit,
    PatchEntry, PatchFileReport, PatchHunk, PatchLimits, PatchLine, PatchLineKind, PatchOptions,
    PatchReport, PatchSource, PatchStatus, apply_patch, parse_patch,
};
pub use provenance::{
    CommitPatchId, RebuildReport, RelinkCandidate, commit_patch_id, relink_plan, scan_patch_ids,
};
pub use publish::{PublishOptions, PublishOutcome, provenance_footer, publish_artifact};
pub use response::{
    MAX_BLOCK_BYTES, MAX_HINT_BYTES, MAX_RESPONSE_BLOCKS, ResponseBlock, ResponseBlockKind,
    ResponsePatchPlan, blocks_to_patch_text, normalize_path_hint, parse_blocks_json,
    plan_patch_text,
};
pub use review::{
    DEFAULT_LOG_BYTES, DEFAULT_STEP_TIMEOUT, DetectedPlan, REVIEW_CONFIG_FILE, ReviewCommand,
    ReviewError, ReviewEvent, ReviewOptions, ReviewReport, ReviewStatus, StepResult, StepStatus,
    detect_commands, first_failure_excerpt, run_review, strip_ansi,
};
pub use safe_ops::{
    Confirmation, ForceRequest, MemoryAudit, PreflightReport, SafeOp, SafeOpAudit,
    SafeOpAuditRecord, SafeOpError, SafeOpEvent, SafeOpOutcome, UndoSpec, now_ms, preflight_report,
    run_op, run_undo,
};
pub use status::{GitRepoMeta, engine_git_meta, git_repo_stats};
pub use vault::{CredentialSource, ForgeVault, ResolvedCredential, StoredGithubToken, VaultError};
pub use worktrees::{
    RemovedWorktree, WorktreeInfo, WorktreeParent, classify_worktree, create_worktree,
    list_worktrees, prune_stale, remove_worktree, worktree_name,
};
