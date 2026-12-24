//! Mechanical M1 A3 split from `actors/registry.rs` (the source-file budget, `docs/milestones/M1.md` A3); public paths are unchanged — `actors/registry.rs` re-exports these items.

use crate::actors::registry::{ConfigView, TabSyncOutcome};
use crate::state::{DashboardInputs, PeerAudit, RepoDiscovery, RepoMatch};
use braid_git::discovery::DiscoveredRepo;
use braid_model::remote_host::{HostToken, RemoteHostId, RemoteHostPolicy};
use braid_model::{BraidConfig, ProjectWorkspace, TabContextPayload};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::oneshot;

/// Typed messages driving the registry actor. Every variant carries its own
/// reply channel; handler errors travel as `Err(String)` so the connection
/// layer keeps serving (M0 H-020).
pub enum RegistryMsg {
    NotifyFocused {
        browser: String,
        /// M46 T1: the profile that observed the focus.
        profile_id: String,
        window_id: i64,
        tab_id: i64,
        reply: oneshot::Sender<()>,
    },
    SyncTabs {
        tabs: Vec<TabContextPayload>,
        /// M46 T1: the profile the burst belongs to (session keys, A3).
        profile: String,
        reply: oneshot::Sender<Result<TabSyncOutcome, String>>,
    },
    FocusTab {
        tab: TabContextPayload,
        /// M46 T1: the profile the focus command targets.
        profile: String,
        reply: oneshot::Sender<()>,
    },
    FocusTarget {
        browser: String,
        /// M46 T1: the profile the focus command targets.
        profile_id: String,
        window_id: i64,
        tab_id: i64,
        learned: Vec<RepoMatch>,
        projects: Vec<ProjectWorkspace>,
        reply: oneshot::Sender<Result<(), String>>,
    },
    CycleProject {
        repo_name: Option<String>,
        projects: Vec<ProjectWorkspace>,
        frontmost: crate::commands::Frontmost,
        reply: oneshot::Sender<Result<(), String>>,
    },
    JumpNextAlert {
        projects: Vec<ProjectWorkspace>,
        reply: oneshot::Sender<Result<(), String>>,
    },
    ToggleMute {
        repo_name: String,
        duration_ms: u64,
        reply: oneshot::Sender<Result<u64, String>>,
    },
    /// M113 T2 (`docs/milestones/M113.md`): arms (never clears) the repo's
    /// snooze window from one of the plan's presets — the notification
    /// snooze buttons' handler. Replies with the effective bound.
    Snooze {
        repo_name: String,
        preset: braid_model::snooze::SnoozePreset,
        reply: oneshot::Sender<Result<u64, String>>,
    },
    /// M77 T3 (`docs/milestones/M77.md`): the user has seen the
    /// repository's merged receipts — the "since last visit" marker.
    ReceiptsSeen {
        repo: String,
        reply: oneshot::Sender<Result<braid_proto::v2::ReceiptsSeenResult, String>>,
    },
    /// The config write seam (M10 T2; M114 sound keys ride the M13 sink
    /// struct so the variant and the applier stay under the pedantic arity
    /// limit).
    UpdateConfig {
        update: crate::commands::ConfigUpdate,
        reply: oneshot::Sender<Result<Vec<String>, String>>,
    },
    /// M114 T2 (`docs/milestones/M114.md`: "In-app preview in settings"):
    /// the settings window's preview button — the actor builds the
    /// localized preview payload for the requested kind, resolves the
    /// configured sound and delivers the banner through the production
    /// notifier (the app channel or the helper fallback). Replies with the
    /// resolved sound; an unknown kind is the coded `E3004` params
    /// rejection the router produces before the actor is reached.
    SoundPreview {
        kind: braid_platform::AlertKind,
        reply: oneshot::Sender<Result<braid_proto::v2::SoundPreviewResult, String>>,
    },
    /// M91 T4: "Quit completely" — the registry actor emits
    /// [`crate::actors::effects::Effect::QuitDaemon`]; the effects executor
    /// flips the shutdown watch and the production graceful-shutdown loop
    /// drains (persist → socket removal). The reply fires as soon as the
    /// effect is enqueued, never after the drain.
    QuitDaemon {
        reply: oneshot::Sender<Result<(), String>>,
    },
    SetReposRoot {
        root_dir: String,
        reply: oneshot::Sender<Result<Vec<String>, String>>,
    },
    ConfigView {
        reply: oneshot::Sender<ConfigView>,
    },
    /// M66 T3 (`docs/milestones/M66.md`): pin a validated repository into
    /// the catalogue (config mutation, persisted via the executor).
    RepoPin {
        path: String,
        name: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// M66 T3: unpin a repository; `Ok(false)` when it was not pinned.
    RepoUnpin {
        path: String,
        reply: oneshot::Sender<Result<bool, String>>,
    },
    /// M96 T2 slice 2 (`docs/milestones/M96.md`: "Repositories: roots,
    /// depth, ignore"): the per-root depth/ignore write seam the settings
    /// window's Repositories pane edits through. The actor validates against
    /// the configured roots, upserts the [`braid_model::config::RootOption`]
    /// and persists through the executor. `path` is the file the connection's
    /// session pinned (the describe's read-back file); `None` falls back to
    /// the registry's own config path, then the platform default — the same
    /// resolution order the `config.describe` read follows.
    RootOptionsSet {
        root: String,
        depth: Option<u32>,
        ignore: Vec<String>,
        path: Option<PathBuf>,
        reply: oneshot::Sender<Result<Vec<String>, String>>,
    },
    /// M96 slice 3 (`docs/milestones/M96.md` T4: "Import/export settings;
    /// reset."): the settings window's document write seam — `config.import`
    /// and `config.reset` both land here after the handler layer parsed and
    /// validated the document through the loader. The actor writes the
    /// document verbatim through the executor (the file keeps its shape and
    /// comments; v2-only sections survive the round trip), applies the
    /// projection the way the M14 reload does (self-write-safe, live, no
    /// restart — A2) and answers the changed keys. `path` is the file the
    /// connection's session pinned (the describe's read-back file); `None`
    /// falls back to the registry's own config path, then the platform
    /// default — the same resolution order `RootOptionsSet` follows.
    ConfigDocument {
        /// Boxed like `PersistConfig`: the v2 config's section set pushes
        /// the payload past the `large_enum_variants` threshold.
        config: Box<braid_model::config_v2::ConfigV2>,
        document: String,
        path: Option<PathBuf>,
        reply: oneshot::Sender<Result<Vec<String>, String>>,
    },
    /// M96 T2 slice 2: the M35 platform-registry catalogue the Agents &
    /// Sites, Browsers and Editors & Terminals panes render (the installed
    /// probe answers per row, exactly like the editor catalogue).
    PlatformCatalogue {
        reply: oneshot::Sender<braid_proto::v2::PlatformCatalogueResult>,
    },
    /// M96 T2 slice 2: the M110 policy preview the Notifications pane
    /// renders — the effective policy set plus the pause gate, flattened
    /// for the pane.
    NotifyPolicies {
        reply: oneshot::Sender<braid_proto::v2::NotificationPoliciesResult>,
    },
    /// M97 (`docs/milestones/M97.md`): the permissions center's fresh
    /// probe run — one tri-state answer per tracked kind (A1's live
    /// re-check; the run-dir ledger/update-state work happens in the
    /// router's blocking task, INV-01).
    PermissionsProbe {
        reply: oneshot::Sender<crate::permissions_describe::ProbeAnswer>,
    },
    /// M66 T3: read the current catalogue.
    CatalogueView {
        reply: oneshot::Sender<Vec<DiscoveredRepo>>,
    },
    /// M66 T2: replace the catalogue (watcher / `repo.list` refresh) and
    /// persist the durable mirror when it changed.
    RecordCatalogue {
        repos: Vec<DiscoveredRepo>,
        reply: oneshot::Sender<bool>,
    },
    /// M66 watcher input: the expanded roots and pinned paths.
    DiscoveryInputs {
        reply: oneshot::Sender<crate::catalogue::DiscoveryInputs>,
    },
    DashboardInputs {
        reply: oneshot::Sender<DashboardInputs>,
    },
    LearnMatches {
        matches: Vec<RepoMatch>,
    },
    ValidationDeps {
        reply: oneshot::Sender<(BraidConfig, RepoDiscovery)>,
    },
    OpenTarget {
        canonical: PathBuf,
        as_editor: bool,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// M57 T1/T2 (`docs/milestones/M57.md`): focus a terminal-backed
    /// session through the configured terminal's driver. The spawns run on
    /// the effects executor (INV-01); the reply carries the honest-state
    /// [`braid_platform::terminal::FocusReport`]. M209 T2: a `remote_host`
    /// address resolves the local `ssh <host>` tab through the M53 sweep
    /// instead of a caller-known tty/pid.
    FocusTerminal {
        tty: Option<String>,
        pid: Option<u32>,
        /// The remote host the session's SSH connection targets (M209 T2).
        remote_host: Option<String>,
        reply: oneshot::Sender<Result<braid_platform::terminal::FocusReport, String>>,
    },
    SetScanner {
        discovery: RepoDiscovery,
    },
    RecordPeerAudit {
        audit: PeerAudit,
    },
    PeerAuditRing {
        reply: oneshot::Sender<Vec<PeerAudit>>,
    },
    PersistNow {
        reply: oneshot::Sender<Result<Vec<String>, String>>,
    },
    /// M13 T1: one tab closed — evict its session, payload and binding.
    TabClosed {
        browser: String,
        /// M46 T1: the profile that owns the closed tab.
        profile_id: String,
        window_id: i64,
        tab_id: i64,
        reply: oneshot::Sender<()>,
    },
    /// M13 A3: the browser restarted — bump its session epoch. M46 T1: the
    /// epoch is per `(browser, profile)`; siblings restart independently.
    BrowserRestarted {
        browser: String,
        /// M46 T1: the restarted profile.
        profile_id: String,
        reply: oneshot::Sender<()>,
    },
    /// M13 T2 test/operator seam: barrier that completes after every queued
    /// store batch has been applied by the effects executor.
    FlushStore {
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// M14 T3: a reloaded layered configuration; applied only when it
    /// differs from the live config (self-write detection) and announced on
    /// the push channel (`config.changed`).
    ApplyReloadedConfig {
        config: BraidConfig,
        reply: oneshot::Sender<bool>,
    },
    /// M54 T2 (`docs/milestones/M54.md`): one `asp.report` — the connection
    /// layer already audited the peer (M9 T2) and resolved the optional
    /// location hint; the actor applies the report through the ASP registry
    /// and feeds the synthesized tab into the sync pipeline.
    AspReport {
        params: braid_proto::v2::AspReportParams,
        repo: Option<PathBuf>,
        uid: Option<u32>,
        /// M210 T1: a parsed `vscode-remote://` workspace hint — the actor
        /// resolves the repo alias + forge ref through the M210 resolver.
        remote: Option<braid_platform::workspace_parse::RemoteWorkspace>,
        reply: oneshot::Sender<Result<braid_proto::v2::AspReportResult, String>>,
    },
    /// M209 T1/T3 (`docs/milestones/M209.md`): one `asp.report` arriving over
    /// the SSH-forwarded remote ingress. The ingress parsed the host + token
    /// from the frame; the actor admits via [`RemoteHostPolicy`], rate-limits
    /// per host, resolves the repo alias and feeds the report through the
    /// same ASP pipeline a local report uses. A refusal carries the coded
    /// `E2001`/`E4005` wire string like a local rejection.
    AspRemoteReport {
        host: RemoteHostId,
        token: HostToken,
        params: braid_proto::v2::AspReportParams,
        reply: oneshot::Sender<Result<braid_proto::v2::AspReportResult, String>>,
    },
    /// M209 T3 + M14 T3: a reloaded `[remote]` section — the live trust policy
    /// is swapped so the ingress consults the new registry on the next frame
    /// without a restart (mirrors `ApplyReloadedConfig`).
    ApplyRemoteHosts {
        policy: Arc<dyn RemoteHostPolicy>,
        reply: oneshot::Sender<bool>,
    },
    /// M190 T3 (`docs/milestones/M190.md`): a reloaded `[matching]`
    /// section — the embedding-signal opt-in is swapped so the next
    /// dashboard assembly attaches (or drops) the vocabulary-embedding
    /// channel without a restart (mirrors `ApplyRemoteHosts`).
    ApplyMatchEmbeddingPolicy {
        enabled: bool,
        reply: oneshot::Sender<bool>,
    },
    /// M71 T2 (`docs/milestones/M71.md`): upsert one validated project
    /// group (create or edit) — the actor owns the directory; the mirror
    /// batch rides the effects executor (T4).
    ProjectSet {
        group: braid_model::ProjectGroup,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// M71 T2: remove one project group; `Ok(false)` when unknown.
    ProjectRemove {
        name: String,
        reply: oneshot::Sender<Result<bool, String>>,
    },
    /// M71 A1: the project mute cascade — arms (or clears, `0`) every
    /// member repo's window and reports the per-member results.
    ProjectMute {
        name: String,
        duration_ms: u64,
        reply: oneshot::Sender<Result<braid_proto::v2::ProjectMuteResult, String>>,
    },
    /// M71 T2: list the groups, sorted by name.
    ProjectList {
        reply: oneshot::Sender<Result<Vec<braid_model::ProjectGroup>, String>>,
    },
    /// M71 T1: the deterministic group suggestions over the catalogue.
    ProjectSuggest {
        reply: oneshot::Sender<Result<Vec<braid_model::ProjectGroup>, String>>,
    },
    /// M72 T1 (`docs/milestones/M72.md`): one agent process event forwarded
    /// from the M53 detector — the CLI-session derivation input.
    SessionProcessObserved {
        agent_id: String,
        pid: u32,
        repo: Option<PathBuf>,
        title: Option<String>,
        at_ms: u64,
    },
    /// M72 T4: the session list (optional kind/status filters).
    SessionList {
        kind: Option<String>,
        status: Option<String>,
        reply: oneshot::Sender<Result<Vec<braid_proto::v2::SessionSummary>, String>>,
    },
    /// M72 T4: one session by id (honest absence).
    SessionGet {
        id: String,
        reply: oneshot::Sender<Result<Option<braid_proto::v2::SessionSummary>, String>>,
    },
    /// M72 T4: the user-archive lifecycle action.
    SessionArchive {
        id: String,
        reply: oneshot::Sender<Result<bool, String>>,
    },
    /// M95 T1 (`docs/milestones/M95.md`): the bounded turn timeline of one
    /// session — the completed ring plus the in-flight turn, honest
    /// absence when the id is unknown.
    SessionTimeline {
        id: String,
        limit: Option<u32>,
        reply: oneshot::Sender<Result<braid_proto::v2::SessionTimelineResult, String>>,
    },
    /// M72 A3: the snapshot actor pulls the uniform summaries.
    SessionsSnapshot {
        reply: oneshot::Sender<Vec<braid_proto::v2::SessionSummary>>,
    },
    /// M116 T2 (`docs/milestones/M116.md`): the attention inbox's honest
    /// snapshot — the active queue in the shared order plus the badge
    /// counts (the `inbox.list` read).
    InboxList {
        reply: oneshot::Sender<Result<braid_proto::v2::InboxListResult, String>>,
    },
    /// M116 T2: acknowledge one attention item (the E action); `Ok(false)`
    /// answers an unknown or already-resolved id honestly (INV-15).
    InboxAck {
        id: String,
        reply: oneshot::Sender<Result<braid_proto::v2::InboxAckResult, String>>,
    },
    /// M116 T2: park one attention item until an M113 preset's bound (the
    /// S action); the reply carries the return bound.
    InboxSnooze {
        id: String,
        preset: braid_model::snooze::SnoozePreset,
        reply: oneshot::Sender<Result<braid_proto::v2::InboxSnoozeResult, String>>,
    },
    /// M117 A1 (`docs/milestones/M117.md`: "Entering a Focus mode applies
    /// the mapped preset within 1 s and reverts on exit"): the Focus
    /// Filter intent's apply/revert — engages or clears the live overlay
    /// on the notification config; the reply carries the honest outcome.
    ApplyFocusMode {
        mode: String,
        active: bool,
        reply: oneshot::Sender<Result<braid_proto::v2::NotificationsFocusResult, String>>,
    },
    /// M70 T1 (`docs/milestones/M70.md`): one user correction (pin /
    /// not-repo-X / ignore) — the actor owns the live layer; the mirror
    /// batch rides the effects executor (T2 alias feed included).
    CorrectionSet {
        platform: String,
        conversation_id: String,
        action: braid_model::corrections::CorrectionAction,
        reply: oneshot::Sender<Result<braid_proto::v2::LearningCorrectResult, String>>,
    },
    /// M70 T1: the unpin action (removes the conversation's correction).
    CorrectionRemove {
        platform: String,
        conversation_id: String,
        reply: oneshot::Sender<Result<braid_proto::v2::LearningUnpinResult, String>>,
    },
    /// M70 T2/T3: the settings data — corrections + learned aliases.
    LearningList {
        reply: oneshot::Sender<Result<braid_proto::v2::LearningListResult, String>>,
    },
    /// M70 T2: the settings alias delete.
    LearningAliasRemove {
        alias: String,
        reply: oneshot::Sender<Result<braid_proto::v2::LearningAliasRemoveResult, String>>,
    },
    /// M70 T3: reset-learning (both families).
    LearningReset {
        reply: oneshot::Sender<Result<braid_proto::v2::LearningResetResult, String>>,
    },
    /// M70 T3/A3: the local export document.
    LearningExport {
        reply: oneshot::Sender<Result<String, String>>,
    },
    /// M70 T3: import an export document (merge).
    LearningImport {
        document: String,
        reply: oneshot::Sender<Result<braid_proto::v2::LearningImportResult, String>>,
    },
    /// M132 T4 (`docs/milestones/M132.md`): the extension reported one
    /// batch of artifact-capture outcomes; the actor records them in the
    /// bounded ledger and answers with the summary counts.
    CaptureReport {
        outcomes: Vec<braid_proto::CaptureOutcome>,
        reply: oneshot::Sender<Result<CaptureReportSummary, String>>,
    },
    /// M132 T4: the aggregate capture counters (doctor/operator seam).
    CaptureSummary {
        reply: oneshot::Sender<CaptureReportSummary>,
    },
    /// M132 T4: the bounded capture ledger, oldest first.
    CaptureEventRing {
        reply: oneshot::Sender<Vec<braid_proto::CaptureOutcome>>,
    },
    /// M146 (`docs/milestones/M146.md`): the worker's honest receipt for one
    /// pushed `deliver_context` command; the actor records it in the
    /// bounded deliver ledger and answers with the summary counts.
    DeliverContextReport {
        outcome: braid_proto::DeliverContextOutcome,
        reply: oneshot::Sender<Result<DeliverReportSummary, String>>,
    },
    /// M146: the aggregate deliver counters (doctor/operator seam).
    DeliverContextSummary {
        reply: oneshot::Sender<DeliverReportSummary>,
    },
    /// M146: the bounded deliver ledger, oldest first.
    DeliverEventRing {
        reply: oneshot::Sender<Vec<braid_proto::DeliverContextOutcome>>,
    },
    /// M182 (`docs/milestones/M182.md`): the honest loop status for one
    /// branch (the `ci_loop.status` explain surface).
    CiLoopStatus {
        branch: String,
        reply: oneshot::Sender<Result<braid_proto::v2::CiLoopStatusResult, String>>,
    },
    /// M182 T1: binds a branch to the agent session (and optional push
    /// target) the pack is delivered to.
    CiLoopBind {
        params: braid_proto::v2::CiLoopBindParams,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// M182 A1: confirms the pending proposal and pushes the pack to the
    /// bound target through the §7 command channel.
    CiLoopConfirm {
        branch: String,
        reply: oneshot::Sender<Result<braid_proto::v2::CiLoopConfirmResult, String>>,
    },
    /// M182 T2: hits the stop switch for one branch.
    CiLoopStop {
        branch: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// M182 T2: clears the stop switch for one branch.
    CiLoopResume {
        branch: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// M184 (`docs/milestones/M184.md`): one prompt-hook report the
    /// tracker folds (A2: the notification rides the platform notifier).
    ShellReport {
        params: braid_proto::v2::ShellReportParams,
        reply: oneshot::Sender<Result<braid_proto::v2::ShellReportResult, String>>,
    },
}

/// The M132 T4 capture receipt: how many outcomes were recorded and how
/// many settled captured vs skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureReportSummary {
    pub recorded: u32,
    pub captured: u32,
    pub skipped: u32,
}

/// The M146 deliver receipt: how many outcomes were recorded and how many
/// settled delivered vs degraded (clipboard/locked/not-found/failed — a
/// degraded push is never counted as a delivery, INV-15).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeliverReportSummary {
    pub recorded: u32,
    pub delivered: u32,
    pub degraded: u32,
}
