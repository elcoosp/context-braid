//! Mechanical M1 A3 split from `sync.rs` (the source-file budget, `docs/milestones/M1.md` A3); public paths are unchanged — `sync.rs` re-exports these items.

use crate::session::TAB_TTL_MS;
use crate::state::DaemonState;
use std::collections::HashSet;

/// Detects a browser restart boundary (M13 A3, M46 A3): the reporting
/// `(browser, profile)` identity had live sessions within the TTL window but
/// the burst shares none of its tab ids — every pre-restart tab was
/// replaced, which only a restart (or a full window close) produces. Sibling
/// profiles never participate in each other's heuristic (M46 T2).
pub(crate) fn restart_boundary(
    st: &DaemonState,
    browser: &str,
    profile: &str,
    burst: &HashSet<(i64, i64)>,
    now: u64,
) -> bool {
    if !st
        .sessions
        .browser_profile_has_live_sessions(browser, profile, now, TAB_TTL_MS)
    {
        return false;
    }
    let live = st
        .sessions
        .browser_profile_live_tab_ids(browser, profile, now, TAB_TTL_MS);
    live.is_disjoint(burst)
}
