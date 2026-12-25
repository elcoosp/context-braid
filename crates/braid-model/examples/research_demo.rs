//! The M129 usability-instrument demo (`docs/milestones/M129.md`): scores
//! a sample SUS roster, folds a task log, validates a findings-ledger
//! slice and prints the exact `braid research` summary a moderator sees.
//! The data here is the documented instrument shape — a template for the
//! real sessions, not measurements (the moderated study is the plan's
//! human leg).
//!
//! Run with: cargo run -p braid-model --example `research_demo`.

use braid_model::research::{
    Finding, SusResponse, TaskRecord, findings_problems, score_sus, score_tasks,
};

fn main() {
    // The instrument shape a moderator fills per participant (the
    // protocol assigns p1…p12 codes — no names, INV-08).
    let roster = vec![
        SusResponse {
            participant: "p1".into(),
            answers: [5, 1, 5, 1, 5, 1, 5, 1, 5, 1],
        },
        SusResponse {
            participant: "p2".into(),
            answers: [4, 2, 4, 2, 4, 2, 4, 2, 4, 2],
        },
    ];
    let sus = score_sus(&roster).unwrap_or_else(|err| {
        eprintln!("the sample roster failed to score: {err}");
        std::process::exit(1);
    });
    println!("SUS scores (A1: SUS ≥ 80):");
    for score in &sus.participants {
        println!("  {} {:.1}", score.participant, score.score);
    }
    println!("  mean {:.1} over {} participants", sus.mean, sus.n);
    println!("  meets the plan bar: {}", sus.meets_plan_bar);

    // The plan's task flow: setup / find the agent needing attention /
    // apply the result.
    let tasks = vec![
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
    ];
    let report = score_tasks(&tasks).unwrap_or_else(|err| {
        eprintln!("the sample task log failed to fold: {err}");
        std::process::exit(1);
    });
    println!("\nTask success (A1: task success ≥ 90 %):");
    for task in &report.tasks {
        println!(
            "  {}: {}/{} ({:.1}%)",
            task.task,
            task.successes,
            task.attempts,
            task.completion_rate * 100.0
        );
    }
    println!(
        "  overall {:.1}% — meets the plan bar: {}",
        report.overall_rate * 100.0,
        report.meets_task_bar
    );

    // A ledger slice shaped like the shipped `docs/usability/findings.toml`
    // rows: each finding names its surface, heuristic, severity, status
    // and owner (A2: tracked and closed or scheduled).
    let ledger = vec![Finding {
        id: "U-001".into(),
        surface: "extension-popup".into(),
        heuristic: "error-recovery".into(),
        severity: "S3".into(),
        title: "Copy actions fail silently".into(),
        detail: "a rejected clipboard write gives no feedback".into(),
        evidence: "packages/extension/entrypoints/popup/main.ts:152".into(),
        status: "fixed".into(),
        owner: "M129".into(),
    }];
    let problems = findings_problems(
        &ledger,
        |path| path == "packages/extension/entrypoints/popup/main.ts",
        |owner| owner == "M129",
    );
    println!("\nFindings ledger (A2):");
    for finding in &ledger {
        println!(
            "  {} [{}] {}: {}",
            finding.id, finding.severity, finding.status, finding.title
        );
    }
    println!(
        "  validation: {}",
        if problems.is_empty() {
            "valid"
        } else {
            "problems found"
        }
    );
}
