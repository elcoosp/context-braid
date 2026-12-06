//! The M38 status grammar and machine inputs (`docs/milestones/M38.md`
//! T1): states, kinds, sources, observations and the machine knobs. The
//! transition rules live in [`super::StatusMachineV2`]; the prose spec in
//! `docs/state-machine.md`.

/// TTL of DOM-sourced evidence (an engine tick that saw a status signal).
pub const DOM_TTL_MS: u64 = 30_000;
/// TTL of network-sourced evidence (request start/end bookkeeping).
pub const NETWORK_TTL_MS: u64 = 15_000;
/// TTL of title-sourced evidence (window-title extraction).
pub const TITLE_TTL_MS: u64 = 60_000;
/// TTL of visibility-sourced evidence (tab focus/hidden transitions).
pub const VISIBILITY_TTL_MS: u64 = 30_000;
/// TTL of reported-sourced evidence (`sync_tabs` claims from the extension).
/// Matches the daemon's 180 s tab TTL so revalidation never outlives the
/// session cache.
pub const REPORTED_TTL_MS: u64 = 180_000;
/// TTL of artifact-sourced evidence (ZIP/turn completion detection).
pub const ARTIFACT_TTL_MS: u64 = 600_000;
/// TTL of attention evidence: `needs_attention` decays to `unknown` after
/// this long without fresh attention observations.
pub const ATTENTION_TTL_MS: u64 = 300_000;
/// TTL of completion evidence: `completed` decays to `unknown` after this
/// long without fresh completion observations.
pub const COMPLETED_TTL_MS: u64 = 600_000;
/// Hysteresis floor (A3): a state younger than this cannot be left toward
/// lower-precedence evidence. Matches the daemon's 1.2 s anti-glitch default
/// (`notifications.min_working_ms`).
pub const MIN_STABLE_MS: u64 = 1_200;
/// Default focus window (T3): a completed turn clears once the user keeps
/// the tab focused for longer than N milliseconds. Configurable per machine
/// via [`MachineConfig::completed_focus_clear_ms`].
pub const DEFAULT_COMPLETED_FOCUS_CLEAR_MS: u64 = 5_000;

/// The T1 status grammar. `needs_attention` and `completed` carry their
/// kinds; `completed` additionally carries the `turn_id` of the finished
/// turn (T3: "a first-class event with `turn_id`").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusV2 {
    /// No fresh evidence of any kind (T1: explicit unknown).
    Unknown,
    /// The agent page is open but idle (confirmed evidence).
    Idle,
    /// A turn is running (confirmed or network-window evidence).
    Working,
    /// The agent needs the user; the kind is set by the raising evidence.
    NeedsAttention(AttentionKind),
    /// A turn finished; `turn_id` identifies the finished turn when known.
    Completed {
        /// What finished the turn.
        kind: CompletionKind,
        /// The finished turn's id, when the evidence carried one.
        turn_id: Option<String>,
    },
}

impl StatusV2 {
    /// The turn id of a completed state (T3), `None` for every other state.
    #[must_use]
    pub fn turn_id(&self) -> Option<&str> {
        match self {
            StatusV2::Completed { turn_id, .. } => turn_id.as_deref(),
            _ => None,
        }
    }

    /// The wire (v1) projection: `unknown` maps to `idle` on the payload —
    /// the explicit unknown stays a machine-level concept, matching the
    /// pre-M38 wire contract (M5/M7 protocol stability).
    #[must_use]
    pub fn to_v1(&self) -> crate::domain::AgentStatus {
        match self {
            StatusV2::Unknown | StatusV2::Idle => crate::domain::AgentStatus::Idle,
            StatusV2::Working => crate::domain::AgentStatus::Working,
            StatusV2::NeedsAttention(_) => crate::domain::AgentStatus::NeedsAttention,
            StatusV2::Completed { .. } => crate::domain::AgentStatus::Completed,
        }
    }
}

/// The attention kinds (T1 grammar).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttentionKind {
    /// A captcha challenge blocks the turn.
    Captcha,
    /// A login wall blocks the turn.
    Login,
    /// The provider throttled the request (HTTP 429).
    RateLimit,
    /// A generic error surfaced (HTTP 4xx/5xx, adapter error).
    Error,
    /// The agent asks for an approval/confirmation.
    Approval,
}

/// The completion kinds (T1 grammar).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
    /// The response finished (turn end observed in the DOM/report).
    Response,
    /// An artifact (ZIP) was produced and detected.
    Artifact,
}

/// The kind an observation carries: attention kinds for `NeedsAttention`
/// evidence, completion kinds for `Completed` evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObservedKind {
    /// Attention kind (`captcha`/`login`/`rate_limit`/`error`/`approval`).
    Attention(AttentionKind),
    /// Completion kind (response/artifact).
    Completion(CompletionKind),
}

/// Where an observation originated. Each source carries its own TTL and a
/// trust class (confirmed vs recording-only), documented in
/// `docs/state-machine.md` §"Sources".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Content-script engine tick (adapter/extractor candidates).
    Dom,
    /// Request start/end bookkeeping from the background worker.
    Network,
    /// Window-title extraction.
    Title,
    /// Tab visibility (focus/hidden) transitions.
    Visibility,
    /// The extension's own report on the `sync_tabs` payload (daemon side).
    Reported,
    /// Artifact (ZIP) detection / turn-completion events.
    Artifact,
}

impl Source {
    /// The per-source TTL (T1: "per-source TTLs").
    #[must_use]
    pub fn ttl_ms(self) -> u64 {
        match self {
            Source::Dom => DOM_TTL_MS,
            Source::Network => NETWORK_TTL_MS,
            Source::Title => TITLE_TTL_MS,
            Source::Visibility => VISIBILITY_TTL_MS,
            Source::Reported => REPORTED_TTL_MS,
            Source::Artifact => ARTIFACT_TTL_MS,
        }
    }

    /// Confirmed sources may transition states (dom, reported, title).
    #[must_use]
    pub(crate) fn is_confirmed(self) -> bool {
        matches!(self, Source::Dom | Source::Reported | Source::Title)
    }

    /// The two sources allowed to clear `needs_attention` after the hold
    /// window (vectors pin: title never clears attention).
    #[must_use]
    pub(crate) fn clears_attention(self) -> bool {
        matches!(self, Source::Dom | Source::Reported)
    }

    /// The sources allowed to start a new turn out of `completed`.
    #[must_use]
    pub(crate) fn starts_new_turn(self) -> bool {
        matches!(self, Source::Dom | Source::Reported)
    }
}

/// The observed status on one observation — the v1 grammar on the event
/// surface; the machine enriches it into [`StatusV2`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObservedStatus {
    /// Idle evidence.
    Idle,
    /// Working evidence.
    Working,
    /// Needs-attention evidence (kind rides on the observation).
    NeedsAttention,
    /// Completion evidence (kind rides on the observation).
    Completed,
}

/// One evidence event fed to the machine.
#[derive(Debug, Clone)]
pub struct StatusObservation {
    /// Epoch-milliseconds of the observation (determinism: no wall clock).
    pub at_ms: u64,
    /// The originating source.
    pub source: Source,
    /// The observed status.
    pub status: ObservedStatus,
    /// The observation's kind, when the evidence carries one (`None`
    /// defaults: attention → [`AttentionKind::Error`], completion →
    /// [`CompletionKind::Artifact`]).
    pub kind: Option<ObservedKind>,
    /// Turn id carried by turn-aware evidence (M38 T3 / M40).
    pub turn_id: Option<String>,
    /// Visibility flag for `Visibility` observations (`false` = focused).
    pub hidden: Option<bool>,
}

/// Tunable knobs. T3 pins "the user focuses the tab for > N s
/// (configurable)"; everything else stays a spec constant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MachineConfig {
    /// Focus duration that clears a completed turn (T3's N).
    pub completed_focus_clear_ms: u64,
}

impl Default for MachineConfig {
    fn default() -> Self {
        Self {
            completed_focus_clear_ms: DEFAULT_COMPLETED_FOCUS_CLEAR_MS,
        }
    }
}

/// What one observation/tick did to the state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineOutcome {
    /// The state before the event.
    pub previous: StatusV2,
    /// The state after the event.
    pub current: StatusV2,
    /// Whether the state changed.
    pub changed: bool,
}
