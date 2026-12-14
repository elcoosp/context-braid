//! Mechanical M1 A3 split: the `asp.rs` unit tests moved verbatim into a
//! sibling file so both stay under the 600-line source budget
//! (`braid-model/tests/source_file_budget.rs`). Included back through
//! `#[cfg(test)] #[path = "asp_tests.rs"] mod tests;` in `asp.rs`, so the
//! tests keep `super::*` access to the private registry internals.

use super::{
    ASP_MAX_REPORTERS, ASP_MAX_SESSIONS, ASP_RATE_BURST, ASP_RATE_REFILL_PER_SEC,
    ASP_SESSION_TTL_MS, AspRegistry, AspRejection, CODE_PARAMS_INVALID, asp_repo_match,
    asp_state_label, asp_state_to_status, stable_tab_id, validate_report,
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
        branch: None,
        focused: None,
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

/// **M58 A1** (`docs/milestones/M58.md` — "With the companion extension, VS
/// Code and Cursor workspaces map to repos without reading `storage.json`"):
/// the companion reports the workspace folder through the location hints and
/// the branch/focus fields ride the same report; the registry binds the
/// session to the workspace's repository and synthesizes the cockpit tab
/// with the published branch and focus state — no `storage.json` involved.
#[test]
fn m58_a1_companion_workspace_maps_to_repo_without_storage_json() {
    let params = AspReportParams {
        agent: "vscode".to_string(),
        session_id: "workspace-1".to_string(),
        state: AspState::Working,
        // The companion publishes the workspace folder; the protocol layer
        // resolves it through the git root (the M53 resolver seam).
        repo: Some("/repos/alpharepo".to_string()),
        cwd: None,
        title: Some("Cursor Agent — alpharepo".to_string()),
        progress: None,
        url: None,
        branch: Some("feature/companion".to_string()),
        focused: Some(true),
    };
    let mut registry = AspRegistry::new();
    let applied = registry
        .apply_report(
            &params,
            Some(std::path::Path::new("/repos/alpharepo")),
            None,
            Some(7),
            1_000,
        )
        .expect("the companion report is in bounds");
    assert_eq!(
        applied.repo_name,
        Some("alpharepo".to_string()),
        "the workspace folder binds to the repo (A1)"
    );
    assert_eq!(
        applied.tab.branch.as_deref(),
        Some("feature/companion"),
        "the published branch rides the cockpit tab"
    );
    assert!(
        applied.tab.is_focused,
        "the published focus state rides the cockpit tab"
    );
    assert_eq!(applied.tab.status, AgentStatus::Working);
}

/// **M58 A2** (`docs/milestones/M58.md` — "Agent-working indicators from at
/// least one editor-embedded agent reach the cockpit"): the companion's
/// agent-state transitions map onto the cockpit grammar; a report that omits
/// the branch/focus fields keeps the sticky hints of the session (the
/// intermittent-reporter contract carried over from M54).
#[test]
fn m58_a2_agent_working_indicators_reach_the_cockpit() {
    let mut registry = AspRegistry::new();
    let working = AspReportParams {
        agent: "vscode".to_string(),
        session_id: "workspace-2".to_string(),
        state: AspState::Working,
        repo: Some("/repos/alpharepo".to_string()),
        cwd: None,
        title: None,
        progress: None,
        url: None,
        branch: Some("main".to_string()),
        focused: Some(true),
    };
    let applied = registry
        .apply_report(
            &working,
            Some(std::path::Path::new("/repos/alpharepo")),
            None,
            Some(7),
            1_000,
        )
        .expect("in bounds");
    assert_eq!(
        applied.tab.status,
        AgentStatus::Working,
        "A2: working shows"
    );

    // The next report drops the hints: the sticky branch survives and the
    // focus falls back to unfocused when the flag is absent.
    let heartbeat = AspReportParams {
        agent: "vscode".to_string(),
        session_id: "workspace-2".to_string(),
        state: AspState::Idle,
        repo: None,
        cwd: None,
        title: None,
        progress: None,
        url: None,
        branch: None,
        focused: None,
    };
    let applied = registry
        .apply_report(&heartbeat, None, None, Some(7), 2_000)
        .expect("in bounds");
    assert_eq!(applied.tab.status, AgentStatus::Idle);
    assert_eq!(
        applied.tab.branch.as_deref(),
        Some("main"),
        "the branch hint is sticky like the location hints"
    );
    assert!(
        !applied.tab.is_focused,
        "an absent focus flag is not a guess (INV-15)"
    );
}

/// **M58 T2** bounds (`docs/asp.md` §6, INV-10): the branch is length-capped
/// and control-character free like every other string field.
#[test]
fn m58_branch_bounds_are_enforced() {
    let mut registry = AspRegistry::new();
    let long_branch = "x".repeat(201);
    let params = AspReportParams {
        agent: "vscode".to_string(),
        session_id: "workspace-3".to_string(),
        state: AspState::Working,
        repo: None,
        cwd: None,
        title: None,
        progress: None,
        url: None,
        branch: Some(long_branch),
        focused: None,
    };
    let rejection = registry
        .apply_report(&params, None, None, Some(7), 1_000)
        .expect_err("an over-limit branch is refused");
    assert_eq!(rejection.code, CODE_PARAMS_INVALID);
    assert!(rejection.message.contains("branch"), "{rejection:?}");

    let mut registry = AspRegistry::new();
    let control = AspReportParams {
        agent: "vscode".to_string(),
        session_id: "workspace-3".to_string(),
        state: AspState::Working,
        repo: None,
        cwd: None,
        title: None,
        progress: None,
        url: None,
        branch: Some("feature\nbranch".to_string()),
        focused: None,
    };
    let rejection = registry
        .apply_report(&control, None, None, Some(7), 1_000)
        .expect_err("a control-character branch is refused");
    assert_eq!(rejection.code, CODE_PARAMS_INVALID);
}

/// **M153** (`docs/milestones/M153.md` — "Watch worktrees of CLI sessions;
/// snapshot changes at turn boundaries as artifacts"): the CLI turn
/// boundary is the state transition — a session **leaving `Working`**
/// closes one turn. A session's first report, repeated working reports
/// and repeated non-working reports are not boundaries (INV-14: one
/// boundary per turn), and the resolved repository path rides the applied
/// report so the capture seam can diff the right working tree.
#[test]
fn working_leaves_mark_the_cli_turn_boundary() {
    let repo = std::path::Path::new("/repos/alpharepo");
    let mut registry = AspRegistry::new();

    // First sighting: anchoring, never a boundary.
    let applied = registry
        .apply_report(&report(AspState::Working), Some(repo), None, Some(1), 100)
        .expect("the in-bounds report is accepted");
    assert!(
        !applied.turn_boundary,
        "the first report cannot close a turn"
    );
    assert_eq!(
        applied.repo_path,
        Some(std::path::PathBuf::from("/repos/alpharepo")),
        "the capture seam binds to the resolved working tree"
    );

    // A repeated Working report (heartbeat) is not a boundary.
    let applied = registry
        .apply_report(&report(AspState::Working), Some(repo), None, Some(1), 200)
        .expect("accepted");
    assert!(!applied.turn_boundary);

    // Working → NeedsAttention: the agent stopped producing (it needs the
    // user) — a review point with its own snapshot, exactly-once.
    let applied = registry
        .apply_report(
            &report(AspState::NeedsAttention),
            Some(repo),
            None,
            Some(1),
            300,
        )
        .expect("accepted");
    assert!(
        applied.turn_boundary,
        "an attention pause is a review point (the agent's changes deserve an artifact)"
    );

    // Working → Idle: THE boundary the capture snaps at.
    let applied = registry
        .apply_report(&report(AspState::Working), Some(repo), None, Some(1), 400)
        .expect("accepted");
    let applied = registry
        .apply_report(&report(AspState::Idle), Some(repo), None, Some(1), 500)
        .expect("accepted");
    assert!(applied.turn_boundary, "leaving Working closes the turn");
    assert_eq!(
        applied.repo_path,
        Some(std::path::PathBuf::from("/repos/alpharepo"))
    );

    // Working → Completed closes the turn too (the wrapped `braid run`
    // reports Completed on a clean exit).
    let applied = registry
        .apply_report(&report(AspState::Working), Some(repo), None, Some(1), 550)
        .expect("accepted");
    let applied = registry
        .apply_report(&report(AspState::Completed), Some(repo), None, Some(1), 560)
        .expect("accepted");
    assert!(applied.turn_boundary, "a completed turn is a boundary");

    // Idle → Idle: no re-snapshot (INV-14 exactly-once per turn).
    let applied = registry
        .apply_report(&report(AspState::Idle), Some(repo), None, Some(1), 600)
        .expect("accepted");
    assert!(!applied.turn_boundary);
}
