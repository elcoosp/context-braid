//! The M150 hand-off builder benches (`docs/milestones/M150.md`, INV-16):
//! the build hot path must stay fast and bounded even for a fat request
//! (many decisions, questions, files and a large diff), so the CLI's
//! `--manifest` preview is interactive. The bench is compile+run in CI
//! (`cargo test --workspace --benches`); M155 records the streaming
//! budgets in `perf/budgets.toml`.

use braid_store::handoff::{
    DefaultHandoffBuilder, HandoffLimits, HandoffPackBuilder, HandoffRequest,
};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

/// A realistic request: one goal, 40 decisions, 30 open questions, 50
/// relevant files and a 20 KiB diff (the shape of a real hand-off).
fn fat_request() -> HandoffRequest {
    let mut request = HandoffRequest::new("continue the streaming refactor off the write lock");
    request.decisions = (0..40)
        .map(|n| format!("decision #{n}: keep the snapshot store warm"))
        .collect();
    request.open_questions = (0..30).map(|n| format!("open question #{n}")).collect();
    request.relevant_files = (0..50)
        .map(|n| format!("crates/braid-store/src/file_{n:02}.rs"))
        .collect();
    let diff_line = "@@ -1,1 +1,1 @@\n-old\n+new\n";
    request.current_diff = Some(diff_line.repeat(800));
    request
}

fn bench_handoff_build(c: &mut Criterion) {
    let builder = DefaultHandoffBuilder::new(HandoffLimits::default());
    let request = fat_request();
    c.bench_function("handoff_build_fat", |b| {
        b.iter(|| {
            if let Ok(pack) = builder.build(black_box(&request)) {
                black_box(&pack.bytes);
                black_box(&pack.manifest.sha256);
            }
        });
    });
}

criterion_group!(handoff_benches, bench_handoff_build);
criterion_main!(handoff_benches);
