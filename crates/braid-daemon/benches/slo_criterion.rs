//! SLO fold benchmark (M165, `docs/milestones/M165.md` T1): the cost of
//! folding the four reliability objectives from a full-catalogue
//! `metrics.get` snapshot plus a crash-report window — the work `braid stats
//! --slo` performs per listing. The fold must stay far below a stat call's
//! own socket round trip (milliseconds), so the budget is 1 ms per fold at
//! the catalogue's label-set cap (INV-13: 256 label sets per labeled metric).
//! Runs with `cargo test -p braid-daemon --benches`.

use braid_daemon::metrics::{NOTIFY_APP_DELIVERY, NOTIFY_HELPER_FALLBACK};
use braid_daemon::slo::{CLIENT_RECONNECT_MS, FOCUS_OUTCOME, SloInputs, fold};
use braid_proto::v2::{MetricSample, MetricsGetResult};
use std::hint::black_box;
use std::time::Instant;

/// A snapshot at the label-set cap: every labelled series the catalogue
/// allows, plus the three SLO inputs.
fn snapshot_at_cap() -> MetricsGetResult {
    let mut metrics = Vec::new();
    for index in 0..braid_daemon::metrics::registry::MAX_LABEL_SETS {
        metrics.push(MetricSample {
            name: FOCUS_OUTCOME.to_string(),
            labels: [("outcome".to_string(), format!("outcome-{index}"))].into(),
            kind: "counter".into(),
            value: Some(u64::try_from(index).unwrap_or(u64::MAX)),
            count: None,
            sum_ms: None,
            p50_ms: None,
            p95_ms: None,
            p99_ms: None,
            max_ms: None,
        });
    }
    for (name, value) in [
        (NOTIFY_APP_DELIVERY, 900),
        (NOTIFY_HELPER_FALLBACK, 99),
        (braid_daemon::slo::NOTIFY_DELIVERY_FAILED, 1),
    ] {
        metrics.push(MetricSample {
            name: name.to_string(),
            labels: std::collections::BTreeMap::default(),
            kind: "counter".into(),
            value: Some(value),
            count: None,
            sum_ms: None,
            p50_ms: None,
            p95_ms: None,
            p99_ms: None,
            max_ms: None,
        });
    }
    metrics.push(MetricSample {
        name: CLIENT_RECONNECT_MS.to_string(),
        labels: std::collections::BTreeMap::default(),
        kind: "histogram".into(),
        value: None,
        count: Some(10_000),
        sum_ms: Some(1_250_000.0),
        p50_ms: Some(40.0),
        p95_ms: Some(310.0),
        p99_ms: Some(900.0),
        max_ms: Some(2_400.0),
    });
    MetricsGetResult {
        metrics,
        safe_mode: false,
    }
}

fn main() -> anyhow::Result<()> {
    println!("== braid SLO fold bench (M165) ==");
    let inputs = SloInputs {
        metrics: snapshot_at_cap(),
        // 500 reports inside one day: the window folds one crash day.
        crash_report_ms: (0..500).map(|index| 1_700_000_000_000 + index).collect(),
        now_ms: 1_700_000_000_000 + 86_400_000,
    };
    // Warm-up, then the steady-state cost of one listing.
    for _ in 0..50 {
        let _ = black_box(fold(black_box(&inputs)));
    }
    let folds = 2_000_u32;
    let started = Instant::now();
    for _ in 0..folds {
        let status = fold(black_box(&inputs));
        black_box(&status);
    }
    let elapsed = started.elapsed();
    let per_fold_us = elapsed.as_micros() / u128::from(folds);
    println!(
        "fold: {folds} folds in {} µs ({per_fold_us} µs/fold, budget ≤ 1_000 µs/fold)",
        elapsed.as_micros()
    );
    assert!(
        per_fold_us <= 1_000,
        "M165 T1: the SLO fold costs {per_fold_us} µs, over the 1 ms listing budget"
    );
    let status = fold(&inputs);
    assert_eq!(status.len(), 4);
    // One crash day in 30 is 96.7 %: below the 99.9 % target, so the
    // verdict is an honest miss (500 same-day reports are one crash day).
    assert_eq!(status[0].verdict, braid_daemon::slo::SloVerdict::Missed);
    assert_eq!(status[3].verdict, braid_daemon::slo::SloVerdict::Met);
    Ok(())
}
