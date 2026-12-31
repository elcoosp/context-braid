//! `xtask` — repo automation gates for `ContextBraid`.
//!
//! Two subcommands:
//!
//! - `cargo run -p xtask -- codegen` regenerates:
//!   - `schema/protocol.v2.json` (schemars projection of `braid-proto::v2` + the
//!     domain payloads it carries), and
//!   - `packages/client/src/generated/schema-version.ts` (the schema content
//!     hash the TS drift test compares against),
//!
//!   `codegen --check` regenerates in memory and fails with exit code 1 when
//!   either file is stale — the M6 A1 CI gate: changing a Rust protocol type
//!   without regenerating fails CI.
//!
//! - `cargo run -p xtask -- loadtest` drives the end-to-end load generator
//!   (M27 T1) and records `perf/last-loadtest.json`.
//!
//! - `cargo run -p xtask -- budgets --check` enforces `perf/budgets.toml`
//!   against the recorded metrics (M27 A1, ±10 % tolerance).
//!
//! - `cargo run -p xtask -- chaos` runs the M28 chaos rig; `cargo run -p
//!   xtask -- soak` runs the wall-clock soak with the growth budget.
//!
//! - `cargo run -p xtask -- ci-pin` scans `.github/workflows/*.yml` and fails
//!   with exit code 1 when a third-party `uses:` reference is not pinned to a
//!   full-length commit SHA — the M3 A4 CI gate ("All actions are SHA-pinned
//!   (verified by a lint step)"). Local reusable-workflow (`./…`) and
//!   `docker://` references are exempt. `ci-pin` is always a check (it has no
//!   write side); `--check` is accepted as a no-op alias so CI steps can mirror
//!   the `codegen --check` spelling.
//!
//! - `cargo run -p xtask -- registry-sign` builds the static, signed
//!   adapter/plugin registry index (M204 T1): Ed25519 over the canonical
//!   bytes, the transparency chain head printed for the next run's
//!   `--prev`, the kill-switch list from `--revoke id=reason`.

use anyhow::{Context, Result, bail};
use braid_proto::v2::{
    AgentCatalogEntry, ArtifactDiscardParams, ArtifactDiscardResult, ArtifactGetParams,
    ArtifactGetResult, ArtifactListParams, ArtifactListResult, AspProgress, AspReportParams,
    AspReportResult, AspState, BrowserCatalogEntry, CiLoopBindParams, CiLoopConfirmParams,
    CiLoopConfirmResult, CiLoopResumeParams, CiLoopStatusParams, CiLoopStatusResult,
    CiLoopStopParams, ClientRole, CompatibilityStatus, CompatibilityVerdict, ConfigDescribeParams,
    ConfigDescribeResult, ConfigExportParams, ConfigExportResult, ConfigGetResult,
    ConfigImportParams, ConfigImportResult, ConfigResetParams, ConfigResetResult,
    ConfigRootOptionsSetParams, ConfigRootOptionsSetResult, ConfigSetParams, ConfigSetResult,
    DashboardPatch, DashboardPatchOp, DashboardPayload, DashboardSubscribeParams,
    DashboardSubscribeResult, DashboardUnsubscribeParams, DashboardUpdatedEvent, Envelope,
    EnvelopeKind, FocusCommand, FocusStateView, LearningAliasRemoveParams,
    LearningAliasRemoveResult, LearningCorrectParams, LearningCorrectResult, LearningExportResult,
    LearningImportParams, LearningImportResult, LearningListResult, LearningResetResult,
    LearningUnpinParams, LearningUnpinResult, MetricSample, MetricsGetResult,
    NotificationPoliciesResult, NotificationsFocusParams, NotificationsFocusResult,
    NotifySubscribeParams, NotifySubscribeResult, PermissionEntry, PermissionKind, PermissionState,
    PermissionsDescribeParams, PermissionsDescribeResult, PlatformCatalogueResult,
    PolicyPreviewEntry, ProjectListResult, ProjectMuteParams, ProjectMuteResult,
    ProjectRemoveParams, ProjectRemoveResult, ProjectSetParams, ProjectSuggestResult,
    ProtocolError, ReceiptsSeenParams, ReceiptsSeenResult, RepoEntry, RepoListResult,
    RepoMuteParams, RepoMuteResult, RepoOpenParams, RepoSetRootParams, SessionArchiveParams,
    SessionArchiveResult, SessionCapabilities, SessionGetParams, SessionGetResult,
    SessionListParams, SessionListResult, SessionOpenParams, SessionPingResult, SessionSummary,
    SessionTimelineParams, SessionTimelineResult, ShellReportParams, ShellReportResult,
    ShortcutsActionEntry, ShortcutsBinding, ShortcutsDescribeParams, ShortcutsDescribeResult,
    ShortcutsSetParams, ShortcutsSetResult, SnoozeParams, SnoozeResult, TabFocusEvent,
    TabFocusParams, TabSyncParams, TabSyncResult, TerminalCatalogEntry, TimelineTurnDto,
    WipedCategory, WorktreeCreateParams, WorktreeCreateResult, WorktreeEntry, ZipFetchDecline,
    ZipFetchParams, ZipFetchReceipt, ZipFetchResult,
};
use braid_proto::v2::{
    ArtifactApplyParams, ArtifactApplyPlanEntry, ArtifactApplyResult, ArtifactExportParams,
    ArtifactExportResult, ArtifactOpenParams, ArtifactOpenResult, ArtifactPathParams,
    ArtifactPathResult, ArtifactPreviewEntry, ArtifactPreviewParams, ArtifactPreviewResult,
    ArtifactRevealParams, ArtifactRevealResult, PendingCleanup, StorageCleanupApplyParams,
    StorageCleanupApplyResult, StorageCleanupPreviewParams, StorageCleanupPreviewResult,
    StorageExportParams, StorageExportResult, StorageUndoParams, StorageUndoResult,
    StorageUsageParams, StorageUsageResult, StorageWipeParams, StorageWipeResult,
};
use braid_proto::v2::{
    BookmarkDeleteParams, BookmarkDeleteResult, BookmarkPutParams, BookmarkPutResult,
    NoteDeleteParams, NoteDeleteResult, NoteExportParams, NoteExportResult, NoteListParams,
    NoteListResult, NotePutParams, NotePutResult, NoteSearchParams, NoteSearchResult,
};
use braid_proto::v2::{PackBuildParams, PackBuildResult};
use braid_proto::v2::{
    QueueCounts, QueueDecideParams, QueueDecideResult, QueueDecisionOutcome, QueueDiffStats,
    QueueDiffSummary, QueueListParams, QueueListResult, QueueReviewSummary, QueueViewParams,
    QueueViewResult,
};
// M159: the review-queue row and decision vocabulary live in `braid-model`
// (one type, no mirrors — the M116 attention precedent); the schema
// projection lists them like any other root.
use braid_model::review_queue::{CiSignal, QueueDecision, ReviewQueueItem, TimeboxState};
// M96 T1: the provenance types live in `braid-model` (the proto embeds
// them); the schema projection lists them like any other root.
use braid_model::config_v2::{ConfigSectionLayer, ConfigSectionProvenance};
use schemars::schema_for;
use std::path::{Path, PathBuf};
// `docs_lint` and `version_check` live in the `xtask` lib target (src/lib.rs)
// so examples and benches share the CI gate's implementation; the bin re-uses
// them here.
use xtask::budgets;
use xtask::{audit_package, docs_lint, perf_certification, security_findings, version_check};

mod adapter_program;
mod divergent_defaults;
mod egress_audit;
mod error_codes_gen;
mod error_lint;
mod loadtest;
mod registry_gen;
mod registry_sign;
mod release_sign;
mod soak;
mod swift_models_gen;
mod update_manifest;

fn fnv1a64(data: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in data {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Emits the schemars projection for every protocol type, in stable order.
macro_rules! schema_types {
    ($($name:ident),* $(,)?) => {{
        let mut types = serde_json::Map::new();
        $(
            types.insert(
                stringify!($name).into(),
                serde_json::to_value(schema_for!($name))?,
            );
        )*
        types
    }};
}

fn schema_body() -> Result<String> {
    let types = schema_types!(
        Envelope,
        EnvelopeKind,
        ProtocolError,
        ClientRole,
        SessionOpenParams,
        SessionCapabilities,
        // M23 T1 (`docs/milestones/M23.md`): the compatibility verdict joins
        // the schema-first projection with the handshake types it answers.
        CompatibilityStatus,
        CompatibilityVerdict,
        SessionPingResult,
        TabSyncParams,
        TabSyncResult,
        TabFocusParams,
        TabFocusEvent,
        FocusCommand,
        DashboardPayload,
        DashboardSubscribeParams,
        DashboardSubscribeResult,
        DashboardUnsubscribeParams,
        // M111 T1 (`docs/milestones/M111.md`): the app-channel subscription
        // rides the schema-first projection with the other catalogue types.
        NotifySubscribeParams,
        NotifySubscribeResult,
        DashboardPatchOp,
        DashboardPatch,
        DashboardUpdatedEvent,
        RepoOpenParams,
        RepoMuteParams,
        RepoMuteResult,
        // M113 T2 (`docs/milestones/M113.md`): the notification snooze
        // buttons' handler joins the schema-first projection — the preset
        // enum is the same type the stamped payload actions carry.
        SnoozeParams,
        SnoozeResult,
        RepoSetRootParams,
        ConfigSetParams,
        ConfigSetResult,
        ConfigGetResult,
        // M96 T1 (`docs/milestones/M96.md`): the settings panes' layered
        // read joins the schema-first projection — per-section provenance
        // (the model type the proto embeds) and the describe result.
        ConfigDescribeParams,
        ConfigDescribeResult,
        ConfigSectionLayer,
        ConfigSectionProvenance,
        // M96 T2 slice 2 (`docs/milestones/M96.md`): the settings window's
        // per-root write seam and the two pane catalogue reads join the
        // schema-first projection.
        ConfigRootOptionsSetParams,
        ConfigRootOptionsSetResult,
        PlatformCatalogueResult,
        AgentCatalogEntry,
        BrowserCatalogEntry,
        TerminalCatalogEntry,
        NotificationPoliciesResult,
        PolicyPreviewEntry,
        // M117 (`docs/milestones/M117.md`): the Focus Filter intent's
        // apply/revert joins the schema-first projection — the params the
        // client sends, the honest outcome it decodes and the live-overlay
        // view the additive `active_focus` field carries (INV-15).
        NotificationsFocusParams,
        NotificationsFocusResult,
        FocusStateView,
        // M96 slice 3 (`docs/milestones/M96.md` T4): the settings document
        // seam joins the schema-first projection — export, import and the
        // restore-defaults reset, the one coherent write seam.
        ConfigExportParams,
        ConfigExportResult,
        ConfigImportParams,
        ConfigImportResult,
        ConfigResetParams,
        ConfigResetResult,
        // M97 (`docs/milestones/M97.md`): the permissions center's honest
        // read joins the schema-first projection — the tri-state probe
        // answer with the T1 per-permission catalogue and the T2
        // stale-grant flag.
        PermissionsDescribeParams,
        PermissionsDescribeResult,
        PermissionEntry,
        PermissionKind,
        PermissionState,
        // M98 (`docs/milestones/M98.md`): the shortcuts family joins the
        // schema-first projection — the action catalogue, the effective
        // bindings and the per-binding write seam.
        ShortcutsDescribeParams,
        ShortcutsDescribeResult,
        ShortcutsActionEntry,
        ShortcutsBinding,
        ShortcutsSetParams,
        ShortcutsSetResult,
        // M96 T2: the Repositories pane's discovered preview rides the
        // M66 `repo.list` catalogue.
        RepoEntry,
        RepoListResult,
        MetricSample,
        MetricsGetResult,
        // M54 T1 (`docs/milestones/M54.md`): the ASP payload types join the
        // schema-first projection with the rest of the catalogue.
        AspState,
        AspProgress,
        AspReportParams,
        AspReportResult,
        // M77 T3 (`docs/milestones/M77.md`): the receipts methods join the
        // schema-first projection.
        ReceiptsSeenParams,
        ReceiptsSeenResult,
        // M48 T3 (`docs/milestones/M48.md`): the daemon-assisted artifact
        // fetch joins the schema-first projection.
        ZipFetchParams,
        ZipFetchResult,
        ZipFetchReceipt,
        ZipFetchDecline,
        // M182 (`docs/milestones/M182.md`): the CI-failure-to-agent-loop
        // methods join the schema-first projection.
        CiLoopBindParams,
        CiLoopStatusParams,
        CiLoopStatusResult,
        CiLoopConfirmParams,
        CiLoopConfirmResult,
        CiLoopStopParams,
        // M184 (`docs/milestones/M184.md`): the prompt-hook report joins
        // the schema-first projection.
        ShellReportParams,
        ShellReportResult,
        CiLoopResumeParams,
        // M71 T2/T4 (`docs/milestones/M71.md`): the project methods join
        // the schema-first projection.
        ProjectSetParams,
        ProjectListResult,
        ProjectRemoveParams,
        ProjectRemoveResult,
        ProjectMuteParams,
        ProjectMuteResult,
        ProjectSuggestResult,
        // M72 T4 (`docs/milestones/M72.md`): the session methods and the
        // uniform summary join the schema-first projection.
        SessionSummary,
        // M70 (`docs/milestones/M70.md`): the learning surface rides the
        // schema-first projection with the rest of the catalogue.
        LearningCorrectParams,
        LearningCorrectResult,
        LearningUnpinParams,
        LearningUnpinResult,
        LearningListResult,
        LearningAliasRemoveParams,
        LearningAliasRemoveResult,
        LearningResetResult,
        LearningExportResult,
        LearningImportParams,
        LearningImportResult,
        SessionListParams,
        SessionListResult,
        SessionGetParams,
        SessionGetResult,
        SessionArchiveParams,
        SessionArchiveResult,
        // M95 T1 (`docs/milestones/M95.md`): the turn timeline joins the
        // schema-first projection with the rest of the session surface.
        SessionTimelineParams,
        SessionTimelineResult,
        TimelineTurnDto,
        // M95 T2: the detail view's apply/copy-pack actions ride the
        // schema-first projection (the M140/M145 in-process pipelines).
        ArtifactApplyParams,
        ArtifactApplyPlanEntry,
        ArtifactApplyResult,
        PackBuildParams,
        PackBuildResult,
        // M95 T2: the detail view's worktree action speaks the M68 create
        // verb — the entry types join the projection with it.
        WorktreeCreateParams,
        WorktreeCreateResult,
        WorktreeEntry,
        // M132 (`docs/milestones/M132.md`): the `artifact.*` catalogue
        // methods join the schema-first projection with the rest of the
        // catalogue.
        ArtifactListParams,
        ArtifactListResult,
        ArtifactGetParams,
        ArtifactGetResult,
        ArtifactDiscardParams,
        ArtifactDiscardResult,
        // M139 (`docs/milestones/M139.md`): the artifact inbox UI's verbs
        // join the schema-first projection — the bounded preview payload,
        // the stored-path read and the three file actions.
        ArtifactPreviewParams,
        ArtifactPreviewResult,
        ArtifactPreviewEntry,
        ArtifactPathParams,
        ArtifactPathResult,
        ArtifactOpenParams,
        ArtifactOpenResult,
        ArtifactRevealParams,
        ArtifactRevealResult,
        ArtifactExportParams,
        ArtifactExportResult,
        // M152 (`docs/milestones/M152.md`): the session-notes family joins
        // the schema-first projection — the note/bookmark verbs over the
        // M152 store (the SessionNote/SessionBookmark documents inline
        // into each carrier's $defs, the Artifact shape).
        NoteListParams,
        NoteListResult,
        NotePutParams,
        NotePutResult,
        NoteDeleteParams,
        NoteDeleteResult,
        NoteSearchParams,
        NoteSearchResult,
        NoteExportParams,
        NoteExportResult,
        BookmarkPutParams,
        BookmarkPutResult,
        BookmarkDeleteParams,
        BookmarkDeleteResult,
        // M159 (`docs/milestones/M159.md`): the review queue joins the
        // schema-first projection — the triage list, the time-boxed review
        // payload and the batch decide verbs (the ReviewQueueItem row and
        // the decision/CI vocabularies ride from braid-model).
        QueueListParams,
        QueueListResult,
        QueueCounts,
        QueueViewParams,
        QueueViewResult,
        QueueReviewSummary,
        QueueDiffStats,
        QueueDiffSummary,
        QueueDecideParams,
        QueueDecideResult,
        QueueDecisionOutcome,
        ReviewQueueItem,
        QueueDecision,
        CiSignal,
        TimeboxState,
        // M156 (`docs/milestones/M156.md`): the storage family joins the
        // schema-first projection — the usage/preview/apply/undo/export
        // surface the storage dashboard drives. (The M156 delivery missed
        // this projection block; M163's schema regeneration closes the
        // drift together with its own delete-all types.)
        StorageUsageParams,
        StorageUsageResult,
        PendingCleanup,
        StorageCleanupPreviewParams,
        StorageCleanupPreviewResult,
        StorageCleanupApplyParams,
        StorageCleanupApplyResult,
        StorageUndoParams,
        StorageUndoResult,
        StorageExportParams,
        StorageExportResult,
        // M163 (`docs/milestones/M163.md`): the delete-all the Privacy
        // pane drives — the confirmed wipe and its per-category receipt.
        StorageWipeParams,
        StorageWipeResult,
        WipedCategory,
    );

    let meta = serde_json::json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "ContextBraid IPC protocol v2",
        "source": "crates/braid-proto/src/v2.rs (schemars projection, M6 T1)",
        "spec": "docs/protocol/v2.md",
        "version": env!("CARGO_PKG_VERSION"),
        "domain_types": ["ProjectWorkspace", "TabContextPayload", "MergedPr", "WindowBounds", "AgentStatus", "ProjectGroup"],
        "types": types,
    });
    serde_json::to_string_pretty(&meta)
        .map(|s| format!("{s}\n"))
        .context("schema serialization")
}

fn version_ts(schema_json: &str) -> String {
    let hash = format!("{:016x}", fnv1a64(schema_json.as_bytes()));
    format!(
        "// Generated by `cargo run -p xtask -- codegen` — do not edit.\n\
         // M6 A1 drift check: tests/client/drift.test.ts compares this hash\n\
         // against the on-disk schema/protocol.v2.json content.\n\
         export const PROTOCOL_SCHEMA_HASH = \"{hash}\";\n\
         export const PROTOCOL_SCHEMA_VERSION = \"{version}\";\n",
        hash = hash,
        version = env!("CARGO_PKG_VERSION")
    )
}

/// M54 T1 (`docs/milestones/M54.md`): the ASP v1 payload schema — the
/// published JSON Schema the spec (`docs/asp.md`) references, projected from
/// the same Rust types the wire serves (schema-first, like protocol.v2.json).
fn asp_body() -> Result<String> {
    macro_rules! asp_types {
        ($($name:ident),* $(,)?) => {{
            let mut types = serde_json::Map::new();
            $(
                types.insert(
                    stringify!($name).into(),
                    serde_json::to_value(schema_for!($name))?,
                );
            )*
            types
        }};
    }
    let types = asp_types!(AspState, AspProgress, AspReportParams, AspReportResult);
    let meta = serde_json::json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "ContextBraid Agent Status Protocol v1",
        "source": "crates/braid-proto/src/v2.rs (schemars projection, M54 T1)",
        "spec": "docs/asp.md",
        "version": "v1",
        "method": "asp.report",
        "types": types,
    });
    serde_json::to_string_pretty(&meta)
        .map(|s| format!("{s}\n"))
        .context("asp schema serialization")
}

/// Workspace root, resolved relative to this crate's manifest directory.
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

/// One `uses:` reference that violates the M3 A4 pinning policy.
#[derive(Debug)]
struct PinViolation {
    file: String,
    line: usize,
    uses: String,
    reason: String,
}

/// Strips a trailing ` # comment` and matching quotes from a `uses:` operand.
fn normalize_uses_value(value: &str) -> &str {
    let mut rest = value.trim();
    if let Some(idx) = rest.find(" #") {
        rest = rest[..idx].trim_end();
    }
    for quote in ['"', '\''] {
        if rest.len() >= 2 && rest.starts_with(quote) && rest.ends_with(quote) {
            rest = &rest[1..rest.len() - 1];
        }
    }
    rest.trim()
}

/// Returns `Some(reason)` when a `uses:` operand is not pinned to a
/// full-length 40-hex commit SHA (M3 A4); `None` means the reference passes.
fn uses_pin_violation(value: &str) -> Option<String> {
    let value = normalize_uses_value(value);
    // Local reusable workflows and container images are repo-owned refs.
    if value.starts_with("./") || value.starts_with("docker://") {
        return None;
    }
    let (action, reference) = value.rsplit_once('@')?;
    if action.is_empty() || reference.is_empty() {
        return Some(format!("malformed `uses` target `{value}`"));
    }
    if is_full_commit_sha(reference) {
        return None;
    }
    Some(format!(
        "`{action}` is pinned to `{reference}`, not a full-length 40-hex commit SHA (M3 A4)"
    ))
}

/// True when `reference` is exactly 40 lowercase hexadecimal characters.
fn is_full_commit_sha(reference: &str) -> bool {
    reference.len() == 40
        && reference
            .bytes()
            .all(|b| b.is_ascii_digit() || (b.is_ascii_lowercase() && b.is_ascii_hexdigit()))
}

/// Extracts the operand of a `uses:` key on one YAML line, if any.
///
/// This is a lint-oriented scanner, not a YAML parser: it matches the first
/// `uses:` key on the line and normalizes the operand via
/// [`normalize_uses_value`] (trailing comment and quotes). Workflow `run:`
/// blocks must not contain a `uses:` token (they do not today).
fn uses_value_from_line(line: &str) -> Option<&str> {
    let key = line.find("uses:")?;
    // Reject keyword-prefix matches such as `reuses:`.
    if key > 0 {
        let before = line.as_bytes()[key - 1];
        if before.is_ascii_alphanumeric() || before == b'_' || before == b'-' {
            return None;
        }
    }
    let rest = normalize_uses_value(&line[key + "uses:".len()..]);
    if rest.is_empty() { None } else { Some(rest) }
}

/// Scans every `*.yml`/`*.yaml` workflow in `workflows_dir` for unpinned
/// third-party `uses:` references, sorted by file name for stable output.
fn scan_workflows(workflows_dir: &Path) -> Result<Vec<PinViolation>> {
    let mut entries = std::fs::read_dir(workflows_dir)
        .with_context(|| format!("reading {}", workflows_dir.display()))?
        .collect::<std::result::Result<Vec<std::fs::DirEntry>, std::io::Error>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    let mut violations = Vec::new();
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !(name.ends_with(".yml") || name.ends_with(".yaml")) {
            continue;
        }
        let path = entry.path();
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        for (idx, line) in content.lines().enumerate() {
            let Some(value) = uses_value_from_line(line) else {
                continue;
            };
            if let Some(reason) = uses_pin_violation(value) {
                violations.push(PinViolation {
                    file: format!(".github/workflows/{name}"),
                    line: idx + 1,
                    uses: value.to_owned(),
                    reason,
                });
            }
        }
    }
    Ok(violations)
}

/// M3 A4 CI gate: every third-party action must be SHA-pinned.
fn ci_pin(rest: &[String]) -> Result<()> {
    for flag in rest {
        if flag != "--check" {
            bail!("unknown ci-pin flag `{flag}` (supported: --check)");
        }
    }
    let dir = repo_root().join(".github/workflows");
    let violations = scan_workflows(&dir)?;
    if violations.is_empty() {
        println!("ci-pin ok: every third-party action is pinned to a full commit SHA");
        return Ok(());
    }
    eprintln!("ci-pin: `uses:` references not pinned to a full commit SHA (M3 A4):");
    for violation in &violations {
        eprintln!(
            "  {}:{}: {} — {}",
            violation.file, violation.line, violation.uses, violation.reason
        );
    }
    std::process::exit(1);
}

fn codegen(check: bool) -> Result<()> {
    let root = repo_root();
    // M29 T1: the error registry is generated alongside the protocol schema
    // so one command (and one CI drift check, M6 A1) covers every artifact.
    let registry = error_codes_gen::Registry::load(&root)?;
    let mut artifacts: Vec<(PathBuf, String)> = Vec::new();

    let body = schema_body()?;
    artifacts.push((root.join("schema/protocol.v2.json"), body.clone()));
    artifacts.push((
        root.join("packages/client/src/generated/schema-version.ts"),
        version_ts(&body),
    ));
    // M54 T1: the ASP v1 payload schema ships with the protocol schema and
    // drift-checks together with it (`codegen --check`).
    artifacts.push((root.join("schema/asp.v1.json"), asp_body()?));
    artifacts.push((
        root.join("crates/braid-proto/src/error_codes.gen.rs"),
        error_codes_gen::rust_module(&registry),
    ));
    artifacts.push((
        root.join("packages/client/src/generated/error-codes.ts"),
        error_codes_gen::ts_module(&registry),
    ));
    artifacts.push((
        root.join("schema/generated/ErrorCodes.swift"),
        error_codes_gen::swift_module(&registry),
    ));
    // M90 T1 (`docs/milestones/M90.md`): the Swift Codable twin of the
    // protocol types joins the same drift gate (M90 A2) — the canonical
    // `schema/generated/` copy plus the client package's synced source.
    let swift_models = swift_models_gen::swift_module(&body)?;
    artifacts.push((
        root.join("schema/generated/ProtocolV2.swift"),
        swift_models.clone(),
    ));
    artifacts.push((
        root.join("packages/swift-client/Sources/BraidClient/Generated/ProtocolV2.swift"),
        swift_models,
    ));
    for (locale, _, _) in error_codes_gen::LOCALES {
        artifacts.push((
            root.join(format!("crates/braid-proto/locales/{locale}.yml")),
            error_codes_gen::locale_catalog(&registry, locale),
        ));
    }

    if check {
        let mut drifted = Vec::new();
        for (path, expected) in &artifacts {
            match std::fs::read_to_string(path) {
                Ok(actual) if actual == *expected => {}
                Ok(_) => drifted.push(path.display().to_string()),
                Err(err) => {
                    bail!("missing generated file {}: {err}", path.display());
                }
            }
        }
        if !drifted.is_empty() {
            eprintln!(
                "codegen drift detected (M6 A1) — regenerate with `cargo run -p xtask -- codegen`:"
            );
            for path in &drifted {
                eprintln!("  stale: {path}");
            }
            std::process::exit(1);
        }
        println!("codegen check ok: schema, error registry and client version marker are current");
        return Ok(());
    }

    for (path, body) in &artifacts {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, body).with_context(|| format!("writing {}", path.display()))?;
    }
    println!(
        "generated {} artifacts (protocol schema, error-code registry, locale catalogs, TS + Swift constants)",
        artifacts.len()
    );
    Ok(())
}

/// The M198 A2 API-diff gate: regenerate the local API's `OpenAPI`
/// document (through the `braid local-api --print-openapi` generator —
/// the same code the server dispatches from) and compare it against the
/// committed snapshot. With `--check` a mismatch fails (breaking
/// changes are blocked); without it the snapshot is rewritten.
fn api_diff(args: &[String]) -> Result<()> {
    let check = args.iter().any(|arg| arg == "--check");
    let root = repo_root();
    let snapshot_path = root.join("schema/local-api.v1.json");
    let output = std::process::Command::new("cargo")
        .args([
            "run",
            "-q",
            "-p",
            "braid-cli",
            "--",
            "local-api",
            "--print-openapi",
        ])
        .current_dir(&root)
        .output()
        .context("running the local API OpenAPI generator")?;
    if !output.status.success() {
        bail!(
            "the OpenAPI generator failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let rendered = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let rendered_value: serde_json::Value = serde_json::from_str(&rendered)
        .with_context(|| format!("parsing the rendered document: {rendered}"))?;
    if check {
        let committed = std::fs::read_to_string(&snapshot_path)
            .with_context(|| format!("reading {}", snapshot_path.display()))?;
        let committed_value: serde_json::Value = serde_json::from_str(committed.trim())
            .with_context(|| format!("parsing {}", snapshot_path.display()))?;
        if rendered_value != committed_value {
            bail!(
                "local API OpenAPI drift detected (M198 A2) — breaking changes are blocked.                  Regenerate with `braid local-api --print-openapi > schema/local-api.v1.json`,                  review the diff, and bump the API major version for breaking paths/payloads."
            );
        }
        println!("api-diff check ok: the OpenAPI snapshot matches the rendered document");
    } else {
        if let Some(parent) = snapshot_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(
            &snapshot_path,
            format!("{}\n", serde_json::to_string_pretty(&rendered_value)?),
        )
        .with_context(|| format!("writing {}", snapshot_path.display()))?;
        println!("generated {}", snapshot_path.display());
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("audit-package") => audit_package::run_audit_package_cli(&args[1..]),
        // M162 T2/A1/A2 (`docs/milestones/M162.md`): the security-findings
        // SLA triage and the disclosure pins over the committed register.
        Some("security-findings") => security_findings::run_security_findings_cli(&args[1..]),
        // M164 T1/A1/A2 (`docs/milestones/M164.md`): the reference-machine
        // certification gate and the public performance page pin.
        Some("perf-certify") => perf_certification::run_perf_certification_cli(&args[1..]),
        Some("ci-pin") => ci_pin(&args[1..]),
        // M35 T1/A1 (`docs/milestones/M35.md`): compile `registry/*.yaml` into
        // the Rust/TS/manifest/doc artifacts; `--check` gates drift + the A3
        // host-literal lint.
        Some("registry") => registry_gen::run(&args[1..]),
        // M29 T2/A2: the error-handling hygiene gate (bare `catch {}` in TS,
        // uncommented `let _ =` in Rust).
        Some("error-lint") => error_lint::run_error_lint(),
        Some("egress-audit") => egress_audit::run_egress_audit(&args[1..]),
        // M198 A2 (`docs/milestones/M198.md`): the local-API OpenAPI
        // drift gate — regenerate the document and compare it against
        // the committed snapshot; breaking changes fail the check.
        Some("api-diff") => api_diff(&args[1..]),
        // M108 A2 (`docs/milestones/M108.md`): the divergent-defaults gate —
        // Raycast preference defaults must match `ConfigV2::default()`. `--check`
        // is a no-op alias so the CI step mirrors the `codegen --check` spelling.
        Some("divergent-defaults") => divergent_defaults::run_divergent_defaults(),
        // M30 A2/A3 (`docs/milestones/M30.md`): the docs-accuracy gate —
        // constants cited in docs match code, every invariant maps to a named
        // test, and the macOS deploy snippet is externalized to
        // `scripts/deploy-local.sh`. `--check` is a no-op alias so the CI step
        // mirrors the `codegen --check` spelling.
        Some("docs-lint") => docs_lint::run_docs_lint(&args[1..]),
        // M31 A2 (`docs/milestones/M31.md`): the version-parity gate — every
        // component version (Cargo workspace, every package.json, the
        // store-listing zip name) matches the Cargo workspace version the
        // release PR sets. `--check` is a no-op alias so the CI step mirrors
        // the `codegen --check` spelling.
        Some("version-check") => version_check::run_version_check(&args[1..]),
        // M19 T3: regenerate `docs/man/*.1` from the localized CLI definition.
        Some("man-pages") => man_pages(&args[1..]),
        // M27 T1 (`docs/milestones/M27.md`): the end-to-end load generator —
        // records `perf/last-loadtest.json` for the budgets gate.
        Some("loadtest") => loadtest::run_loadtest_cli(&args[1..]),
        // M27 T3/A1: the budget gate — fails on regression beyond ±10 %.
        Some("budgets") => budgets::run_budgets_cli(&args[1..]),
        // M28 T2 (`docs/milestones/M28.md`): the chaos rig — every fault
        // scenario against a live in-process daemon, A2 recovery report.
        Some("chaos") => soak::run_chaos_cli(&args[1..]),
        // M28 T1/A1: the wall-clock soak with the > 5 %/h growth budget.
        Some("soak") => soak::run_soak_cli(&args[1..]),
        // M21 T4 (`docs/milestones/M21.md`): the post-build release gate —
        // fails on unsigned/ad-hoc output before notarization; plus the
        // T3 bundle assembly and the A3 entitlements emission.
        Some("release-verify") => release_sign::run_release_verify_cli(&args[1..]),
        Some("release-bundle") => release_sign::run_release_bundle_cli(&args[1..]),
        Some("release-entitlements") => release_sign::run_release_entitlements_cli(&args[1..]),
        // M22 T1 (`docs/milestones/M22.md`): the CI appcast signer —
        // EdDSA-signed update manifests from the built artifact.
        Some("update-manifest") => update_manifest::run_update_manifest_cli(&args[1..]),
        // M204 T1 (`docs/milestones/M204.md`): the registry publisher —
        // the static, signed adapter/plugin index (Ed25519, transparency
        // chain head printed for the next `--prev`).
        Some("registry-sign") => registry_sign::run_registry_sign_cli(&args[1..]),
        // M205 T1 (`docs/milestones/M205.md`): the community-adapter
        // contribution pipeline — fixture corpus, health canaries,
        // ownership metadata, budgets and CODEOWNERS coverage, with the
        // PR-bot pass/fail report.
        Some("adapter-conformance") => adapter_program::run_adapter_conformance_cli(&args[1..]),
        // M205 T3 (`docs/milestones/M205.md`): the public adapter health
        // dashboard render + `--check` drift gate (the nightly refresh).
        Some("adapter-health") => adapter_program::run_adapter_health_cli(&args[1..]),
        _ => codegen(args.iter().any(|a| a == "--check")),
    }
}

/// M19 T3 — regenerates the man pages from the `braid` clap definition
/// (`clap_mangen`): `docs/man/braid.1` plus one page per subcommand.
///
/// # Errors
///
/// Returns an error when a page cannot be rendered or written.
fn man_pages(args: &[String]) -> Result<()> {
    let check = args.iter().any(|a| a == "--check");
    let out_dir = repo_root().join("docs/man");
    std::fs::create_dir_all(&out_dir).with_context(|| format!("creating {}", out_dir.display()))?;
    let command = braid_cli::build_cli();
    let root_page = clap_mangen::Man::new(command.clone());
    let mut buffer = Vec::new();
    root_page.render(&mut buffer)?;
    let mut written = 1_usize;
    let mut stale = Vec::new();
    write_man_page(&out_dir, "braid.1", &buffer, check, &mut stale)?;
    for sub in command.get_subcommands() {
        let page = clap_mangen::Man::new(sub.clone());
        let mut buffer = Vec::new();
        page.render(&mut buffer)?;
        let name = sub.get_name().replace('-', "_");
        write_man_page(
            &out_dir,
            &format!("braid-{name}.1"),
            &buffer,
            check,
            &mut stale,
        )?;
        written += 1;
    }
    if check {
        if !stale.is_empty() {
            bail!(
                "{} man page(s) out of date: {} (regenerate with `cargo run -p xtask -- man-pages`)",
                stale.len(),
                stale.join(", ")
            );
        }
        println!("man-pages ok: {written} pages match the CLI definition");
    } else {
        println!("wrote {written} man pages to {}", out_dir.display());
    }
    Ok(())
}

/// Writes one generated man page, or records it as stale under `--check`.
fn write_man_page(
    out_dir: &std::path::Path,
    name: &str,
    buffer: &[u8],
    check: bool,
    stale: &mut Vec<String>,
) -> Result<()> {
    let path = out_dir.join(name);
    if check {
        match std::fs::read(&path) {
            Ok(actual) if actual == buffer => {}
            _ => stale.push(name.to_string()),
        }
        return Ok(());
    }
    std::fs::write(&path, buffer).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod adapter_program_tests;

#[cfg(test)]
mod tests {
    use super::{repo_root, scan_workflows, uses_pin_violation, uses_value_from_line};

    // The gate below pins this acceptance criterion from `docs/milestones/M3.md`
    // (Pull-request CI pipeline, ROADMAP.md §7 Phase A, M3 — `REL`, M):
    //
    // > **A4.** All actions are SHA-pinned (verified by a lint step).

    #[test]
    fn m3_a4_rejects_mutable_tag_ref() {
        assert!(uses_pin_violation("actions/checkout@v7").is_some());
    }

    #[test]
    fn m3_a4_rejects_branch_ref() {
        assert!(uses_pin_violation("dtolnay/rust-toolchain@stable").is_some());
    }

    #[test]
    fn m3_a4_rejects_short_sha() {
        assert!(uses_pin_violation("pnpm/action-setup@73e4699").is_some());
    }

    #[test]
    fn m3_a4_rejects_empty_ref() {
        assert!(uses_pin_violation("actions/checkout@").is_some());
    }

    #[test]
    fn m3_a4_accepts_full_commit_sha_with_version_comment() {
        assert!(
            uses_pin_violation(
                "actions/checkout@11bd71901bbe5b1630ceea73d27597364c9af683 # v4.2.2"
            )
            .is_none()
        );
    }

    #[test]
    fn m3_a4_accepts_local_reusable_workflow() {
        assert!(uses_pin_violation("./.github/workflows/ci.yml").is_none());
    }

    #[test]
    fn m3_a4_accepts_docker_ref() {
        assert!(uses_pin_violation("docker://alpine:3.20").is_none());
    }

    #[test]
    fn uses_value_strips_comments_and_quotes() {
        assert_eq!(
            uses_value_from_line("      - uses: 'actions/checkout@v4' # why not"),
            Some("actions/checkout@v4")
        );
    }

    #[test]
    fn keyword_like_prefix_is_ignored() {
        assert_eq!(uses_value_from_line("reuses: nothing"), None);
    }

    #[test]
    fn non_yaml_files_are_skipped() {
        let dir = std::env::temp_dir().join("xtask-ci-pin-non-yml");
        let outcome = (|| -> Result<(), String> {
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            std::fs::write(dir.join("README.md"), "- uses: actions/checkout@v7\n")
                .map_err(|e| e.to_string())?;
            let violations = scan_workflows(&dir).map_err(|e| e.to_string())?;
            assert!(violations.is_empty(), "unexpected: {violations:?}");
            std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
            Ok(())
        })();
        if let Err(err) = outcome {
            fail(&err);
        }
    }

    #[test]
    fn scan_flags_unpinned_ref_in_real_file() {
        let dir = std::env::temp_dir().join("xtask-ci-pin-unpinned");
        let outcome = (|| -> Result<(), String> {
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            std::fs::write(dir.join("check.yml"), "- uses: actions/checkout@v7\n")
                .map_err(|e| e.to_string())?;
            let violations = scan_workflows(&dir).map_err(|e| e.to_string())?;
            assert_eq!(
                violations.len(),
                1,
                "expected one violation: {violations:?}"
            );
            assert_eq!(violations[0].file, ".github/workflows/check.yml");
            std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
            Ok(())
        })();
        if let Err(err) = outcome {
            fail(&err);
        }
    }

    /// Fails the test with `message` without `panic!`/`unwrap` (workspace lints).
    fn fail(message: &str) {
        assert!(message.is_empty(), "{message}");
    }

    #[test]
    fn every_committed_workflow_is_sha_pinned() {
        // M3 A4 gate over the real workflow files. Red while any workflow
        // pins a mutable tag or branch (release.yml before this milestone).
        let dir = repo_root().join(".github/workflows");
        match scan_workflows(&dir) {
            Ok(violations) => {
                use std::fmt::Write as _;
                let mut report = String::new();
                for v in &violations {
                    // String's `write!` is infallible; `let _ =` drops the
                    // `Result` without `unwrap` (workspace lints).
                    // String writes are infallible (std::fmt::Write on String).
                    let _ = write!(
                        report,
                        "\n  {}:{}: {} ({})",
                        v.file, v.line, v.uses, v.reason
                    );
                }
                assert!(report.is_empty(), "unpinned action refs (M3 A4):{report}");
            }
            Err(err) => fail(&format!("workflow scan failed: {err}")),
        }
    }
}

#[cfg(test)]
mod man_page_tests {
    use super::repo_root;
    use std::fs;

    /// The committed man pages (M19 T3, generated by `cargo run -p xtask --
    /// man-pages`) must exist and be non-empty roff output.
    #[test]
    fn committed_man_pages_are_fresh_roff() -> anyhow::Result<()> {
        let dir = repo_root().join("docs/man");
        let root_page = fs::read_to_string(dir.join("braid.1"))?;
        // clap_mangen roff pages open with .ie/.el setup lines; the .TH
        // title line is the marker this is a real man page.
        assert!(
            root_page.contains(".TH braid 1"),
            "braid.1 must be roff man output with a .TH title"
        );
        for expected in ["braid-status.1", "braid-focus.1", "braid-completions.1"] {
            let page = fs::read_to_string(dir.join(expected))?;
            assert!(page.contains(".TH "), "{expected} must be roff");
        }
        Ok(())
    }
}
