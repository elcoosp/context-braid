//! Reliability SLO demo (M165, `docs/milestones/M165.md`): records a small
//! synthetic workload into the process-wide registry — focus outcomes,
//! notification deliveries and a few reconnect observations — then folds the
//! four objectives the way `braid stats --slo` does and prints the table.
//!
//! Run with: `cargo run -p braid-daemon --example slo_demo`.

use braid_daemon::metrics::{
    MetricsRegistry, NOTIFY_APP_DELIVERY, NOTIFY_HELPER_FALLBACK, increment, set_global,
};
use braid_daemon::slo::{
    FOCUS_OUTCOME, NOTIFY_DELIVERY_FAILED, OUTCOME_FAILED, OUTCOME_SUCCEEDED, RECONNECTS,
    SloInputs, crash_days_in_window, fold,
};
use braid_proto::v2::ClientRole;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn main() -> anyhow::Result<()> {
    set_global(Arc::new(MetricsRegistry::new()));

    // A thousand focus outcomes with one refusal (99.9 % — met).
    increment(FOCUS_OUTCOME, &[("outcome", OUTCOME_SUCCEEDED)], 999);
    increment(FOCUS_OUTCOME, &[("outcome", OUTCOME_FAILED)], 1);
    // 1_000 notifications: 700 over the app channel, 299 over the helper,
    // one undeliverable (99.9 % — met).
    increment(NOTIFY_APP_DELIVERY, &[], 700);
    increment(NOTIFY_HELPER_FALLBACK, &[], 299);
    increment(NOTIFY_DELIVERY_FAILED, &[], 1);
    // Ten reconnects through the real tracker: the app role drops and
    // re-handshakes between 40 ms and 400 ms later (p95 < 3 s — met).
    for step in 1_u64..=10 {
        let dropped = Instant::now();
        RECONNECTS.note_drop(ClientRole::App, dropped);
        let _ = RECONNECTS.note_reopen(ClientRole::App, dropped + Duration::from_millis(40 * step));
    }

    let snapshot = braid_daemon::metrics::global().snapshot();
    let now_ms = 1_700_000_000_000_i64;
    // Two crash reports on the same day collapse into one crash day.
    let reports = vec![now_ms - 3_600_000, now_ms - 3_600_001];
    println!(
        "crash days in the 30-day window: {:?}",
        crash_days_in_window(&reports, now_ms)
    );
    for slo in fold(&SloInputs {
        metrics: snapshot,
        crash_report_ms: reports,
        now_ms,
    }) {
        println!(
            "[{:>7}] {:<24} {} — {} ({})",
            slo.verdict.as_str(),
            slo.id,
            slo.target,
            if slo.measured.is_empty() {
                "no data yet".to_string()
            } else {
                slo.measured.clone()
            },
            slo.remedy
        );
    }
    Ok(())
}
