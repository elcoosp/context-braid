//! The M151 fan-out runner benches (`docs/milestones/M151.md`, INV-16):
//! the plan + dispatch + fold path stays fast for a full 16-target
//! fan-out so the live aggregate stays interactive. Compile+run in CI
//! (`cargo test --workspace --benches`).

use braid_daemon::fanout::{FanoutRunner, MockFanoutComposer};
use braid_model::fanout::{FanoutRequest, FanoutTarget, plan_fanout};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

/// A 16-target plan (the INV-13 cap — the worst case the runner drives).
fn fat_plan() -> braid_model::fanout::FanoutPlan {
    let request = FanoutRequest {
        pack: "context pack body\n".repeat(64),
        adaptation: Some("Variant for {platform}".to_string()),
        targets: (0..16)
            .map(|index| FanoutTarget {
                session_id: format!("session:s{index}@zai"),
                platform: "zai".to_string(),
            })
            .collect(),
        stagger_ms: 250,
        over_limit_confirmed: true,
    };
    plan_fanout(&request, 1_760_000_000_000).expect("the confirmed plan plans")
}

fn bench_fanout_run_and_fold(c: &mut Criterion) {
    let plan = fat_plan();
    c.bench_function("fanout_run_16_targets", |b| {
        b.iter(|| {
            let runner = FanoutRunner::new();
            let mut sink = MockFanoutComposer::new();
            let report = runner.run(black_box(&plan), &mut sink).expect("run");
            let aggregate = runner.aggregate(black_box(&plan)).expect("fold");
            black_box((report.delivered.len(), aggregate.delivered));
        });
    });
}

criterion_group!(benches, bench_fanout_run_and_fold);
criterion_main!(benches);
