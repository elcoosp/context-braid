//! Criterion deliver-report bench (M146, `docs/milestones/M146.md`): the
//! composer-delivery receipt path — the INV-10 field bounds and the full
//! dispatch round trip (decode → bounds → actor → bounded ledger). The
//! gate must stay negligible against the push transport. Runs with
//! `cargo bench -p braid-daemon --bench deliver_report_criterion`.

use braid_daemon::{Daemon, dispatch_ipc_message};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use braid_proto::{
    DeliverContextOutcome, DeliverOutcomeKind, IpcMessage, MAX_DELIVER_REPORT_FIELD_LEN,
    deliver_context_outcome_fields_bounded,
};
use criterion::{Criterion, criterion_group, criterion_main};
use tokio::runtime::Runtime;
use tokio::sync::broadcast;

fn bench_deliver_report(c: &mut Criterion) {
    // The INV-10 gate hot path: every report pays it before any recording.
    let outcome = DeliverContextOutcome {
        session_id: "sess-ci-fix".to_string(),
        tab_id: 11,
        kind: DeliverOutcomeKind::Delivered,
        reason: None,
    };
    c.bench_function("deliver_report/bounds_ok", |b| {
        b.iter(|| assert!(deliver_context_outcome_fields_bounded(&outcome)));
    });

    // The dispatch round trip over a running daemon: decode → bounds →
    // actor → the bounded ledger (INV-13) → the ack.
    let runtime = Runtime::new().expect("bench runtime");
    let (push_tx, _push_rx) = broadcast::channel(64);
    let fake = FakePlatform::new();
    let daemon = runtime
        .block_on(Daemon::start(
            BraidConfig::default(),
            push_tx,
            fake.handles(),
        ))
        .expect("daemon starts");
    c.bench_function("deliver_report/dispatch_round_trip", |b| {
        b.iter(|| {
            let reply = runtime
                .block_on(dispatch_ipc_message(
                    IpcMessage::DeliverContextReport {
                        browser: "chrome".to_string(),
                        profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
                        outcome: DeliverContextOutcome {
                            session_id: format!("sess-{}", std::process::id()),
                            tab_id: 42,
                            kind: DeliverOutcomeKind::Delivered,
                            reason: None,
                        },
                    },
                    &daemon.registry,
                ))
                .expect("dispatch");
            assert!(matches!(reply, IpcMessage::Ack));
        });
    });

    // The bounds rejection cost (the coded E3004 path stays O(field)).
    let oversized = DeliverContextOutcome {
        session_id: "s".repeat(MAX_DELIVER_REPORT_FIELD_LEN + 1),
        tab_id: 1,
        kind: DeliverOutcomeKind::Failed,
        reason: None,
    };
    c.bench_function("deliver_report/bounds_reject", |b| {
        b.iter(|| assert!(!deliver_context_outcome_fields_bounded(&oversized)));
    });
}

criterion_group!(benches, bench_deliver_report);
criterion_main!(benches);
