//! The Drop Inbox poll scheduler (M135 T2, `docs/milestones/M135.md`):
//! smarter polling that replaces the audited two-pass ritual (0 s and 12 s
//! after *every* turn completion regardless of configuration).
//!
//! The plan pins the contract this module implements:
//!
//! > **T2.** Smarter polling: only after turn completion of tabs bound to
//! > that drop, with exponential windows and conditional requests; no
//! > polling when unconfigured.
//! > **A2.** API calls for an unconfigured user: zero; for a configured
//! > user: ≤ 3 per completed turn.
//!
//! The windows keep the audited shape where it matters — the first poll is
//! immediate (a fast agent upload still lands instantly) and the second
//! keeps the audited 12 s spacing (AGENTS.md §4.6) — and add exactly one
//! further exponential re-check. Three polls per turn, then the gate
//! closes until the next turn event; conditional requests (the transport
//! state carried between polls, `drop_transport::TransportPollState`)
//! make unchanged turns cheap.

use std::time::Duration;

/// The per-turn poll windows (T2). Defaults ride the audited constants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollWindows {
    /// The first re-check after the immediate poll (the audited 12 s pass).
    pub base: Duration,
    /// The exponential factor between consecutive windows.
    pub factor: u64,
    /// A2: the hard cap on polls per completed turn.
    pub max_polls_per_turn: usize,
}

impl Default for PollWindows {
    fn default() -> Self {
        Self {
            base: Duration::from_secs(12),
            factor: 4,
            max_polls_per_turn: 3,
        }
    }
}

impl PollWindows {
    /// The poll offsets from the turn-completion instant: `[0s, 12s, 48s]`
    /// with the defaults — immediate (fast uploads land), then two
    /// exponential re-checks, capped at [`Self::max_polls_per_turn`].
    #[must_use]
    pub fn turn_poll_offsets(&self) -> Vec<Duration> {
        let mut offsets = Vec::with_capacity(self.max_polls_per_turn);
        let mut window = Duration::from_secs(0);
        for index in 0..self.max_polls_per_turn {
            if index > 1 {
                window = window.saturating_mul(u32::try_from(self.factor).unwrap_or(u32::MAX));
            } else if index == 1 {
                window = self.base;
            }
            offsets.push(window);
        }
        offsets
    }
}

/// The per-configuration poll gate (T2 "no polling when unconfigured"):
/// the daemon builds one from the configured transport count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DropGate {
    /// How many transports the drop configuration resolved to.
    pub transports: usize,
}

/// Builds the gate for a resolved transport count.
#[must_use]
pub fn gate_for(transports: usize) -> DropGate {
    DropGate { transports }
}

/// T2: a turn may poll only when at least one transport is configured —
/// `None` (no `drop.json`) and a zero-transport document both gate closed,
/// which is what keeps the unconfigured call count at exactly zero (A2).
#[must_use]
pub fn should_poll(gate: Option<&DropGate>) -> bool {
    gate.is_some_and(|gate| gate.transports > 0)
}

#[cfg(test)]
mod tests {
    use super::{PollWindows, gate_for, should_poll};
    use std::time::Duration;

    /// T2/A2 — the defaults match the pinned schedule (the integration
    /// suite asserts the same table; this pins the constants).
    #[test]
    fn defaults_match_the_pinned_schedule() {
        let windows = PollWindows::default();
        assert_eq!(windows.base, Duration::from_secs(12));
        assert_eq!(windows.factor, 4);
        assert_eq!(windows.max_polls_per_turn, 3);
        assert_eq!(
            windows.turn_poll_offsets(),
            vec![
                Duration::from_secs(0),
                Duration::from_secs(12),
                Duration::from_secs(48),
            ]
        );
    }

    /// T2 — the gate stays closed without a configuration.
    #[test]
    fn gate_requires_a_configured_transport() {
        assert!(!should_poll(None));
        assert!(!should_poll(Some(&gate_for(0))));
        assert!(should_poll(Some(&gate_for(1))));
    }
}
