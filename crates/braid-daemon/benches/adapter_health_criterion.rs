//! Criterion bench for the M37 health-aware sync path
//! (`docs/milestones/M37.md` T4): `process_sync_tabs` over tabs that carry
//! `adapter_health` verdicts, half of them blind so the per-adapter
//! blind-time streak bookkeeping runs on every sync. Runs with
//! `cargo bench -p braid-daemon --bench adapter_health_criterion`.

use braid_daemon::{DaemonState, process_sync_tabs};
use braid_model::BraidConfig;
use braid_model::domain::{AdapterHealth, AdapterHealthState, AgentStatus, TabContextPayload};
use braid_platform::FakePlatform;
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use tokio::sync::broadcast;

const T0: u64 = 1_760_000_000_000;

fn health_for(state: AdapterHealthState, adapter: &str) -> AdapterHealth {
    AdapterHealth {
        state,
        adapter_id: adapter.into(),
        failed_checks: match state {
            AdapterHealthState::Ok => Vec::new(),
            _ => vec!["prompt-bubble".into()],
        },
    }
}

fn synthetic_tabs(count: usize, now: u64) -> Vec<TabContextPayload> {
    (0..count)
        .map(|i| {
            // Even tabs stay blind (streak accumulates), odd tabs are healthy
            // so the reset path runs too.
            let state = if i % 2 == 0 {
                AdapterHealthState::Blind
            } else {
                AdapterHealthState::Ok
            };
            let adapter = if i % 4 == 0 { "zai" } else { "gemini" };
            TabContextPayload {
                browser: "chrome".into(),
                window_id: i64::try_from(i % 9).unwrap_or(0),
                tab_id: i64::try_from(i).unwrap_or(0),
                opener_tab_id: None,
                incognito: false,
                url: format!("https://chat.example.com/c/task-{i}"),
                title: format!("Build repo-{} — implement feature", i % 25),
                context_snippet: format!("Path: /repos/repo-{} — diff applied", i % 25),
                status: if i % 4 == 0 {
                    AgentStatus::Working
                } else {
                    AgentStatus::Idle
                },
                is_focused: i == 0,
                window_bounds: None,
                updated_at_ms: now,
                adapter_health: Some(health_for(state, adapter)),
                task: None,
                tty: None,
                branch: None,
                conversation_id: None,
                remote_host: None,
            }
        })
        .collect()
}

fn bench_health_aware_sync(c: &mut Criterion) {
    let mut group = c.benchmark_group("m37_sync_adapter_health");
    for tabs in [8usize, 50, 200] {
        group.throughput(criterion::Throughput::Elements(
            u64::try_from(tabs).unwrap_or(1),
        ));
        group.bench_with_input(format!("tabs_{tabs}"), &tabs, |b, &count| {
            b.iter_batched(
                || {
                    let fake = FakePlatform::new();
                    fake.clock.set_millis(T0);
                    let handles = fake.handles();
                    let (push_tx, _) = broadcast::channel(64);
                    let state = DaemonState::new(BraidConfig::default(), push_tx, handles);
                    (state, synthetic_tabs(count, T0))
                },
                |(mut state, tabs)| {
                    // Two consecutive bursts: the second one accumulates blind
                    // time per adapter (the streak code path).
                    process_sync_tabs(
                        black_box(&mut state),
                        black_box(tabs.clone()),
                        braid_daemon::session::DEFAULT_PROFILE,
                    );
                    process_sync_tabs(
                        black_box(&mut state),
                        black_box(tabs),
                        braid_daemon::session::DEFAULT_PROFILE,
                    );
                },
                criterion::BatchSize::SmallInput,
            );
        });
    }
    group.finish();
}

criterion_group!(benches, bench_health_aware_sync);
criterion_main!(benches);
