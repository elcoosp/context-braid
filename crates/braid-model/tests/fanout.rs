//! M151 (`docs/milestones/M151.md`) — fan-out prompting and comparison:
//! the pure planning, status-aggregation and comparison engine in
//! `braid_model::fanout`.
//!
//! The first failing tests pin the milestone's acceptance criteria,
//! quoted for plan-fidelity:
//!
//! > **A1.** Fan-out to 3 mock agents shows live aggregated status and
//! > produces comparable artifacts.
//! > **A2.** Picking a winner creates a branch with provenance and
//! > archives the others.
//!
//! and the tasks they encode:
//!
//! > **T1.** Multi-select targets, per-target adaptation of the context
//! > pack, send with staggering; aggregate status; results become
//! > artifacts for comparison.
//! > **T2.** Comparison view: diffs between resulting patches, test
//! > results per variant, "pick winner" creating a branch.
//! > **T3.** Guardrails: confirm before sending to N > 3 targets; show
//! > data-sharing summary.
//!
//! The plan and comparison stay pure and deterministic (A2 carries the
//! M187 engine convention; the M2 fake-platform discipline): the clock is
//! an argument (`now_ms`), never a wall-clock read, and the stagger is
//! computed arithmetically so the "send with staggering" path is
//! testable without sleeps (M24). The live aggregated status fold (A1)
//! rides the M177 event-fold shape: latest event per target wins.

#![forbid(unsafe_code)]

use anyhow::{Result, ensure};
use braid_model::fanout::{
    DEFAULT_CONFIRM_LIMIT, FanoutRequest, FanoutStatus, FanoutStatusEvent, FanoutTarget, PlanError,
    VariantResult, aggregate_status, compare_variants, data_sharing_summary, plan_fanout,
    winner_branch_name,
};

/// A three-target request (the A1 shape).
fn three_targets() -> Vec<FanoutTarget> {
    ["session:s1@zai", "session:s2@claude", "session:s3@chatgpt"]
        .into_iter()
        .map(|session| FanoutTarget {
            session_id: session.to_string(),
            platform: session.split('@').next_back().unwrap_or("web").to_string(),
        })
        .collect()
}

/// A request with `targets`, the A1 30 k-token-shape pack and a 250 ms
/// stagger.
fn request(targets: Vec<FanoutTarget>) -> FanoutRequest {
    FanoutRequest {
        pack: "context pack body\n".repeat(64),
        adaptation: Some("Variant for {platform}".to_string()),
        targets,
        stagger_ms: 250,
        over_limit_confirmed: false,
    }
}

/// T3: the guardrail answers before anything is delivered — sending to
/// more than three targets requires the explicit confirmation, and a
/// confirmed request plans.
#[test]
fn t3_over_limit_fanout_requires_confirmation() {
    let targets: Vec<FanoutTarget> = (0..5)
        .map(|index| FanoutTarget {
            session_id: format!("session:s{index}@zai"),
            platform: "zai".to_string(),
        })
        .collect();

    let denied = plan_fanout(&request(targets.clone()), 1_760_000_000_000)
        .expect_err("T3: N > 3 without confirmation is denied");
    assert!(
        matches!(
            denied,
            PlanError::OverLimitUnconfirmed {
                count: 5,
                limit: DEFAULT_CONFIRM_LIMIT
            }
        ),
        "T3: the denial names the count and the limit"
    );
    assert_eq!(
        data_sharing_summary(&request(targets.clone())).target_count,
        5,
        "T3: the summary is available before the plan, so the confirm surface can show it"
    );

    let mut confirmed = request(targets);
    confirmed.over_limit_confirmed = true;
    let plan = plan_fanout(&confirmed, 1_760_000_000_000).expect("T3: confirmed");
    assert_eq!(
        plan.items.len(),
        5,
        "T3: the confirmed plan sends to all five"
    );
}

/// T1: the plan staggers the sends arithmetically (`now_ms + i *
/// stagger_ms`) and adapts the pack per target.
#[test]
fn t1_plan_staggers_and_adapts_per_target() -> Result<()> {
    let plan = plan_fanout(&request(three_targets()), 1_760_000_000_000)?;
    ensure!(plan.items.len() == 3, "T1: one dispatch item per target");
    let stamps: Vec<u64> = plan.items.iter().map(|item| item.dispatch_at_ms).collect();
    ensure!(
        stamps == vec![1_760_000_000_000, 1_760_000_000_250, 1_760_000_000_500],
        "T1: the stagger is 250 ms per step, in target order"
    );
    for item in &plan.items {
        ensure!(
            item.adapted_pack.contains("Variant for"),
            "T1: the adaptation rides the pack"
        );
        ensure!(
            item.adapted_pack.contains(&item.platform),
            "T1: the adaptation names the target platform"
        );
        ensure!(
            item.adapted_pack.contains("context pack body"),
            "T1: the pack body rides every variant"
        );
    }
    ensure!(
        plan.summary.destination.contains("local composer delivery"),
        "T1/T3: the summary says where the pack goes (the M146 seam)"
    );
    Ok(())
}

/// T1/A1: the aggregate fold answers "live aggregated status" — the
/// latest event per target wins, targets without events stay Queued.
#[test]
fn a1_aggregate_folds_the_latest_event_per_target() {
    let plan =
        plan_fanout(&request(three_targets()), 1_760_000_000_000).expect("the three-target plan");
    let events = vec![
        FanoutStatusEvent {
            session_id: "session:s1@zai".to_string(),
            at_ms: 1_760_000_000_100,
            status: FanoutStatus::Dispatched,
        },
        FanoutStatusEvent {
            session_id: "session:s1@zai".to_string(),
            at_ms: 1_760_000_000_400,
            status: FanoutStatus::Delivered,
        },
        FanoutStatusEvent {
            session_id: "session:s2@claude".to_string(),
            at_ms: 1_760_000_000_300,
            status: FanoutStatus::Failed,
        },
    ];
    let aggregate = aggregate_status(&plan, &events);
    assert_eq!(
        aggregate.per_target["session:s1@zai"],
        FanoutStatus::Delivered,
        "A1: the latest event wins"
    );
    assert_eq!(
        aggregate.per_target["session:s2@claude"],
        FanoutStatus::Failed,
        "A1: the failure is visible"
    );
    assert_eq!(
        aggregate.per_target["session:s3@chatgpt"],
        FanoutStatus::Queued,
        "A1: a target without events stays queued (honest state, INV-15)"
    );
    assert_eq!(aggregate.completed, 0, "A1: no completions yet");
    assert_eq!(aggregate.failed, 1, "A1: the failure rolls up");
    assert_eq!(aggregate.delivered, 1, "A1: the delivery rolls up");
}

/// T2: the comparison diffs every variant against the reference (the
/// first result) with deterministic line counts, and carries the per-
/// variant test verdict.
#[test]
fn t2_comparison_diffs_variants_against_the_reference() -> Result<()> {
    let results = vec![
        VariantResult {
            session_id: "session:s1@zai".to_string(),
            platform: "zai".to_string(),
            patch: "+a\n+b\n".to_string(),
            tests_passed: Some(true),
            test_summary: "3 passed".to_string(),
        },
        VariantResult {
            session_id: "session:s2@claude".to_string(),
            platform: "claude".to_string(),
            patch: "+a\n+b\n".to_string(),
            tests_passed: Some(true),
            test_summary: "3 passed".to_string(),
        },
        VariantResult {
            session_id: "session:s3@chatgpt".to_string(),
            platform: "chatgpt".to_string(),
            patch: "+c\n".to_string(),
            tests_passed: Some(false),
            test_summary: "1 failed".to_string(),
        },
    ];
    let comparison = compare_variants(&results);
    ensure!(
        comparison.reference == "session:s1@zai",
        "T2: the first is the reference"
    );
    ensure!(
        comparison.variants.len() == 2,
        "T2: the others are compared"
    );
    let claude = comparison
        .variants
        .iter()
        .find(|variant| variant.session_id == "session:s2@claude")
        .expect("the claude variant");
    ensure!(
        claude.identical,
        "T2: the identical patch is reported identical"
    );
    let chatgpt = comparison
        .variants
        .iter()
        .find(|variant| variant.session_id == "session:s3@chatgpt")
        .expect("the chatgpt variant");
    ensure!(!chatgpt.identical, "T2: the divergent patch is reported");
    ensure!(
        chatgpt.tests_passed == Some(false),
        "T2: the test verdict rides"
    );
    ensure!(comparison.comparable, "T2: comparable artifacts exist");
    Ok(())
}

/// A2: the winner branch name is deterministic and carries the session
/// grammar (`braid/<session>/<short>`, the M140 apply-branch shape).
#[test]
fn a2_winner_branch_name_is_deterministic() -> Result<()> {
    let branch = winner_branch_name("session:s2@claude", "a1b2c3d4e5");
    ensure!(
        branch.starts_with("braid/session-s2-claude/a1b2c3"),
        "A2: braid/<session>/<short> (git-ref safe)"
    );
    ensure!(
        branch == winner_branch_name("session:s2@claude", "a1b2c3d4e5"),
        "A2: deterministic"
    );
    ensure!(
        !branch.contains(':') && !branch.contains('@'),
        "A2: git-ref safe"
    );
    Ok(())
}

/// T3/INV-13: the guardrails bound the request before anything is
/// planned — no targets, an empty pack, an oversized pack and an
/// unbounded stagger are all denied with named reasons.
#[test]
fn t3_requests_outside_the_bounds_are_denied() -> Result<()> {
    let mut no_targets = request(Vec::new());
    no_targets.targets = Vec::new();
    ensure!(
        plan_fanout(&no_targets, 0).is_err(),
        "T3: no targets denied"
    );

    let mut empty = request(three_targets());
    empty.pack = String::new();
    ensure!(plan_fanout(&empty, 0).is_err(), "T3: an empty pack denied");

    let mut oversized = request(three_targets());
    oversized.pack = "x".repeat(70 * 1024);
    ensure!(
        plan_fanout(&oversized, 0).is_err(),
        "T3: an oversized pack denied"
    );

    let mut slow = request(three_targets());
    slow.stagger_ms = 120_000;
    ensure!(
        plan_fanout(&slow, 0).is_err(),
        "T3: an unbounded stagger denied"
    );
    Ok(())
}
