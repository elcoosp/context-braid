//! IPC protocol types for `ContextBraid`: the line-delimited JSON messages
//! exchanged over the Unix socket between the daemon and its clients
//! (extension host, Raycast, CLI).
//!
//! Split out of `braid-core/src/ipc.rs` by the workspace restructure
//! (`docs/milestones/M1.md`). Schema-first code generation for TypeScript and
//! Swift arrives with M6; until then these types are the single Rust source of
//! truth for the wire format.
//!
//! The v2 envelope types live in [`v2`] (schema-first, M6); the legacy
//! `IpcMessage` enum below is the v1 surface served by the M5 shim. The
//! coded error taxonomy shared by every surface lives in [`error_codes`]
//! (M29, generated from `schema/error_codes.yaml`).

rust_i18n::i18n!();

pub mod error_codes;
pub mod v2;
/// The M132 `artifact.*` catalogue methods (`docs/milestones/M132.md`;
/// re-exported through `v2`, own file for the M1 A3 source budget).
pub mod v2_artifacts;
/// The M77 receipts methods (re-exported through `v2`; own file for the
/// M1 A3 source budget).
pub mod v2_asp;
/// The M182 `ci_loop.*` methods (`docs/milestones/M182.md`; re-exported
/// through `v2`, own file for the M1 A3 source budget).
pub mod v2_ci_loop;
/// The M23 compatibility engine (`docs/milestones/M23.md`): the pure
/// version-skew evaluator and the embedded `schema/compat.json` matrix,
/// shared by the daemon and every client — own file for the M1 A3 source
/// budget, re-exported through `v2`.
pub mod v2_compat;
pub mod v2_learning;
/// The M152 `note.*` / `bookmark.*` catalogue methods
/// (`docs/milestones/M152.md`; re-exported through `v2`, own file for the
/// M1 A3 source budget).
pub mod v2_notes;
/// The M95 `pack.build` method (`docs/milestones/M95.md`; re-exported
/// through `v2`, own file for the M1 A3 source budget).
pub mod v2_pack;
pub mod v2_receipts;
/// The M159 `queue.*` catalogue methods (`docs/milestones/M159.md`; the
/// review queue's triage surface — re-exported through `v2`, own file for
/// the M1 A3 source budget).
pub mod v2_review_queue;
/// The M184 `shell.report` method (`docs/milestones/M184.md`; re-exported
/// through `v2`, own file for the M1 A3 source budget).
pub mod v2_shell;
/// The M156 `storage.*` catalogue methods (`docs/milestones/M156.md`):
/// the retention/cleanup wire surface.
pub mod v2_storage;
/// The M48 `artifact.zip_fetch` methods (`docs/milestones/M48.md`;
/// re-exported through `v2`, own file for the M1 A3 source budget).
pub mod v2_zip_fetch;

use braid_model::domain::{ProjectWorkspace, TabContextPayload};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// M46 T1 (`docs/milestones/M46.md`): the profile placeholder used by every
/// peer that predates per-profile awareness — the daemon keys sessions per
/// `(browser, profile_id)` and the default profile keeps the legacy
/// single-profile behaviour byte-compatible on the wire.
pub const DEFAULT_PROFILE_ID: &str = "default";

/// Serde default producer for the M46 `profile_id` fields (old payloads
/// deserialize as [`DEFAULT_PROFILE_ID`]).
#[must_use]
pub fn default_profile_id() -> String {
    DEFAULT_PROFILE_ID.to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct BrowserCommand {
    pub action: String,
    /// M46 T2: the pushed command names the profile it targets so hosts
    /// serving several profiles can drop foreign commands client-side too.
    #[serde(default = "default_profile_id")]
    pub profile_id: String,
    pub window_id: i64,
    pub tab_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcMessage {
    SyncTabs {
        browser: String,
        /// M46 T1: the browser profile the tabs belong to (session keys, A3).
        #[serde(default = "default_profile_id")]
        profile_id: String,
        tabs: Vec<TabContextPayload>,
    },
    GetDashboard,
    SubscribeHost {
        browser: String,
        /// M46 T1: the per-profile identity of the subscribing host.
        #[serde(default = "default_profile_id")]
        profile_id: String,
    },
    NotifyTabFocused {
        browser: String,
        /// M46 T1: the profile that observed the focus.
        #[serde(default = "default_profile_id")]
        profile_id: String,
        window_id: i64,
        tab_id: i64,
    },
    DashboardResponse {
        projects: Vec<ProjectWorkspace>,
    },
    FocusTarget {
        browser: String,
        /// M46 T1: the profile the focus command targets.
        #[serde(default = "default_profile_id")]
        profile_id: String,
        window_id: i64,
        tab_id: i64,
    },
    OpenEditor {
        repo_path: String,
    },
    OpenTerminal {
        repo_path: String,
    },
    JumpNextAlert,
    ToggleRepoMute {
        repo_name: String,
        duration_ms: u64,
    },
    CycleProject {
        repo_name: Option<String>,
    },
    UpdateConfig {
        auto_download_zip: Option<bool>,
        favorite_editor: Option<String>,
        #[serde(default)]
        notify_when_focused: Option<bool>,
        /// M91 T4 (`docs/milestones/M91.md`): the "Pause `ContextBraid`"
        /// toggle rides the existing config mutation (persisted with the
        /// rest of the config). `None` leaves the flag untouched so older
        /// senders that never name the field keep their semantics.
        #[serde(default)]
        paused: Option<bool>,
        /// M100 T3 (`docs/milestones/M100.md`): the Spotlight donation
        /// gate — `None` leaves the flag untouched, the same semantics
        /// older senders keep.
        #[serde(default)]
        spotlight_indexing: Option<bool>,
    },
    /// M91 T4: "Quit completely" — a local operator peer (the app's
    /// `BraidLaunch` service after unregistering the login item, or
    /// `braid daemon quit`) asks the daemon to drain. The daemon answers
    /// `ack` first, then runs the same graceful shutdown SIGINT/SIGTERM use
    /// (M10 T3: persist → stop accepting → remove socket), so the launchd
    /// supervisor sees a clean exit rather than a crash. Private-IPC rules
    /// (INV-10: 0600 socket + peer-credential admission) are the trust
    /// boundary, the same tier that may run `pkill braid`.
    QuitDaemon,
    /// M0 H-054: lets the Raycast empty state point the daemon at a new
    /// repositories root without hand-editing `config.toml`.
    SetReposRoot {
        root_dir: String,
    },
    /// M13 T1 (`docs/milestones/M13.md`): the peer announces that one tab
    /// closed; the daemon evicts the tab's session, payload and binding
    /// immediately instead of waiting for the TTL.
    TabClosed {
        browser: String,
        /// M46 T1: the profile that owns the closed tab.
        #[serde(default = "default_profile_id")]
        profile_id: String,
        window_id: i64,
        tab_id: i64,
    },
    /// M13 A3: the peer announces that a browser restarted; the daemon bumps
    /// the browser's session epoch so reused tab ids cannot inherit stale
    /// bindings.
    BrowserRestarted {
        browser: String,
        /// M46 T1: only this profile's session epoch is bumped.
        #[serde(default = "default_profile_id")]
        profile_id: String,
    },
    BrowserCommand {
        commands: Vec<BrowserCommand>,
    },
    Ack,
    /// M0 H-020: the daemon answers malformed/failed requests with a typed
    /// error reply instead of staying silent, and never closes the connection
    /// on a handler error. Error codes follow the M5 registry
    /// (`docs/protocol/v2.md`): `E1xxx` transport, `E3xxx` validation,
    /// `E4xxx` state.
    Error {
        code: u16,
        message: String,
    },
    /// M132 T4 (`docs/milestones/M132.md`): the extension reports every
    /// artifact-capture attempt with its idempotency key and terminal reason
    /// (`captured`, or `skipped` for `dedupe` / `baseline` / `disabled` /
    /// `transport_unavailable`). The daemon records the outcomes in a
    /// bounded ledger (INV-13) — the capture pipeline's observability seam.
    CaptureReport {
        browser: String,
        /// M46 T1: the profile the captures belong to.
        #[serde(default = "default_profile_id")]
        profile_id: String,
        outcomes: Vec<CaptureOutcome>,
    },
    /// M146 (`docs/milestones/M146.md`): the worker's honest receipt for one
    /// pushed `deliver_context` command — the composer-delivery outcome the
    /// M146 engine produced (delivered, the clipboard/locked/not-found
    /// degradations, or a bounded failure reason). The daemon records it in
    /// a bounded ledger (INV-13) so the push is observable end-to-end.
    DeliverContextReport {
        browser: String,
        /// M46 T1: the profile the delivery belongs to.
        #[serde(default = "default_profile_id")]
        profile_id: String,
        outcome: DeliverContextOutcome,
    },
}

/// The capture kinds the extension pipeline can report (M132 T1: links,
/// buttons, API endpoints, code blocks with file paths, generated-file
/// lists) plus the shipped ZIP flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CaptureArtifactKind {
    Zip,
    Link,
    Button,
    ApiEndpoint,
    CodeBlock,
    GeneratedFiles,
}

/// Terminal capture states (M132 T4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CaptureStatus {
    Captured,
    Skipped,
}

/// Skip vocabulary pinned by the plan (`ROADMAP.md` M132 T4): dedupe,
/// baseline, disabled — plus the honest retryable transport state (INV-15).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CaptureSkipReason {
    Dedupe,
    Baseline,
    Disabled,
    TransportUnavailable,
}

/// One reported capture attempt (M132 T4): identified by the
/// `(platform, conversation, artifact_id)` idempotency key grammar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CaptureOutcome {
    /// The adapter/platform id (`zai`, `gemini`, …).
    pub platform: String,
    /// The stable conversation the artifact belongs to (M39/M72).
    pub conversation_id: String,
    /// Stable artifact identity (normalized URL or click-derived id).
    pub artifact_id: String,
    pub kind: CaptureArtifactKind,
    pub status: CaptureStatus,
    /// Present exactly when `status` is [`CaptureStatus::Skipped`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<CaptureSkipReason>,
    /// The resolved URL, when the capture carries one (bounded, INV-10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// The per-report outcome budget (INV-10: every input is size-bounded) — a
/// `capture_report` carrying more is rejected with the coded validation
/// error before any recording happens.
pub const MAX_CAPTURE_OUTCOMES: usize = 64;

/// Field-length budget for one outcome (INV-10): the artifact id and URL are
/// untrusted peer input; anything longer is rejected wholesale.
pub const MAX_CAPTURE_FIELD_LEN: usize = 2048;

/// Returns how many outcomes exceed the [`MAX_CAPTURE_OUTCOMES`] budget
/// (0 = within bounds); the daemon handler turns a positive excess into the
/// `E3004` coded error.
#[must_use]
pub fn capture_outcomes_payload_excess(outcomes: &[CaptureOutcome]) -> usize {
    outcomes.len().saturating_sub(MAX_CAPTURE_OUTCOMES)
}

/// Returns true when every field of the outcome respects the string budgets
/// (INV-10); the daemon handler rejects the whole report otherwise.
#[must_use]
pub fn capture_outcome_fields_bounded(outcome: &CaptureOutcome) -> bool {
    [
        outcome.platform.as_str(),
        outcome.conversation_id.as_str(),
        outcome.artifact_id.as_str(),
    ]
    .into_iter()
    .chain(outcome.url.iter().map(String::as_str))
    .all(|field| field.len() <= MAX_CAPTURE_FIELD_LEN)
}

/// The composer-delivery outcome kinds (M146): the honest vocabulary the
/// worker reports for one pushed `deliver_context` command — a delivery,
/// one of the plan's degradations, or a bounded failure (INV-15: the
/// daemon learns what actually happened, never a fabricated insertion).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeliverOutcomeKind {
    /// The composer received the full text (nothing was submitted — M146
    /// A2 stays the engine's invariant, not this report's business).
    Delivered,
    /// M146 A3: the platform degraded to the clipboard.
    ClipboardFallback,
    /// The composer is locked by a turn anchor (M40).
    ComposerLocked,
    /// No composer resolved for the matched tab.
    ComposerNotFound,
    /// The insertion failed for a bounded, reported reason.
    Failed,
}

/// One composer-delivery receipt (M146): the tab the push targeted, the
/// session the pack belonged to (the M182 bind's echo, empty when the push
/// carried none) and the typed outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DeliverContextOutcome {
    /// The session id the pushed pack rode (bounded, INV-10).
    #[serde(default)]
    pub session_id: String,
    /// The tab the composer lived in.
    pub tab_id: i64,
    /// The honest outcome kind.
    pub kind: DeliverOutcomeKind,
    /// Present exactly when `kind` is [`DeliverOutcomeKind::Failed`]
    /// (bounded, INV-10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Field-length budget for one delivery report (INV-10): the session id and
/// the failure reason are untrusted peer input; anything longer is rejected
/// wholesale with the coded validation error.
pub const MAX_DELIVER_REPORT_FIELD_LEN: usize = 2048;

/// Returns true when every field of the outcome respects the string budgets
/// (INV-10); the daemon handler rejects the whole report otherwise.
#[must_use]
pub fn deliver_context_outcome_fields_bounded(outcome: &DeliverContextOutcome) -> bool {
    [outcome.session_id.as_str()]
        .into_iter()
        .chain(outcome.reason.iter().map(String::as_str))
        .all(|field| field.len() <= MAX_DELIVER_REPORT_FIELD_LEN)
}

/// Convenience re-export so protocol consumers see the domain payloads they
/// appear alongside on the wire.
pub use braid_model::domain::WindowBounds;
