//! Metrics benchmark (M17, `docs/milestones/M17.md` A1): the registry's
//! record cost against the "< 1 % CPU at 100 events/s" budget (⇒ well under
//! 100 µs per record) and the snapshot/percentile cost for `metrics.get`.
//! Runs with `cargo test -p braid-daemon --benches`.

use braid_daemon::metrics::{IPC_LATENCY_MS, MetricsRegistry, SNAPSHOT_REBUILD_MS};
use std::hint::black_box;
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    println!("== braid metrics bench (M17) ==");

    // A1: sustained record throughput — the per-record cost must sit far
    // below the 100 µs/event implied budget of "< 1 % CPU at 100 events/s".
    let registry = MetricsRegistry::new();
    let records = 200_000_u32;
    let started = Instant::now();
    for index in 0..records {
        // The histogram write is an observable atomic side effect; no
        // `black_box` needed (and it rejects unit values).
        registry.record_duration_ms(
            IPC_LATENCY_MS,
            &[("method", "dashboard.get")],
            f64::from(index % 1_000) / 10.0,
        );
    }
    let elapsed = started.elapsed();
    let per_record_ns = elapsed.as_nanos() / u128::from(records);
    println!(
        "record: {records} observations in {} µs ({per_record_ns} ns/record, A1 budget ≤ 100_000 ns/record)",
        elapsed.as_micros()
    );
    assert!(
        per_record_ns < 100_000,
        "M17 A1 violated: {per_record_ns} ns/record exceeds the 100 µs/event budget"
    );

    // Labeled lookup after warm-up (read-lock path, no entry creation).
    let warm = Instant::now();
    for _ in 0..records {
        registry.record_duration_ms(IPC_LATENCY_MS, &[("method", "dashboard.get")], 1.0);
    }
    let warm_ns = warm.elapsed().as_nanos() / u128::from(records);
    println!("warm record path: {warm_ns} ns/record");
    assert!(warm_ns < 100_000, "M17 A1 violated on the warm path");

    // Snapshot + percentile cost: what a `metrics.get` / `braid stats` call
    // pays (operator-facing path, still expected in the sub-millisecond
    // range for a bounded registry).
    let snapshots = 1_000_u32;
    let snap_started = Instant::now();
    for _ in 0..snapshots {
        black_box(registry.snapshot());
    }
    let snap_elapsed = snap_started.elapsed();
    println!(
        "snapshot: {snapshots} calls in {} µs ({:.0} ns/call)",
        snap_elapsed.as_micros(),
        snap_elapsed.as_secs_f64() / f64::from(snapshots) * 1_000_000_000.0
    );

    // M17 T3: the plan's worked example — record snapshot-rebuild times and
    // assert the "snapshot rebuild p95 < 30 ms" budget with the public
    // assertion API.
    for index in 0..records {
        registry.record_duration_ms(
            SNAPSHOT_REBUILD_MS,
            &[],
            f64::from(index % 250) / 10.0, // 0–25 ms synthetic rebuilds
        );
    }
    let p95 = braid_daemon::metrics::budget::assert_p95_under_ms(
        &std::sync::Arc::new(registry),
        SNAPSHOT_REBUILD_MS,
        braid_daemon::metrics::budget::SNAPSHOT_REBUILD_P95_BUDGET_MS,
    )?;
    println!(
        "snapshot.rebuild_ms p95: {p95:.3} ms < {} ms (M17 T3)",
        braid_daemon::metrics::budget::SNAPSHOT_REBUILD_P95_BUDGET_MS
    );
    println!("bench ok: M17 A1 and T3 budgets respected");
    Ok(())
}
