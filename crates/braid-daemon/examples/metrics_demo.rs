//! Metrics demo (M17, `docs/milestones/M17.md`): records a synthetic
//! workload into the in-process registry, prints the same table `braid
//! stats` renders, and runs the M17 T3 budget assertion ("snapshot rebuild
//! p95 < 30 ms").
//!
//! Run with: `cargo run -p braid-daemon --example metrics_demo`.

use braid_daemon::metrics::{
    AX_CALL_MS, GIT_STATUS_MS, IPC_LATENCY_MS, MetricsGetResult, MetricsRegistry,
    SNAPSHOT_REBUILD_MS, budget, set_global,
};
use std::sync::Arc;
use std::time::Duration;

fn main() -> anyhow::Result<()> {
    let registry = Arc::new(MetricsRegistry::new());
    // Make this instance the process-wide registry, exactly as the daemon
    // does — the demo's records and the exported snapshot are the same data.
    set_global(Arc::clone(&registry));

    // Synthetic workload mirroring the daemon's instrumented paths: per-method
    // IPC latencies, snapshot rebuilds, per-repo git status times.
    for index in 0..500_u32 {
        registry.record_duration_ms(
            IPC_LATENCY_MS,
            &[("method", "dashboard.get")],
            f64::from(index % 40) / 10.0 + 0.4,
        );
        registry.record_duration_ms(
            IPC_LATENCY_MS,
            &[("method", "tab.sync")],
            f64::from(index % 7) / 10.0 + 0.2,
        );
        registry.record_duration_ms(SNAPSHOT_REBUILD_MS, &[], f64::from(index % 25) / 10.0 + 1.0);
        registry.record_duration_ms(
            GIT_STATUS_MS,
            &[("repo", "context-braid")],
            f64::from(index % 60) / 10.0 + 2.0,
        );
        registry.record_duration_ms(AX_CALL_MS, &[], f64::from(index % 12) / 10.0 + 0.5);
    }
    // A3 misuse demo: names outside the closed catalogue are rejected into
    // `metrics.rejected`, never recorded.
    registry.record_duration_ms("user.title", &[], 1.0);

    let MetricsGetResult { metrics, .. } = registry.snapshot();
    println!("braid metrics (M17 demo — in-process registry, no exporter):");
    for sample in &metrics {
        let labels = sample
            .labels
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join(",");
        let label_text = if labels.is_empty() {
            String::new()
        } else {
            format!("{{{labels}}}")
        };
        match sample.kind.as_str() {
            "counter" | "gauge" => println!(
                "  {:<22}{} {} = {}",
                sample.name,
                label_text,
                sample.kind,
                sample.value.unwrap_or_default()
            ),
            _ => println!(
                "  {:<22}{} count={} p50={:.2}ms p95={:.2}ms p99={:.2}ms max={:.2}ms",
                sample.name,
                label_text,
                sample.count.unwrap_or_default(),
                sample.p50_ms.unwrap_or_default(),
                sample.p95_ms.unwrap_or_default(),
                sample.p99_ms.unwrap_or_default(),
                sample.max_ms.unwrap_or_default()
            ),
        }
    }

    // M17 T3: budget assertions usable in tests.
    let p95 = budget::assert_p95_under_ms(
        &registry,
        SNAPSHOT_REBUILD_MS,
        budget::SNAPSHOT_REBUILD_P95_BUDGET_MS,
    )?;
    println!(
        "budget ok: snapshot.rebuild_ms p95 {p95:.2} ms < {} ms (M17 T3)",
        budget::SNAPSHOT_REBUILD_P95_BUDGET_MS
    );
    println!(
        "process gauges: rss {:?} bytes, open fds {:?} (platform-honest: absent when unreadable)",
        braid_daemon::metrics::process::rss_bytes(),
        braid_daemon::metrics::process::open_fds()
    );
    std::thread::sleep(Duration::from_millis(1));
    Ok(())
}
