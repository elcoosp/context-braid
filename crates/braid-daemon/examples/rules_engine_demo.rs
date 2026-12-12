//! M178 demo (`docs/milestones/M178.md`): drives the rules engine over a
//! small ruleset — loads rules, evaluates a catalogue trace, shows the
//! loop guard suppressing a self re-fire, the storm throttle collapsing
//! a burst, the dry-run plan, the explain output and the audit log.
//!
//! ```sh
//! cargo run -p braid-daemon --example rules_engine_demo
//! ```

use anyhow::Result;
use braid_daemon::rules_engine::{ExplainOutcome, RulesEngine, RulesEngineConfig, StoreAudit};
use braid_model::event_catalogue::{Event, EventKind, EventSubject};
use braid_model::rules::{ActionRef, Condition, Rule, Scope, Span, SubjectKind, Throttle, Trigger};
use braid_store::{BraidStore, InMemoryStore};
use std::sync::Arc;

const T0: u64 = 1_760_000_000_000;

fn main() -> Result<()> {
    let store = Arc::new(InMemoryStore::new());
    let engine = RulesEngine::new(
        RulesEngineConfig::default(),
        store.clone(),
        StoreAudit::Enabled,
    );

    println!("M178 rules engine — trigger → condition → action\n");

    // A small ruleset: notify on every CI failure; focus the session on
    // needs-attention; throttle artifact notifications.
    let rules = vec![
        Rule {
            id: "ci-failed-notify".to_string(),
            on: Trigger::new(EventKind::CiFailed),
            when: None,
            do_: ActionRef::new("notify", "CI failed"),
            throttle: None,
            scope: Scope::all(),
        },
        Rule {
            id: "needs-attention-focus".to_string(),
            on: Trigger::new(EventKind::NeedsAttention),
            when: Some(Condition::SubjectKindIs {
                kind: SubjectKind::Session,
            }),
            do_: ActionRef::new("focus_session", "the stuck session"),
            throttle: None,
            scope: Scope::all(),
        },
        Rule {
            id: "artifact-throttled".to_string(),
            on: Trigger::new(EventKind::ArtifactReceived),
            when: None,
            do_: ActionRef::new("notify", "artifact arrived"),
            throttle: Some(Throttle::new(10_000)),
            scope: Scope::all(),
        },
    ];
    let report = engine.reload(rules, &[Span::default(); 3]);
    println!("reload accepted: {}\n", report.accepted);

    // 1. A CI failure fires the notify rule.
    let ci = Event::new(EventKind::CiFailed, EventSubject::repo("braid"), T0);
    let fires = engine.evaluate(&ci);
    println!("ci.failed → {} fire(s)", fires.len());
    for f in &fires {
        println!("  rule `{}` → action `{}`", f.rule_id, f.action.name);
    }

    // 2. A needs-attention on a session fires the focus rule; the same
    //    event re-evaluated is suppressed by the loop guard.
    let attn = Event::new(
        EventKind::NeedsAttention,
        EventSubject::session("s1"),
        T0 + 1_000,
    );
    println!(
        "\nneeds_attention (session) → {} fire(s)",
        engine.evaluate(&attn).len()
    );
    println!(
        "needs_attention re-fire (loop guard) → {} fire(s)",
        engine.evaluate(&attn).len()
    );

    // 3. A storm of artifact events collapses to one fire (throttle).
    let mut artifact_fires = 0usize;
    for i in 0u64..10 {
        let ev = Event::new(
            EventKind::ArtifactReceived,
            EventSubject::artifact("sha-1"),
            T0 + 2_000 + i * 100,
        );
        if !engine.evaluate(&ev).is_empty() {
            artifact_fires += 1;
        }
    }
    println!("\n10 artifact events (throttled) → {artifact_fires} fire(s)");

    // 4. Dry-run: what would fire for a fresh CI failure, without
    //    executing or auditing.
    let ci2 = Event::new(EventKind::CiFailed, EventSubject::repo("other"), T0 + 9_000);
    let plan = engine.dry_run(&ci2);
    println!(
        "\ndry-run ci.failed (repo:other) → {} planned fire(s)",
        plan.len()
    );

    // 5. Explain: why did each rule fire or not for a config change?
    let cfg = Event::new(
        EventKind::ConfigChanged,
        EventSubject::config("theme"),
        T0 + 10_000,
    );
    println!("\nexplain config.changed:");
    for outcome in engine.explain(&cfg) {
        match outcome {
            ExplainOutcome::Fired { rule_id, action } => {
                println!("  `{rule_id}` FIRED → {action:?}");
            }
            ExplainOutcome::DidNotFire { rule_id, reason } => {
                println!("  `{rule_id}` did not fire: {reason}");
            }
        }
    }

    // 6. The audit log recorded every real fire (not the dry-run).
    let recent = store.recent_events(64)?;
    let rule_fires = recent.iter().filter(|e| e.kind == "rule.fired").count();
    println!("\naudit log: {rule_fires} rule.fired row(s)");

    Ok(())
}
