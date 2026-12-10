//! M135 scheduler tests — smarter Drop Inbox polling
//! (`docs/milestones/M135.md` T2).
//!
//! Plan lines pinned (quoted so reviewers can verify plan-fidelity):
//!
//! > **T2.** Smarter polling: only after turn completion of tabs bound to
//! > that drop, with exponential windows and conditional requests; no
//! > polling when unconfigured.
//!
//! > **A2.** API calls for an unconfigured user: zero; for a configured
//! > user: ≤ 3 per completed turn.
//!
//! The audited behaviour being replaced (AGENTS.md §4.6, pre-M135): two
//! unconditional passes 0 s and 12 s after every turn completion. The
//! windows keep the audited 12 s base and 0 s first poll (so a fast agent
//! upload still lands instantly) and add exactly one further exponential
//! re-check — three polls per turn, then the gate closes until the next
//! turn event.

use braid_daemon::drop_scheduler::{PollWindows, gate_for, should_poll};
use std::time::Duration;

/// T2/A2 — the turn windows are `[0, 12s, 48s]`: exponential (each window
/// is the previous times the factor), capped at three polls per turn.
#[test]
fn turn_windows_are_exponential_and_capped_at_three() {
    let windows = PollWindows::default();
    let offsets = windows.turn_poll_offsets();
    assert_eq!(
        offsets,
        vec![
            Duration::from_secs(0),
            Duration::from_secs(12),
            Duration::from_secs(48),
        ],
        "A2: the turn schedule is 0s, 12s, 48s — at most 3 polls"
    );
    for pair in offsets.windows(2) {
        let base = pair[0].as_secs().max(1);
        assert!(
            pair[1].as_secs() >= base * windows.factor,
            "T2: the windows grow exponentially"
        );
    }
}

/// T2 — an unconfigured drop never schedules a poll (A2: zero calls), and
/// the gate exists per configured transport.
#[test]
fn unconfigured_drops_never_poll() {
    assert!(
        !should_poll(None),
        "A2: no configuration → no polling at all"
    );
    assert!(
        should_poll(Some(&gate_for(1))),
        "one configured transport polls"
    );
    assert!(
        !should_poll(Some(&gate_for(0))),
        "zero transports → no polling"
    );
}

/// T2 — the windows ride the audited constants: the 12 s second pass from
/// AGENTS.md §4.6 is the base, the factor gives the exponential re-check.
#[test]
fn windows_expose_the_audited_constants() {
    let windows = PollWindows::default();
    assert_eq!(
        windows.base,
        Duration::from_secs(12),
        "the audited 12 s pass stays the first re-check"
    );
    assert_eq!(windows.factor, 4, "the exponential factor is 4 (12s → 48s)");
    assert_eq!(
        windows.max_polls_per_turn, 3,
        "A2: at most 3 polls per completed turn"
    );
}
