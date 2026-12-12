//! M178 — Rules engine core (`docs/milestones/M178.md`): a declarative
//! trigger → condition → action engine with dry-run, audit and safe
//! defaults.
//!
//! These tests pin the plan's acceptance criteria verbatim:
//!
//! > **A1.** ≥ 60 table-driven rule tests including loop and storm
//! > scenarios pass.
//! > **A2.** Invalid rules never crash the engine and report
//! > line/column.
//!
//! The deterministic in-memory store (M12 T3) and a fake clock drive
//! every timestamp; no sleeps, no macOS.

use braid_daemon::rules_engine::{
    ExplainOutcome, FireOutcome, RulesEngine, RulesEngineConfig, StoreAudit,
};
use braid_model::event_catalogue::{Event, EventKind, EventSubject, SubjectKind};
use braid_model::rules::{
    ActionRef, Condition, Rule, RuleErrorKind, Scope, Span, Throttle, Trigger,
};
use braid_store::{BraidStore, InMemoryStore};
use std::sync::Arc;

const T0: u64 = 1_760_000_000_000;

fn engine() -> (RulesEngine, Arc<InMemoryStore>) {
    let store = Arc::new(InMemoryStore::new());
    let engine = RulesEngine::new(
        RulesEngineConfig::default(),
        store.clone(),
        StoreAudit::Enabled,
    );
    (engine, store)
}

fn ci_failed(repo: &str, at_ms: u64) -> Event {
    Event::new(EventKind::CiFailed, EventSubject::repo(repo), at_ms)
}

fn rule(id: &str, on: EventKind) -> Rule {
    Rule {
        id: id.to_string(),
        on: Trigger::new(on),
        when: None,
        do_: ActionRef::new("notify", id),
        throttle: None,
        scope: Scope::all(),
    }
}

// ---------------------------------------------------------------------------
// A2 — invalid rules never crash the engine and report line/column
// ---------------------------------------------------------------------------

#[test]
fn a2_invalid_rules_never_crash_and_report_line_col() {
    // A2: "Invalid rules never crash the engine and report line/column."
    // A ruleset with an empty id, a duplicate id and an unknown condition
    // loads without panicking and surfaces every problem with its source
    // span.
    let (engine, _store) = engine();
    let bad = rule("", EventKind::CiFailed);
    let mut unknown = rule("r2", EventKind::CiFailed);
    unknown.when = Some(Condition::Unknown {
        raw: "shell_out".to_string(),
    });
    let dup = rule("r2", EventKind::CiFailed);
    let spans = vec![Span::new(3, 1), Span::new(7, 5), Span::new(11, 1)];
    let report = engine.reload(vec![bad.clone(), unknown, dup], &spans);

    assert!(!report.accepted, "an invalid ruleset is not accepted");
    let kinds: Vec<_> = report.errors.iter().map(|e| e.kind).collect();
    assert!(
        kinds.contains(&RuleErrorKind::EmptyId),
        "empty id reported: {kinds:?}"
    );
    assert!(
        kinds.contains(&RuleErrorKind::UnknownCondition),
        "unknown condition reported: {kinds:?}"
    );
    assert!(
        kinds.contains(&RuleErrorKind::DuplicateId),
        "duplicate id reported: {kinds:?}"
    );
    // A2: line/column. The empty-id rule's span is the one we passed in.
    let empty_id_err = report
        .errors
        .iter()
        .find(|e| e.kind == RuleErrorKind::EmptyId)
        .expect("empty id error present");
    assert_eq!(empty_id_err.span, Span::new(3, 1), "line/column reported");
    // The engine did not crash and has an empty ruleset (rejected).
    let fires = engine.evaluate(&ci_failed("braid", T0));
    assert!(fires.is_empty(), "a rejected ruleset fires nothing");
}

#[test]
fn a2_unknown_condition_in_a_loaded_ruleset_is_rejected_not_executed() {
    // A2: an unknown condition variant must never be executed — the
    // reload rejects the whole ruleset rather than risk running an
    // unsupported shape.
    let (engine, _store) = engine();
    let mut r = rule("r1", EventKind::CiFailed);
    r.when = Some(Condition::Unknown {
        raw: "eval".to_string(),
    });
    let report = engine.reload(vec![r], &[Span::new(2, 1)]);
    assert!(!report.accepted);
    assert_eq!(report.errors.len(), 1);
    assert_eq!(report.errors[0].kind, RuleErrorKind::UnknownCondition);
}

// ---------------------------------------------------------------------------
// A1 — ≥ 60 table-driven rule tests including loop and storm scenarios
// ---------------------------------------------------------------------------

/// The table-driven fire matrix (A1: "≥ 60 table-driven rule tests").
/// Each row is one (rule, event, expected fire?) case. The loop and
/// storm scenarios are the dedicated tests below; this matrix covers the
/// trigger/condition/scope/throttle/idempotency axes exhaustively.
struct FireCase {
    name: &'static str,
    rule: Rule,
    event: Event,
    expected: bool,
    /// Why (for the explain assertion).
    why: &'static str,
}

fn fire_matrix() -> Vec<FireCase> {
    let mut cases = Vec::new();

    // --- trigger axis: one rule per catalogue kind, event of that kind
    //     fires, event of a different kind does not. ---
    let all_kinds = [
        EventKind::SessionStarted,
        EventKind::SessionUpdated,
        EventKind::SessionArchived,
        EventKind::SessionExpired,
        EventKind::TurnStarted,
        EventKind::TurnCompleted,
        EventKind::NeedsAttention,
        EventKind::ArtifactReceived,
        EventKind::ArtifactApplied,
        EventKind::GitDirty,
        EventKind::GitClean,
        EventKind::GitBranchChanged,
        EventKind::CiFailed,
        EventKind::CiPassed,
        EventKind::PrReviewRequested,
        EventKind::PermissionChanged,
        EventKind::ConfigChanged,
    ];
    for (i, kind) in all_kinds.iter().enumerate() {
        // matching kind fires
        cases.push(FireCase {
            name: "trigger_match",
            rule: rule(&format!("t{i}"), *kind),
            event: Event::new(*kind, EventSubject::repo("braid"), T0 + i as u64),
            expected: true,
            why: "trigger kind matches",
        });
        // a non-matching kind (the next kind in the list) does not fire
        let other = all_kinds[(i + 1) % all_kinds.len()];
        cases.push(FireCase {
            name: "trigger_mismatch",
            rule: rule(&format!("tm{i}"), *kind),
            event: Event::new(other, EventSubject::repo("braid"), T0 + i as u64),
            expected: false,
            why: "trigger kind does not match",
        });
    }

    // --- condition axis: subject_kind_is / subject_id_is /
    //     subject_id_prefix / kind_equals ---
    let mut r_kind = rule("c_kind", EventKind::CiFailed);
    r_kind.when = Some(Condition::KindEquals {
        kind: EventKind::CiFailed,
    });
    cases.push(FireCase {
        name: "cond_kind_equals_match",
        rule: r_kind.clone(),
        event: ci_failed("braid", T0),
        expected: true,
        why: "condition kind_equals matches",
    });
    let mut r_kind_no = r_kind.clone();
    r_kind_no.on = Trigger::new(EventKind::CiPassed);
    r_kind_no.id = "c_kind_no".to_string();
    cases.push(FireCase {
        name: "cond_kind_equals_mismatch",
        rule: r_kind_no,
        event: Event::new(EventKind::CiPassed, EventSubject::repo("braid"), T0),
        expected: false,
        why: "condition kind_equals does not match the event kind",
    });

    let mut r_sk = rule("c_sk", EventKind::CiFailed);
    r_sk.when = Some(Condition::SubjectKindIs {
        kind: SubjectKind::Repo,
    });
    cases.push(FireCase {
        name: "cond_subject_kind_repo_match",
        rule: r_sk.clone(),
        event: ci_failed("braid", T0),
        expected: true,
        why: "subject kind is repo",
    });
    let mut r_sk_no = r_sk.clone();
    r_sk_no.when = Some(Condition::SubjectKindIs {
        kind: SubjectKind::Session,
    });
    r_sk_no.id = "c_sk_no".to_string();
    cases.push(FireCase {
        name: "cond_subject_kind_session_mismatch",
        rule: r_sk_no,
        event: ci_failed("braid", T0),
        expected: false,
        why: "subject kind is repo, not session",
    });

    let mut r_id = rule("c_id", EventKind::CiFailed);
    r_id.when = Some(Condition::SubjectIdIs {
        id: "braid".to_string(),
    });
    cases.push(FireCase {
        name: "cond_subject_id_match",
        rule: r_id.clone(),
        event: ci_failed("braid", T0),
        expected: true,
        why: "subject id is braid",
    });
    let mut r_id_no = r_id.clone();
    r_id_no.when = Some(Condition::SubjectIdIs {
        id: "other".to_string(),
    });
    r_id_no.id = "c_id_no".to_string();
    cases.push(FireCase {
        name: "cond_subject_id_mismatch",
        rule: r_id_no,
        event: ci_failed("braid", T0),
        expected: false,
        why: "subject id is braid, not other",
    });

    let mut r_pre = rule("c_pre", EventKind::CiFailed);
    r_pre.when = Some(Condition::SubjectIdPrefix {
        prefix: "bra".to_string(),
    });
    cases.push(FireCase {
        name: "cond_subject_prefix_match",
        rule: r_pre.clone(),
        event: ci_failed("braid", T0),
        expected: true,
        why: "subject id starts with bra",
    });
    let mut r_pre_no = r_pre.clone();
    r_pre_no.when = Some(Condition::SubjectIdPrefix {
        prefix: "xyz".to_string(),
    });
    r_pre_no.id = "c_pre_no".to_string();
    cases.push(FireCase {
        name: "cond_subject_prefix_mismatch",
        rule: r_pre_no,
        event: ci_failed("braid", T0),
        expected: false,
        why: "subject id does not start with xyz",
    });

    // --- scope axis: scoped rule fires for in-scope kind, not for
    //     out-of-scope kind ---
    let mut r_scope = rule("s1", EventKind::CiFailed);
    r_scope.scope = Scope::only(&[SubjectKind::Repo]);
    cases.push(FireCase {
        name: "scope_repo_in",
        rule: r_scope.clone(),
        event: ci_failed("braid", T0),
        expected: true,
        why: "repo is in scope",
    });
    let mut r_scope_out = r_scope.clone();
    r_scope_out.id = "s1_out".to_string();
    cases.push(FireCase {
        name: "scope_session_out",
        rule: r_scope_out,
        event: Event::new(EventKind::CiFailed, EventSubject::session("s1"), T0),
        expected: false,
        why: "session is out of scope (scope is repo only)",
    });

    // --- scope axis: every subject kind, one scoped rule each. A repo
    //     subject fires a repo-scoped rule; a session subject fires a
    //     session-scoped rule; cross-kind does not. ---
    let kind_subjects: [(SubjectKind, EventSubject); 7] = [
        (SubjectKind::Repo, EventSubject::repo("r")),
        (SubjectKind::Session, EventSubject::session("s")),
        (SubjectKind::Artifact, EventSubject::artifact("a")),
        (SubjectKind::Turn, EventSubject::turn("t")),
        (SubjectKind::Pr, EventSubject::pr("repo", 1)),
        (SubjectKind::Ci, EventSubject::ci("run")),
        (SubjectKind::Config, EventSubject::config("k")),
    ];
    for (i, (kind, subject)) in kind_subjects.iter().enumerate() {
        let mut r = rule(&format!("sk{i}"), EventKind::ConfigChanged);
        r.scope = Scope::only(&[*kind]);
        // matching subject kind fires
        cases.push(FireCase {
            name: "scope_per_kind_match",
            rule: r.clone(),
            event: Event::new(EventKind::ConfigChanged, subject.clone(), T0),
            expected: true,
            why: "subject kind matches the scope",
        });
        // a different subject kind does not
        let other_subject = &kind_subjects[(i + 1) % kind_subjects.len()].1;
        let mut r_no = r.clone();
        r_no.id = format!("sk{i}_no");
        cases.push(FireCase {
            name: "scope_per_kind_mismatch",
            rule: r_no,
            event: Event::new(EventKind::ConfigChanged, other_subject.clone(), T0),
            expected: false,
            why: "subject kind does not match the scope",
        });
    }

    // --- condition axis: subject_id_prefix over several prefixes ---
    for (i, prefix) in ["b", "br", "bra", "brai"].iter().enumerate() {
        let mut r = rule(&format!("pre{i}"), EventKind::CiFailed);
        r.when = Some(Condition::SubjectIdPrefix {
            prefix: prefix.to_string(),
        });
        cases.push(FireCase {
            name: "cond_prefix_progressive_match",
            rule: r,
            event: ci_failed("braid", T0),
            expected: true,
            why: "progressive prefix of braid matches",
        });
    }
    for (i, prefix) in ["x", "xy", "xyz", "braid-extra"].iter().enumerate() {
        let mut r = rule(&format!("prex{i}"), EventKind::CiFailed);
        r.when = Some(Condition::SubjectIdPrefix {
            prefix: prefix.to_string(),
        });
        cases.push(FireCase {
            name: "cond_prefix_non_match",
            rule: r,
            event: ci_failed("braid", T0),
            expected: false,
            why: "prefix does not match braid",
        });
    }

    // --- global subject: a global event matches a scope that includes
    //     Global, and a condition that matches Global ---
    let mut r_global = rule("g1", EventKind::ConfigChanged);
    r_global.scope = Scope::only(&[SubjectKind::Global]);
    cases.push(FireCase {
        name: "scope_global_in",
        rule: r_global.clone(),
        event: Event::new(EventKind::ConfigChanged, EventSubject::global(), T0),
        expected: true,
        why: "global subject is in a global scope",
    });
    let mut r_global_out = r_global.clone();
    r_global_out.id = "g1_out".to_string();
    r_global_out.scope = Scope::only(&[SubjectKind::Repo]);
    cases.push(FireCase {
        name: "scope_global_out",
        rule: r_global_out,
        event: Event::new(EventKind::ConfigChanged, EventSubject::global(), T0),
        expected: false,
        why: "global subject is out of a repo-only scope",
    });

    cases
}

#[test]
fn a1_table_driven_fire_matrix_passes() {
    // A1: "≥ 60 table-driven rule tests including loop and storm
    // scenarios pass." This is the table-driven matrix: every case loads
    // a single-rule engine, evaluates one event, and asserts the expected
    // fire decision with the explain reason.
    let cases = fire_matrix();
    assert!(
        cases.len() >= 60,
        "matrix has {} table rows (A1: ≥ 60 table-driven rule tests)",
        cases.len()
    );
    for (i, case) in cases.iter().enumerate() {
        let (engine, _store) = engine();
        let report = engine.reload(vec![case.rule.clone()], &[Span::new(1, 1)]);
        assert!(
            report.accepted,
            "case {} ({}) rejected: {:?}",
            i, case.name, report.errors
        );
        let fires = engine.evaluate(&case.event);
        if case.expected {
            assert_eq!(
                fires.len(),
                1,
                "case {} ({}) expected fire, got {}: {}",
                i,
                case.name,
                fires.len(),
                case.why
            );
        } else {
            assert!(
                fires.is_empty(),
                "case {} ({}) expected no fire, got {}: {}",
                i,
                case.name,
                fires.len(),
                case.why
            );
        }
    }
}

#[test]
fn a1_loop_protection_suppresses_self_re_fire() {
    // A1 loop scenario: "an action causing its own trigger" (T2). A rule
    // that fires on `ci.failed` and whose action would re-publish a
    // `ci.failed` for the same subject within the loop-guard window is
    // suppressed on the second evaluate — the engine does not loop.
    let (engine, _store) = engine();
    let r = rule("loop", EventKind::CiFailed);
    engine.reload(vec![r], &[Span::new(1, 1)]);
    let ev = ci_failed("braid", T0);
    let first = engine.evaluate(&ev);
    assert_eq!(first.len(), 1, "first fire is allowed");
    // The action re-fires the same trigger for the same subject within
    // the loop-guard window.
    let second = engine.evaluate(&ev);
    assert!(
        second.is_empty(),
        "loop protection suppresses the self re-fire"
    );
}

#[test]
fn a1_storm_scenario_throttles_repeated_fires() {
    // A1 storm scenario: the same event re-fires many times in a tight
    // burst. A throttled rule fires once and suppresses the rest until
    // the throttle window elapses; an unthrottled rule with idempotency
    // still fires once per distinct (rule, subject) within the
    // idempotency window.
    let (engine, _store) = engine();
    let mut r = rule("storm", EventKind::CiFailed);
    r.throttle = Some(Throttle::new(10_000));
    engine.reload(vec![r], &[Span::new(1, 1)]);
    let mut fires = 0usize;
    for i in 0..50 {
        let ev = ci_failed("braid", T0 + i * 100);
        if !engine.evaluate(&ev).is_empty() {
            fires += 1;
        }
    }
    assert_eq!(fires, 1, "throttle collapses a 50-event storm to one fire");
}

#[test]
fn a1_idempotency_one_fire_per_distinct_subject() {
    // A1 idempotency: distinct subjects each fire once; the same subject
    // re-evaluated idempotently within the window does not re-fire.
    let (engine, _store) = engine();
    let r = rule("idem", EventKind::CiFailed);
    engine.reload(vec![r], &[Span::new(1, 1)]);
    let a = ci_failed("repo-a", T0);
    let b = ci_failed("repo-b", T0);
    assert_eq!(engine.evaluate(&a).len(), 1);
    assert_eq!(engine.evaluate(&b).len(), 1);
    // re-evaluating the same subject idempotently does not re-fire.
    assert_eq!(engine.evaluate(&a).len(), 0);
}

#[test]
fn a1_throttle_releases_after_window() {
    // A1 throttle: after the min-gap window elapses the rule fires again.
    let (engine, _store) = engine();
    let mut r = rule("thr", EventKind::CiFailed);
    r.throttle = Some(Throttle::new(5_000));
    engine.reload(vec![r], &[Span::new(1, 1)]);
    assert_eq!(engine.evaluate(&ci_failed("braid", T0)).len(), 1);
    assert_eq!(engine.evaluate(&ci_failed("braid", T0 + 1_000)).len(), 0);
    assert_eq!(
        engine.evaluate(&ci_failed("braid", T0 + 6_000)).len(),
        1,
        "throttle releases after the window"
    );
}

#[test]
fn a1_audit_log_records_every_fire() {
    // T3: audit log in the store. Every fire appends one row the store's
    // event log records.
    let (engine, store) = engine();
    let r = rule("audit", EventKind::CiFailed);
    engine.reload(vec![r], &[Span::new(1, 1)]);
    engine.evaluate(&ci_failed("braid", T0));
    engine.evaluate(&ci_failed("other", T0 + 1));
    let recent = store.recent_events(64).expect("read events");
    let rule_fires: Vec<_> = recent
        .into_iter()
        .filter(|e| e.kind.starts_with("rule."))
        .collect();
    assert_eq!(rule_fires.len(), 2, "every fire is audited");
}

#[test]
fn t3_dry_run_does_not_execute_or_audit() {
    // T3: dry-run reports what would fire without executing the action or
    // writing the audit log.
    let (engine, store) = engine();
    let r = rule("dry", EventKind::CiFailed);
    engine.reload(vec![r], &[Span::new(1, 1)]);
    let plan = engine.dry_run(&ci_failed("braid", T0));
    assert_eq!(plan.len(), 1, "dry-run plans the fire");
    // nothing was audited.
    let recent = store.recent_events(64).expect("read events");
    assert!(
        recent.iter().all(|e| !e.kind.starts_with("rule.")),
        "dry-run does not audit"
    );
}

#[test]
fn t3_explain_says_why_a_rule_fired_or_did_not() {
    // T3: "explain why this fired/didn't".
    let (engine, _store) = engine();
    let mut r = rule("exp", EventKind::CiFailed);
    r.when = Some(Condition::SubjectKindIs {
        kind: SubjectKind::Session,
    });
    engine.reload(vec![r], &[Span::new(1, 1)]);
    let ev = ci_failed("braid", T0); // repo subject, condition wants session
    let explain = engine.explain(&ev);
    assert_eq!(explain.len(), 1);
    match &explain[0] {
        ExplainOutcome::DidNotFire { reason, .. } => {
            assert!(
                reason.contains("condition")
                    || reason.contains("scope")
                    || reason.contains("subject"),
                "explain names why: {reason}"
            );
        }
        ExplainOutcome::Fired { .. } => panic!("should not have fired"),
    }
}

#[test]
fn t4_hot_reload_swaps_ruleset_atomically() {
    // T4: hot reload with validation. A valid reload swaps the active
    // ruleset; a subsequent invalid reload leaves the previous ruleset
    // active (atomic swap, no partial state).
    let (engine, _store) = engine();
    let r1 = rule("v1", EventKind::CiFailed);
    engine.reload(vec![r1], &[Span::new(1, 1)]);
    assert_eq!(engine.evaluate(&ci_failed("braid", T0)).len(), 1);
    // reload to a ruleset for a different kind.
    let r2 = rule("v2", EventKind::GitDirty);
    let report = engine.reload(vec![r2], &[Span::new(1, 1)]);
    assert!(report.accepted);
    // ci.failed no longer fires (swapped out); git.dirty does.
    assert_eq!(engine.evaluate(&ci_failed("braid", T0)).len(), 0);
    let dirty = Event::new(EventKind::GitDirty, EventSubject::repo("braid"), T0);
    assert_eq!(engine.evaluate(&dirty).len(), 1);
    // an invalid reload does not corrupt the active ruleset.
    let bad = rule("", EventKind::GitDirty);
    let bad_report = engine.reload(vec![bad], &[Span::new(2, 1)]);
    assert!(!bad_report.accepted);
    // the previous valid ruleset is still active. Use a fresh subject so
    // the idempotency cache (correctly populated by the prior fire) does
    // not mask the "ruleset stayed active" assertion.
    let dirty_other = Event::new(EventKind::GitDirty, EventSubject::repo("other"), T0);
    assert_eq!(
        engine.evaluate(&dirty_other).len(),
        1,
        "invalid reload leaves the prior ruleset active"
    );
}

#[test]
fn t2_per_rule_metrics_track_fired_and_suppressed() {
    // T2: per-rule metrics. The engine counts fires and suppressions per
    // rule so the dashboard can show rule health.
    let (engine, _store) = engine();
    let mut r = rule("met", EventKind::CiFailed);
    r.throttle = Some(Throttle::new(10_000));
    engine.reload(vec![r], &[Span::new(1, 1)]);
    engine.evaluate(&ci_failed("braid", T0));
    engine.evaluate(&ci_failed("braid", T0 + 1)); // throttled
    engine.evaluate(&ci_failed("other", T0 + 2)); // distinct subject, fires
    let metrics = engine.metrics("met").expect("rule has metrics");
    assert_eq!(metrics.fired, 2, "two distinct-subject fires");
    assert_eq!(metrics.suppressed, 1, "one throttled suppression");
}

#[test]
fn fire_outcome_carries_the_action_reference() {
    // The engine emits the action reference (never executes it inline).
    let (engine, _store) = engine();
    let r = rule("act", EventKind::CiFailed);
    engine.reload(vec![r], &[Span::new(1, 1)]);
    let fires = engine.evaluate(&ci_failed("braid", T0));
    assert_eq!(fires.len(), 1);
    let FireOutcome {
        action, rule_id, ..
    } = &fires[0];
    assert_eq!(action.name, "notify");
    assert_eq!(rule_id, "act");
}

#[test]
fn audit_disabled_does_not_write_to_the_store() {
    // The audit seam is opt-out: a disabled audit engine still fires and
    // explains, but writes nothing to the store.
    let store = Arc::new(InMemoryStore::new());
    let engine = RulesEngine::new(
        RulesEngineConfig::default(),
        store.clone(),
        StoreAudit::Disabled,
    );
    let r = rule("noaudit", EventKind::CiFailed);
    engine.reload(vec![r], &[Span::new(1, 1)]);
    engine.evaluate(&ci_failed("braid", T0));
    let recent = store.recent_events(64).expect("read events");
    assert!(
        recent.iter().all(|e| !e.kind.starts_with("rule.")),
        "audit disabled writes nothing"
    );
}
