//! M193 (`docs/milestones/M193.md`) — the usage-limit/rate-limit daemon
//! seam: the T2 reset notification fires once at the right time (A2)
//! through the real platform-notifier seam, and the T3 schedule
//! persistence round-trips through the settings ops.
//!
//! A1's platform × locale fixture table lives in
//! `braid-model/tests/rate_limit_vectors.rs`.

use braid_daemon::rate_limit::RATE_LIMIT_SETTINGS_KEY;
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use tokio::sync::broadcast;

/// 2026-12-13T10:30:00Z.
const T0: u64 = 1_797_157_800_000;

fn state() -> braid_daemon::state::DaemonState {
    let (push_tx, _) = broadcast::channel(8);
    let fake = FakePlatform::new();
    braid_daemon::state::DaemonState::new(BraidConfig::default(), push_tx, fake.handles())
}

/// **A2:** a reset notification fires once, at the reset time, through
/// the platform notifier — before the reset nothing fires, at the reset
/// exactly one fires, afterwards nothing (INV-14).
#[test]
fn a2_reset_notification_fires_once_at_the_right_time() {
    let mut st = state();
    let offset = st.platform.clock.utc_offset_seconds();
    // The banner rides the adapter-visible text the sync path scans (T1).
    st.rate_limit.observe_text(
        "claude",
        "You've hit your usage limit. Try again at 3:00 PM.",
        T0,
        offset,
    );
    // Before the reset: nothing.
    let ops = braid_daemon::rate_limit::observe_and_notify(&mut st, &[], T0 + 59_000);
    assert!(ops.is_empty(), "not yet due: no ops, no notification");
    // At the reset: exactly one notification + the T3 persistence op.
    let ops = braid_daemon::rate_limit::observe_and_notify(&mut st, &[], T0 + 5 * 3_600_000);
    assert_eq!(
        ops.len(),
        1,
        "one T3 SetSetting op accompanies the fired reset"
    );
    match &ops[0] {
        braid_store::WriteOp::SetSetting { key, value } => {
            assert_eq!(key, RATE_LIMIT_SETTINGS_KEY);
            assert!(value.contains("\"fired\":true"), "the fired mark persists");
        }
        other => panic!("unexpected op {other:?}"),
    }
    // Afterwards: nothing (exactly once, INV-14).
    let ops = braid_daemon::rate_limit::observe_and_notify(&mut st, &[], T0 + 6 * 3_600_000);
    assert!(ops.is_empty(), "the reset never re-fires");
}

/// **T3:** the schedule round-trips through the settings document — the
/// fired marks survive a restart so a reset never re-notifies.
#[test]
fn t3_schedule_persistence_round_trips_through_settings() {
    let guard = braid_daemon::rate_limit::RateLimitGuard::new();
    let _ = guard.observe_text(
        "chatgpt",
        "You've hit your usage limit. Try again at 11:31 AM.",
        T0,
        0,
    );
    // The banner lands at 10:30 (T0) and the reset fires AT 11:31 — one
    // minute later the limit is still active, so the due query must target
    // the reset instant itself. (The original query at T0+60 s predates the
    // reset and could never be due; the M32 full regression caught it.)
    assert_eq!(guard.due_resets(T0 + 61 * 60_000).len(), 1);
    let doc = guard.persist_doc();
    let restarted = braid_daemon::rate_limit::RateLimitGuard::new();
    restarted.restore(&doc);
    assert!(
        restarted.due_resets(T0 + 62 * 60_000).is_empty(),
        "past the reset instant the restored fired mark never re-fires (INV-14)"
    );
}

/// **T1:** the sync-path scan classifies a banner on a platform the
/// registry labels, and the badge counts (T2).
#[test]
fn t1_the_badge_counts_limited_platforms() {
    let st = state();
    let _ = st
        .rate_limit
        .observe_text("claude", "usage limit hit, try again at 11:31 AM", T0, 0);
    let _ = st.rate_limit.observe_text(
        "gemini",
        "Limit erreicht, versuche es erneut um 09:15 Uhr",
        T0,
        0,
    );
    assert_eq!(st.rate_limit.limited_count(), 2);
}
