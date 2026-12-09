//! Criterion timing bench for the M72 session registry
//! (`docs/milestones/M72.md`): observe/merge throughput, the uniform list
//! projection and the TTL sweep over a synthetic web/CLI/editor mix. Runs
//! with `cargo bench -p braid-daemon --bench session_registry_criterion`.

use braid_daemon::agent_sessions::{SessionRegistry, SessionSeed};
use braid_model::session_identity::SessionKind;
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

fn bench_registry(c: &mut Criterion) {
    let mut group = c.benchmark_group("m72_sessions");
    group.bench_function("observe_merge_over_512_sessions", |b| {
        b.iter(|| {
            let mut registry = SessionRegistry::new();
            for index in 0..512 {
                let kind = match index % 3 {
                    0 => SessionKind::Web,
                    1 => SessionKind::Cli,
                    _ => SessionKind::Editor,
                };
                let _ = black_box(registry.observe(
                    &SessionSeed {
                        kind: black_box(&kind),
                        agent_id: black_box("agent"),
                        profile: "default",
                        conversation: black_box(&format!("conv-{index}")),
                        repo: Some("repo"),
                        title: None,
                    },
                    black_box(u64::try_from(index).unwrap_or(0)),
                ));
            }
            registry
        });
    });
    group.bench_function("list_projection_over_512_sessions", |b| {
        let mut registry = SessionRegistry::new();
        for index in 0..512 {
            let kind = match index % 3 {
                0 => SessionKind::Web,
                1 => SessionKind::Cli,
                _ => SessionKind::Editor,
            };
            let _ = registry.observe(
                &SessionSeed {
                    kind: &kind,
                    agent_id: "agent",
                    profile: "default",
                    conversation: &format!("conv-{index}"),
                    repo: None,
                    title: None,
                },
                u64::try_from(index).unwrap_or(0),
            );
        }
        b.iter(|| black_box(registry.list(black_box(None), black_box(None))));
    });
    group.finish();
}

criterion_group!(benches, bench_registry);
criterion_main!(benches);
