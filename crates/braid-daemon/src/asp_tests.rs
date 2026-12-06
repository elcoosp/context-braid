//! Mechanical M1 A3 split: the `asp.rs` unit tests moved verbatim into a
//! sibling file so both stay under the 600-line source budget
//! (`braid-model/tests/source_file_budget.rs`). Included back through
//! `#[cfg(test)] #[path = "asp_tests.rs"] mod tests;` in `asp.rs`, so the
//! tests keep `super::*` access to the private registry internals.

use super::{
    ASP_MAX_REPORTERS, ASP_MAX_SESSIONS, ASP_RATE_BURST, ASP_RATE_REFILL_PER_SEC,
    ASP_SESSION_TTL_MS, AspRegistry, AspRejection, asp_repo_match, asp_state_label,
    asp_state_to_status, stable_tab_id, validate_report,
};
use braid_model::domain::AgentStatus;
use braid_proto::v2::{AspProgress, AspReportParams, AspState};

/// `docs/asp.md` §6 constants, mirrored by the M54 conformance kit.
#[test]
fn spec_limits_match_the_documented_values() {
    assert_eq!(ASP_SESSION_TTL_MS, 60_000);
    assert_eq!(ASP_RATE_BURST, 30);
    assert_eq!(ASP_RATE_REFILL_PER_SEC, 10);
    assert_eq!(ASP_MAX_SESSIONS, 256);
    assert_eq!(ASP_MAX_REPORTERS, 64);
}

fn report(state: AspState) -> AspReportParams {
    AspReportParams {
        state,
        agent: "claude-code".to_string(),
        session_id: "s1".to_string(),
        repo: None,
        cwd: None,
        title: Some("task".to_string()),
        progress: None,
        url: None,
    }
}

/// M54 T1 — the four ASP states map onto the cockpit grammar.
#[test]
fn states_map_onto_the_cockpit_grammar() {
    assert_eq!(asp_state_to_status(AspState::Working), AgentStatus::Working);
    assert_eq!(
        asp_state_to_status(AspState::NeedsAttention),
        AgentStatus::NeedsAttention
    );
    assert_eq!(
        asp_state_to_status(AspState::Completed),
        AgentStatus::Completed
    );
    assert_eq!(asp_state_to_status(AspState::Idle), AgentStatus::Idle);
}

#[test]
fn stable_tab_id_is_deterministic_positive_and_distinct() {
    let first = stable_tab_id("session-a");
    assert_eq!(first, stable_tab_id("session-a"), "same id per session");
    assert!(first > 0, "dashboard tab ids stay positive");
    assert_ne!(first, stable_tab_id("session-b"), "sessions get own tabs");
    assert_ne!(
        stable_tab_id(""),
        0,
        "even the degenerate id avoids the editor placeholder 0"
    );
    assert_eq!(asp_state_label(AspState::Working), "working");
}

#[test]
fn bounds_are_enforced_before_side_effects() {
    assert!(validate_report(&report(AspState::Working)).is_ok());

    let mut oversized = report(AspState::Working);
    oversized.title = Some("x".repeat(201));
    let Err(rejection) = validate_report(&oversized) else {
        unreachable!("the oversized title must be rejected");
    };
    assert_eq!(
        rejection,
        AspRejection {
            code: 3004,
            message: "asp.report: title exceeds the 200-character limit".to_string(),
        }
    );

    let mut empty = report(AspState::Working);
    empty.session_id = String::new();
    assert!(
        validate_report(&empty).is_err(),
        "empty session id rejected"
    );

    let mut control = report(AspState::Working);
    control.title = Some("two\nlines".to_string());
    assert!(
        validate_report(&control).is_err(),
        "control characters are rejected (INV-10)"
    );

    let mut inverted = report(AspState::Working);
    inverted.progress = Some(AspProgress {
        done: 9,
        total: 3,
        label: None,
    });
    assert!(
        validate_report(&inverted).is_err(),
        "done > total is rejected"
    );
}

/// M54 T3/A2 — the per-uid budget: burst accepted, runaway refused with
/// `E4005`, refill over time, reporters isolated from each other, stale
/// buckets evicted (INV-13).
#[test]
fn rate_budget_bursts_refills_isolates_and_stays_bounded() {
    let mut registry = AspRegistry::new();
    for index in 0..ASP_RATE_BURST {
        assert!(
            registry
                .apply_report(
                    &report(AspState::Working),
                    None,
                    None,
                    Some(7),
                    u64::from(index)
                )
                .is_ok(),
            "report {index} within the burst budget"
        );
    }
    let rejected = registry.apply_report(
        &report(AspState::Working),
        None,
        None,
        Some(7),
        u64::from(ASP_RATE_BURST),
    );
    let Err(rejection) = rejected else {
        unreachable!("the over-budget report must be refused");
    };
    assert_eq!(
        rejection.code, 4005,
        "the first over-budget report is refused with E4005"
    );

    // Another reporter is unaffected (per-uid budgets).
    assert!(
        registry
            .apply_report(
                &report(AspState::Idle),
                None,
                None,
                Some(8),
                u64::from(ASP_RATE_BURST)
            )
            .is_ok()
    );

    // The budget refills at the steady-state rate (10/s → 1 s covers 10).
    let mut registry = AspRegistry::new();
    for index in 0..ASP_RATE_BURST {
        // Fire-and-forget fill: the refill assertion below needs the drained budget.
        let _ = registry.apply_report(
            &report(AspState::Working),
            None,
            None,
            Some(7),
            u64::from(index),
        );
    }
    assert!(
        registry
            .apply_report(
                &report(AspState::Working),
                None,
                None,
                Some(7),
                u64::from(ASP_RATE_BURST)
            )
            .is_err()
    );
    assert!(
        registry
            .apply_report(
                &report(AspState::Working),
                None,
                None,
                Some(7),
                u64::from(ASP_RATE_BURST) + 1_000
            )
            .is_ok(),
        "1 s of refill grants 10 fresh reports"
    );

    // Stale buckets are evicted over the cap (INV-13).
    let mut registry = AspRegistry::new();
    for uid in 0..ASP_MAX_REPORTERS {
        assert!(
            registry
                .apply_report(
                    &report(AspState::Working),
                    None,
                    None,
                    Some(u32::try_from(uid).unwrap_or(u32::MAX)),
                    0
                )
                .is_ok()
        );
    }
    assert!(
        registry
            .apply_report(&report(AspState::Working), None, None, Some(9_999), 0)
            .is_ok(),
        "the stalest bucket yields room for a new reporter"
    );
}

/// M54 T3 — sessions expire by TTL when heartbeats stop.
#[test]
fn sessions_expire_by_ttl_and_stay_bounded() {
    let mut registry = AspRegistry::new();
    assert!(
        registry
            .apply_report(&report(AspState::Working), None, None, Some(1), 0)
            .is_ok()
    );
    assert_eq!(registry.session_count(), 1);
    let expired = registry.sweep(ASP_SESSION_TTL_MS + 1);
    assert_eq!(
        expired,
        vec![("claude-code".to_string(), "s1".to_string())],
        "the silent session is swept"
    );
    assert_eq!(
        registry.session_count(),
        0,
        "the store is empty after the sweep"
    );
}

#[test]
fn session_cap_evicts_the_least_recently_seen() {
    let mut registry = AspRegistry::new();
    for index in 0..ASP_MAX_SESSIONS {
        let mut params = report(AspState::Working);
        params.session_id = format!("s{index}");
        // One report per 100 ms — exactly the steady-state refill rate,
        // so the burst budget never runs dry during the fill.
        let now = u64::try_from(index).unwrap_or(0) * 100;
        assert!(
            registry
                .apply_report(&params, None, None, Some(1), now)
                .is_ok()
        );
    }
    // One more at a later time: the oldest (t=0) is evicted, the fresh
    // one is tracked.
    let mut params = report(AspState::Working);
    params.session_id = "fresh".to_string();
    let now = u64::try_from(ASP_MAX_SESSIONS).unwrap_or(0) * 100;
    assert!(
        registry
            .apply_report(&params, None, None, Some(1), now)
            .is_ok()
    );
    assert_eq!(registry.session_count(), ASP_MAX_SESSIONS);
}

/// M54 A1 wiring — an accepted report synthesizes the cockpit tab with
/// the mapped status, stable tab id and the reporter's title.
#[test]
fn accepted_report_synthesizes_the_cockpit_tab() {
    let mut registry = AspRegistry::new();
    let mut params = report(AspState::NeedsAttention);
    params.progress = Some(AspProgress {
        done: 2,
        total: 5,
        label: Some("reviewing patch".to_string()),
    });
    let Ok(applied) = registry.apply_report(
        &params,
        Some(std::path::Path::new("/repos/alpharepo")),
        None,
        Some(1),
        100,
    ) else {
        unreachable!("the in-bounds report must be accepted");
    };
    assert!(applied.result.accepted);
    assert_eq!(applied.result.expires_in_ms, ASP_SESSION_TTL_MS);
    assert_eq!(applied.tab.browser, "claude-code");
    assert_eq!(applied.tab.window_id, 0);
    assert_eq!(applied.tab.tab_id, stable_tab_id("s1"));
    assert_eq!(applied.tab.title, "task");
    assert_eq!(applied.tab.status, AgentStatus::NeedsAttention);
    assert_eq!(applied.tab.context_snippet, "reviewing patch");
    assert_eq!(applied.tab.url, "file:///repos/alpharepo");
    assert_eq!(
        applied.repo_name,
        Some("alpharepo".to_string()),
        "the binding targets the resolved repo"
    );
    let binding = asp_repo_match("claude-code", "s1", "alpharepo");
    assert_eq!(
        binding,
        (
            "claude-code".to_string(),
            0,
            stable_tab_id("s1"),
            "alpharepo".to_string()
        )
    );
    assert_eq!(
        applied.expired.len(),
        0,
        "no session expired on the first report"
    );
}
