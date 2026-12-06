//! The agent-status state machine v2 (M38, `docs/milestones/M38.md`): one
//! specified transition function that merges DOM, network, title,
//! visibility, reported and artifact evidence into a stable per-tab status
//! with explicit `unknown`, precedence, per-source TTLs and hysteresis.
//!
//! The plan pins (quoted from `docs/milestones/M38.md`):
//! - **T2** this Rust implementation is the *daemon revalidation* half; the
//!   TypeScript twin lives in `packages/extension/src/core/status_machine.ts`.
//!   Both replay the shared vector file
//!   `packages/testkit/src/vectors/agent-status-v2.json` (A1: ≥ 80 vectors
//!   pass in both).
//! - **A2** "Network completion can never downgrade `completed` or
//!   `needs_attention`" — encoded as the rule that network-sourced evidence
//!   is *recorded but never applied* onto those states, and network idle
//!   never leaves `working` on its own (the pre-M38 bug: the request-end
//!   handler overwrote any status with idle).
//! - **T3** `completed` is a first-class state carrying `turn_id`; it ends
//!   when a new turn starts (confirmed working evidence) or the user keeps
//!   the tab focused for `MachineConfig::completed_focus_clear_ms`.
//! - **A3** hysteresis: a state younger than [`MIN_STABLE_MS`] cannot be
//!   left toward lower-precedence evidence, so report bursts cannot flap.
//!
//! The machine is pure: no clock and no I/O — timestamps ride on the
//! observations, so `FakePlatform`-style determinism (M24) holds and both
//! implementations replay identical vectors. The full prose spec lives in
//! `docs/state-machine.md`.

mod types;

pub use types::{
    ARTIFACT_TTL_MS, ATTENTION_TTL_MS, AttentionKind, COMPLETED_TTL_MS, CompletionKind,
    DEFAULT_COMPLETED_FOCUS_CLEAR_MS, DOM_TTL_MS, MIN_STABLE_MS, MachineConfig, MachineOutcome,
    NETWORK_TTL_MS, ObservedKind, ObservedStatus, REPORTED_TTL_MS, Source, StatusObservation,
    StatusV2, TITLE_TTL_MS, VISIBILITY_TTL_MS,
};

/// Per-source last-evidence timestamps (indexed by [`Source`]).
type Evidence = [Option<u64>; SOURCE_COUNT];

const SOURCE_COUNT: usize = 6;
const WORKING_SOURCES: usize = 3;

fn slot(source: Source) -> usize {
    match source {
        Source::Dom => 0,
        Source::Network => 1,
        Source::Title => 2,
        Source::Visibility => 3,
        Source::Reported => 4,
        Source::Artifact => 5,
    }
}

fn working_slot(source: Source) -> usize {
    match source {
        Source::Network => 1,
        Source::Reported => 2,
        Source::Dom | Source::Title | Source::Visibility | Source::Artifact => 0,
    }
}

/// The per-tab machine (M38 T2). Pure state, no clock: every method takes
/// the observation's/tick's timestamp. The daemon keeps one inside each
/// bounded session (M13 cache), so eviction bounds memory (INV-13).
#[derive(Debug, Clone)]
pub struct StatusMachineV2 {
    config: MachineConfig,
    state: StatusV2,
    state_since_ms: u64,
    evidence: Evidence,
    attention_evidence_ms: Option<u64>,
    attention_since_ms: u64,
    completed_evidence_ms: Option<u64>,
    working_evidence: [Option<u64>; WORKING_SOURCES],
    working_episode_confirmed: bool,
    last_idle_confirmed: Option<u64>,
    focus_since_ms: Option<u64>,
    turn_id: Option<String>,
}

impl Default for StatusMachineV2 {
    fn default() -> Self {
        Self::new()
    }
}

impl StatusMachineV2 {
    /// A machine with the spec-default configuration.
    #[must_use]
    pub fn new() -> Self {
        Self::with_config(MachineConfig::default())
    }

    /// A machine with a custom configuration (T3's configurable N).
    #[must_use]
    pub fn with_config(config: MachineConfig) -> Self {
        Self {
            config,
            state: StatusV2::Unknown,
            state_since_ms: 0,
            evidence: [None; SOURCE_COUNT],
            attention_evidence_ms: None,
            attention_since_ms: 0,
            completed_evidence_ms: None,
            working_evidence: [None; WORKING_SOURCES],
            working_episode_confirmed: false,
            last_idle_confirmed: None,
            focus_since_ms: None,
            turn_id: None,
        }
    }

    /// The current state.
    #[must_use]
    pub fn status(&self) -> &StatusV2 {
        &self.state
    }

    /// The turn id the machine last saw on a completion (T3).
    #[must_use]
    pub fn turn_id(&self) -> Option<&str> {
        self.turn_id.as_deref()
    }

    /// Feeds one observation; returns the outcome (A2/A3 rules inside).
    pub fn observe(&mut self, observation: &StatusObservation) -> MachineOutcome {
        let now = observation.at_ms;
        let source = observation.source;
        self.evidence[slot(source)] = Some(now);
        if source == Source::Visibility {
            if observation.hidden == Some(false) {
                self.focus_since_ms = Some(self.focus_since_ms.unwrap_or(now));
            } else {
                self.focus_since_ms = None;
            }
        }
        // Decay first: stale evidence frees the state before the new
        // evidence applies (vector `attention-then-decay`).
        self.decay(now);
        let previous = self.state.clone();
        self.apply(observation);
        self.focus_clear(now);
        let current = self.state.clone();
        MachineOutcome {
            changed: previous != current,
            previous,
            current,
        }
    }

    /// Advances time without an observation: resolves decay and the focus
    /// window (used by the flush path and by vector replay).
    pub fn tick(&mut self, now_ms: u64) -> MachineOutcome {
        let previous = self.state.clone();
        self.decay(now_ms);
        self.focus_clear(now_ms);
        let current = self.state.clone();
        MachineOutcome {
            changed: previous != current,
            previous,
            current,
        }
    }

    /// The T3 focus rule: a completed turn clears once the user keeps the
    /// tab focused for `completed_focus_clear_ms`.
    fn focus_clear(&mut self, now: u64) {
        if let StatusV2::Completed { .. } = self.state
            && let Some(since) = self.focus_since_ms
            && now.saturating_sub(since) >= self.config.completed_focus_clear_ms
        {
            self.enter(StatusV2::Idle, now);
        }
    }

    /// TTL decay (T1 per-source TTLs) + the network-only working fallback.
    fn decay(&mut self, now: u64) {
        match self.state.clone() {
            StatusV2::Unknown => {}
            StatusV2::NeedsAttention(_) => {
                let stale = self
                    .attention_evidence_ms
                    .is_none_or(|at| now.saturating_sub(at) >= ATTENTION_TTL_MS);
                if stale {
                    self.enter(StatusV2::Unknown, now);
                }
            }
            StatusV2::Completed { .. } => {
                let stale = self
                    .completed_evidence_ms
                    .is_none_or(|at| now.saturating_sub(at) >= COMPLETED_TTL_MS);
                if stale {
                    self.enter(StatusV2::Unknown, now);
                }
            }
            StatusV2::Working => {
                let dom = self.working_evidence[working_slot(Source::Dom)];
                let net = self.working_evidence[working_slot(Source::Network)];
                let rep = self.working_evidence[working_slot(Source::Reported)];
                let confirmed_fresh = dom.is_some_and(|at| now.saturating_sub(at) < DOM_TTL_MS)
                    || rep.is_some_and(|at| now.saturating_sub(at) < REPORTED_TTL_MS);
                let network_fresh = net.is_some_and(|at| now.saturating_sub(at) < NETWORK_TTL_MS);
                if !confirmed_fresh && !network_fresh {
                    // The working window ended. A confirmed episode decays to
                    // explicit unknown; a network-only window falls back to
                    // the last confirmed idle (the pre-turn state).
                    if self.working_episode_confirmed || self.last_idle_confirmed.is_none() {
                        self.enter(StatusV2::Unknown, now);
                    } else {
                        self.enter(StatusV2::Idle, now);
                    }
                }
            }
            StatusV2::Idle => {
                // Idle decays to explicit unknown once no source has fresh
                // evidence within the reported window (matches the daemon's
                // 180 s session TTL).
                let stale = self
                    .evidence
                    .iter()
                    .all(|at| at.is_none_or(|at| now.saturating_sub(at) >= REPORTED_TTL_MS));
                if stale {
                    self.enter(StatusV2::Unknown, now);
                }
            }
        }
    }

    /// Applies one observation's evidence to the state (the transition
    /// rules; A2 and the hold window live here).
    fn apply(&mut self, observation: &StatusObservation) {
        let now = observation.at_ms;
        let source = observation.source;
        match observation.status {
            ObservedStatus::NeedsAttention => {
                let kind = match observation.kind {
                    Some(ObservedKind::Attention(kind)) => kind,
                    Some(ObservedKind::Completion(_)) | None => AttentionKind::Error,
                };
                self.attention_evidence_ms = Some(now);
                let same_kind =
                    matches!(self.state.clone(), StatusV2::NeedsAttention(old) if old == kind);
                if !same_kind {
                    self.enter(StatusV2::NeedsAttention(kind), now);
                    self.attention_since_ms = now;
                }
            }
            ObservedStatus::Working => {
                if source == Source::Dom || source == Source::Reported || source == Source::Network
                {
                    self.working_evidence[working_slot(source)] = Some(now);
                }
                match self.state.clone() {
                    StatusV2::NeedsAttention(_) => {
                        // A2 + vectors: only dom/reported clear attention,
                        // and only after the hold window.
                        if source.clears_attention()
                            && now.saturating_sub(self.attention_since_ms) >= MIN_STABLE_MS
                        {
                            self.working_episode_confirmed = true;
                            self.enter(StatusV2::Working, now);
                        }
                    }
                    StatusV2::Completed { .. } => {
                        // A2 + T3: a new turn starts only on confirmed
                        // evidence; network working is recorded, never
                        // applied onto a finished turn.
                        if source.starts_new_turn() {
                            self.working_episode_confirmed = true;
                            self.turn_id = None;
                            self.enter(StatusV2::Working, now);
                        }
                    }
                    StatusV2::Working => {
                        if source.is_confirmed() {
                            self.working_episode_confirmed = true;
                        }
                    }
                    StatusV2::Idle | StatusV2::Unknown => {
                        if source.is_confirmed() {
                            self.working_episode_confirmed = true;
                        }
                        self.enter(StatusV2::Working, now);
                    }
                }
            }
            ObservedStatus::Idle => match self.state.clone() {
                StatusV2::NeedsAttention(_) => {
                    if source.clears_attention()
                        && now.saturating_sub(self.attention_since_ms) >= MIN_STABLE_MS
                    {
                        self.enter(StatusV2::Idle, now);
                        self.last_idle_confirmed = Some(now);
                    }
                }
                StatusV2::Completed { .. } => {
                    // Completed is sticky: idle evidence (any source) is
                    // recorded but never clears a finished turn (A2 family).
                }
                StatusV2::Working => {
                    // The M38 bug pin: network idle never leaves working on
                    // its own; confirmed idle applies after the hold window.
                    if source.is_confirmed()
                        && now.saturating_sub(self.state_since_ms) >= MIN_STABLE_MS
                    {
                        self.enter(StatusV2::Idle, now);
                        self.last_idle_confirmed = Some(now);
                        self.working_evidence = [None; WORKING_SOURCES];
                        self.working_episode_confirmed = false;
                    }
                }
                StatusV2::Idle | StatusV2::Unknown => {
                    if source.is_confirmed() {
                        self.enter(StatusV2::Idle, now);
                        self.last_idle_confirmed = Some(now);
                    }
                }
            },
            ObservedStatus::Completed => {
                let kind = match observation.kind {
                    Some(ObservedKind::Completion(kind)) => kind,
                    Some(ObservedKind::Attention(_)) | None => CompletionKind::Artifact,
                };
                if matches!(self.state, StatusV2::NeedsAttention(_)) {
                    // Vectors: completion evidence never displaces
                    // needs_attention.
                } else {
                    self.completed_evidence_ms = Some(now);
                    self.turn_id = observation.turn_id.clone().or(self.turn_id.take());
                    self.enter(
                        StatusV2::Completed {
                            kind,
                            turn_id: self.turn_id.clone(),
                        },
                        now,
                    );
                }
            }
        }
    }

    /// Enters a state, refreshing the transition bookkeeping. Same-state
    /// calls are no-ops (the hold window stays anchored at the first
    /// entry).
    fn enter(&mut self, state: StatusV2, now: u64) {
        if self.state == state {
            return;
        }
        self.state = state;
        self.state_since_ms = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The v1 projection keeps the wire contract stable (M5/M7).
    #[test]
    fn unknown_maps_to_idle_on_the_v1_wire() {
        let mut machine = StatusMachineV2::new();
        assert_eq!(machine.status(), &StatusV2::Unknown);
        assert_eq!(machine.status().to_v1(), crate::domain::AgentStatus::Idle);
        machine.observe(&StatusObservation {
            at_ms: 0,
            source: Source::Artifact,
            status: ObservedStatus::Completed,
            kind: None,
            turn_id: Some("t1".into()),
            hidden: None,
        });
        assert_eq!(
            machine.status().to_v1(),
            crate::domain::AgentStatus::Completed
        );
        assert_eq!(machine.turn_id(), Some("t1"));
    }

    /// T3: the focus window is configurable per machine.
    #[test]
    fn focus_window_is_configurable() {
        let mut machine = StatusMachineV2::with_config(MachineConfig {
            completed_focus_clear_ms: 500,
        });
        machine.observe(&StatusObservation {
            at_ms: 0,
            source: Source::Artifact,
            status: ObservedStatus::Completed,
            kind: None,
            turn_id: None,
            hidden: None,
        });
        machine.observe(&StatusObservation {
            at_ms: 100,
            source: Source::Visibility,
            status: ObservedStatus::Idle,
            kind: None,
            turn_id: None,
            hidden: Some(false),
        });
        machine.tick(600);
        assert_eq!(machine.status(), &StatusV2::Idle);
    }
}
