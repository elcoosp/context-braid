//! M129 acceptance suite (`docs/milestones/M129.md`) — the usability-study
//! instrument's model contract, pinned before implementation (TDD red).
//! The milestone's acceptance criteria, quoted verbatim:
//!
//! > **A1.** Task success ≥ 90 % and SUS ≥ 80 after the fix pass.
//! > **A2.** Top issues are tracked and closed or scheduled.
//!
//! Task-level criteria quoted where they shape an assertion:
//!
//! > **T1.** Recruit 8–12 developers … run task-based sessions (setup,
//! > find agent needing attention, apply result); collect SUS and task
//! > success.
//! > **T2.** Synthesize findings; prioritize; fix the top 15 issues;
//! > re-test.
//!
//! The scoring engine is a pure function of its input (the M24
//! deterministic-test rule): the SUS arithmetic is the standard Brooke
//! (1996) scoring — odd-numbered items contribute `score − 1`, even
//! (negatively worded) items contribute `5 − score`, the sum scales by
//! 2.5 to a 0–100 range — and the findings ledger carries the repo's own
//! severity vocabulary (`M0.md`: S1 critical … S4 low) so the plan's A2
//! "tracked and closed or scheduled" is machine-checkable, not prose.

use braid_model::research::{
    Finding, FindingProblem, PROTOCOL_TASKS, SusResponse, TaskRecord, findings_problems, score_sus,
    score_tasks,
};

/// A uniform response lands mid-scale by construction: odd items
/// contribute 4 (5−1) five times and even items contribute 0 (5−5) five
/// times → 20 × 2.5 = 50.0, the scale's structural midpoint.
#[test]
fn a_uniform_strongly_agree_response_scores_fifty() {
    let response = SusResponse {
        participant: "p1".into(),
        answers: [5, 5, 5, 5, 5, 5, 5, 5, 5, 5],
    };
    let report = score_sus(&[response]).expect("uniform response scores");
    assert_eq!(report.participants.len(), 1);
    assert_eq!(report.participants[0].score, 50.0);
    assert_eq!(report.mean, 50.0);
}

/// The mirrored extreme is also 50.0 (odd items contribute 0, even items
/// contribute 4 five times) — the standard scoring's documented symmetry.
#[test]
fn a_uniform_strongly_disagree_response_also_scores_fifty() {
    let response = SusResponse {
        participant: "p1".into(),
        answers: [1, 1, 1, 1, 1, 1, 1, 1, 1, 1],
    };
    let report = score_sus(&[response]).expect("uniform response scores");
    assert_eq!(report.participants[0].score, 50.0);
}

/// A wholly positive respondent (agrees with the positive items,
/// disagrees with the negative ones) tops the scale: 20 × 2.5 = 100.0.
#[test]
fn an_unambiguously_positive_response_scores_hundred() {
    let response = SusResponse {
        participant: "p1".into(),
        answers: [5, 1, 5, 1, 5, 1, 5, 1, 5, 1],
    };
    let report = score_sus(&[response]).expect("positive response scores");
    assert_eq!(report.participants[0].score, 100.0);
    assert!(report.meets_plan_bar, "100 ≥ the plan's SUS ≥ 80 bar (A1)");
}

/// A consistent mid-scale respondent: odd items (4) contribute 3, even
/// items (2) contribute 3 → 30 × 2.5 = 75.0. The mean over two
/// participants is the arithmetic mean, and the 80-bar comparison uses
/// the mean, not the best participant.
#[test]
fn the_mean_over_participants_drives_the_plan_bar() {
    let responses = [
        SusResponse {
            participant: "p1".into(),
            answers: [4, 2, 4, 2, 4, 2, 4, 2, 4, 2],
        },
        SusResponse {
            participant: "p2".into(),
            answers: [5, 1, 5, 1, 5, 1, 5, 1, 5, 1],
        },
    ];
    let report = score_sus(&responses).expect("responses score");
    assert_eq!(report.participants[0].score, 75.0);
    assert_eq!(report.participants[1].score, 100.0);
    assert_eq!(report.mean, 87.5);
    assert!(report.meets_plan_bar, "87.5 ≥ 80 (A1)");
    // Below the bar the flag is honestly false — the instrument never
    // rounds a failing mean into a pass.
    let failing = score_sus(&[SusResponse {
        participant: "p3".into(),
        answers: [4, 2, 4, 2, 4, 2, 4, 2, 4, 2],
    }])
    .expect("single response scores");
    assert_eq!(failing.mean, 75.0);
    assert!(!failing.meets_plan_bar, "75 < 80 (A1)");
}

/// The instrument refuses malformed instruments: answers outside the
/// 1–5 Likert range, the wrong item count and an empty participant set
/// are coded rejections (the plan's "collect SUS" needs a valid form).
#[test]
fn malformed_sus_responses_are_coded_rejections() {
    let out_of_range = SusResponse {
        participant: "p1".into(),
        answers: [0, 2, 4, 2, 4, 2, 4, 2, 4, 2],
    };
    assert!(
        score_sus(&[out_of_range]).is_err(),
        "0 is not a Likert answer"
    );
    // The fixed-width `[u8; 10]` makes a wrong item count a
    // compile-time fact; the runtime guard is the empty roster and the
    // 1–5 range.
    assert!(score_sus(&[]).is_err(), "no participants → no score");
}

/// T1: "collect … task success". The task scorer folds the session
/// records into per-task completion rates and means. Three participants
/// on the plan's "find agent needing attention" task — two succeed —
/// give 2/3 ≈ 66.7 %, below the plan's ≥ 90 % bar; the scorer reports
/// the honest number.
#[test]
fn task_records_fold_into_completion_rates_and_means() {
    let records = [
        TaskRecord {
            participant: "p1".into(),
            task: "find-attention".into(),
            success: true,
            seconds: Some(95),
            errors: 1,
        },
        TaskRecord {
            participant: "p2".into(),
            task: "find-attention".into(),
            success: false,
            seconds: Some(240),
            errors: 4,
        },
        TaskRecord {
            participant: "p3".into(),
            task: "find-attention".into(),
            success: true,
            seconds: None,
            errors: 0,
        },
    ];
    let report = score_tasks(&records).expect("records fold");
    let task = &report.tasks[0];
    assert_eq!(task.task, "find-attention");
    assert_eq!(task.attempts, 3);
    assert_eq!(task.successes, 2);
    assert!((task.completion_rate - 2.0 / 3.0).abs() < 1e-9);
    assert_eq!(
        task.mean_seconds,
        Some(f64::midpoint(95.0, 240.0)),
        "the mean time skips the untimed attempt honestly"
    );
    assert_eq!(task.mean_errors, 5.0 / 3.0);
    assert!(
        !report.meets_task_bar,
        "66.7 % < the plan's ≥ 90 % bar (A1)"
    );

    // An empty task list is a coded rejection, not a 100 % pass.
    assert!(score_tasks(&[]).is_err());
}

/// A2: "Top issues are tracked and closed or scheduled." The findings
/// ledger validator enforces the machine-checkable half of that: unique
/// ids, the repo's severity vocabulary, known surfaces and heuristics,
/// a status of `fixed` | `scheduled` | `open`, evidence paths that exist
/// and owner milestones that exist. Problems come back coded, not as a
/// single opaque failure.
#[test]
fn the_findings_ledger_validates_with_coded_problems() {
    let finding = Finding {
        id: "U-001".into(),
        surface: "extension-popup".into(),
        heuristic: "status-visibility".into(),
        severity: "S2".into(),
        title: "Copy actions give no failure feedback".into(),
        detail: "a failed clipboard write is silent".into(),
        evidence: "packages/extension/entrypoints/popup/main.ts:152".into(),
        status: "fixed".into(),
        owner: "M129".into(),
    };

    let ledger = [
        finding.clone(),
        Finding {
            id: "U-002".into(),
            severity: "S3".into(),
            status: "scheduled".into(),
            ..finding.clone()
        },
    ];
    // A minimal in-set filesystem model: only the real popup file
    // exists, so U-007's invented path is honestly dead.
    let exists = |path: &str| path == "packages/extension/entrypoints/popup/main.ts";
    let milestone = |id: &str| id == "M129";
    assert!(
        findings_problems(&ledger, exists, milestone).is_empty(),
        "a clean ledger has no problems"
    );

    // Each violated rule is its own coded problem, emitted in ledger
    // order at the offending entry.
    let ledger = [
        finding.clone(),
        finding.clone(), // duplicate id (the same U-001 twice)
        Finding {
            id: "U-003".into(),
            severity: "S5".into(), // outside the repo's S1–S4 vocabulary
            ..finding.clone()
        },
        Finding {
            id: "U-004".into(),
            status: "wontfix".into(), // outside the status vocabulary
            ..finding.clone()
        },
        Finding {
            id: "U-005".into(),
            surface: "the-app".into(), // outside the surface vocabulary
            ..finding.clone()
        },
        Finding {
            id: "U-006".into(),
            heuristic: "prettiness".into(), // outside the heuristic ids
            ..finding.clone()
        },
        Finding {
            id: "U-007".into(),
            evidence: "packages/extension/nope.ts:1".into(), // dead path
            ..finding.clone()
        },
        Finding {
            id: "U-008".into(),
            owner: "M999".into(), // no such milestone row
            ..finding
        },
    ];
    let problems = findings_problems(&ledger, exists, milestone);
    let ids: Vec<&str> = problems
        .iter()
        .map(|problem| match problem {
            FindingProblem::DuplicateId { id }
            | FindingProblem::UnknownSeverity { id, .. }
            | FindingProblem::UnknownStatus { id, .. }
            | FindingProblem::UnknownSurface { id, .. }
            | FindingProblem::UnknownHeuristic { id, .. }
            | FindingProblem::DeadEvidence { id, .. }
            | FindingProblem::UnknownOwner { id, .. } => id.as_str(),
        })
        .collect();
    assert_eq!(
        ids,
        [
            "U-001", "U-003", "U-004", "U-005", "U-006", "U-007", "U-008"
        ],
        "each violated rule is one coded problem naming its finding"
    );
}

// ---------------------------------------------------------------------------
// M129 slice 5 — the task-log vocabulary (T1: "collect … task success").
//
// > **T1.** Recruit 8–12 developers …; run task-based sessions (setup,
// > find agent needing attention, apply result); collect SUS and task
// > success.
//
// The protocol's session script assigns exactly three task ids
// (`docs/usability/protocol.md` §session script); a log that names
// anything else is a moderator typo that would silently open a phantom
// task row and skew the ≥ 90 % fold. The folder fails closed instead
// (INV-15's honest-data rule applied to the instrument's own intake).

/// The protocol's three task ids fold; every record lands in its task.
#[test]
fn the_protocol_task_ids_fold_into_their_tasks() {
    let records: Vec<TaskRecord> = PROTOCOL_TASKS
        .iter()
        .map(|task| TaskRecord {
            participant: "p1".into(),
            task: (*task).into(),
            success: true,
            seconds: Some(60),
            errors: 0,
        })
        .collect();
    let report = score_tasks(&records).expect("protocol ids fold");
    assert_eq!(report.tasks.len(), PROTOCOL_TASKS.len());
    assert_eq!(report.overall_rate, 1.0);
}

/// A task id outside the protocol's vocabulary is a coded error naming
/// the offending id and the known ids — never a phantom task row.
#[test]
fn an_unknown_task_id_fails_closed_naming_the_vocabulary() {
    let records = [TaskRecord {
        participant: "p1".into(),
        task: "find-attentoin".into(), // the typo the fold must catch
        success: true,
        seconds: None,
        errors: 0,
    }];
    let error = score_tasks(&records).expect_err("a typo is a coded error");
    assert!(
        error.to_string().contains("find-attentoin"),
        "the error names the offending id: {error}"
    );
    for task in PROTOCOL_TASKS {
        assert!(
            error.to_string().contains(task),
            "the error names the known id {task}: {error}"
        );
    }
}
