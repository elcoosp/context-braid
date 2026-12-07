//! `xtask chaos`/`asp_criterion` — timing benches for the ASP pipeline
//! (`docs/milestones/M54.md`): the per-report cost of routing a report
//! through the registry actor, including the TTL sweep at the session cap
//! and the rate-budget check. The hook path runs once per agent event on
//! the user's machine, so its cost must stay trivial (INV-16).

use braid_daemon::asp::{ASP_MAX_SESSIONS, AspRegistry};
use braid_proto::v2::{AspReportParams, AspState};
use criterion::{Criterion, criterion_group, criterion_main};

/// A report payload; `session` varies so upserts create fresh sessions.
fn report(session: usize) -> AspReportParams {
    AspReportParams {
        state: AspState::Working,
        agent: "claude-code".to_string(),
        session_id: format!("bench-session-{session}"),
        repo: None,
        cwd: None,
        title: Some("refactor auth module".to_string()),
        progress: None,
        url: None,
        branch: None,
        focused: None,
    }
}

fn bench_asp_report(group: &mut Criterion) {
    let mut group = group.benchmark_group("asp_report");
    group.throughput(criterion::Throughput::Elements(1));

    // Steady-state cost on a full store: every session is capped by the
    // INV-13 limit, so this is the worst-case per-report cost the daemon can
    // ever pay (integer map ops + one sweep + one tab synthesis).
    group.bench_function("apply_report/full_store", |b| {
        let mut registry = AspRegistry::new();
        for index in 0..ASP_MAX_SESSIONS {
            let _ = registry.apply_report(
                &report(index),
                Some(std::path::Path::new("/repos/alpharepo")),
                None,
                Some(1),
                u64::try_from(index).unwrap_or(0),
            );
        }
        // The budget refilled long before this runs (256 s at 10/s ≥ 30).
        let now = u64::from(u16::try_from(ASP_MAX_SESSIONS).unwrap_or(u16::MAX));
        b.iter(|| {
            let _ = registry.apply_report(
                &report(ASP_MAX_SESSIONS),
                Some(std::path::Path::new("/repos/alpharepo")),
                None,
                Some(1),
                now,
            );
        });
    });

    // The rate-limited path: bounds + budget refusal, no store mutation —
    // the cost a runaway reporter forces on the daemon per refused report.
    group.bench_function("apply_report/rate_limited", |b| {
        let mut registry = AspRegistry::new();
        let cap = u32::from(u16::try_from(ASP_MAX_SESSIONS).unwrap_or(u16::MAX));
        for index in 0..cap {
            let _ = registry.apply_report(
                &report(index as usize),
                None,
                None,
                Some(1),
                u64::from(index),
            );
        }
        let now = u64::from(cap);
        b.iter(|| {
            let _ = registry.apply_report(&report(0), None, None, Some(1), now);
        });
    });

    // The sweep pass the prune path pays with a full store.
    group.bench_function("sweep/full_store", |b| {
        let mut registry = AspRegistry::new();
        for index in 0..ASP_MAX_SESSIONS {
            let _ = registry.apply_report(
                &report(index),
                None,
                None,
                Some(1),
                u64::from(u16::try_from(index).unwrap_or(u16::MAX)),
            );
        }
        b.iter(|| {
            let _ =
                registry.sweep(u64::from(u16::try_from(ASP_MAX_SESSIONS).unwrap_or(u16::MAX)) + 1);
        });
    });

    group.finish();
}

criterion_group!(benches, bench_asp_report);
criterion_main!(benches);
