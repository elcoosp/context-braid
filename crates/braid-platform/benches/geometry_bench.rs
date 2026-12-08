//! M65 bench (`docs/milestones/M65.md`): the occlusion-suppression hot path
//! — every notification decision runs one `decide_suppression`, and the
//! exact union sweep must stay flat as recorded stacks grow (INV-16:
//! budgets are code). Runs with
//! `cargo test -p braid-platform --bench geometry_bench`.

use braid_model::WindowBounds;
use braid_platform::geometry::DisplayTopology;
use braid_platform::occlusion::{ScreenWindowRect, decide_suppression};
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use std::hint::black_box;

fn recorded_stack(size: usize) -> (Vec<ScreenWindowRect>, WindowBounds) {
    let mut stack = Vec::with_capacity(size + 1);
    for i in 0..size {
        stack.push(ScreenWindowRect {
            owner_low: if i % 3 == 0 {
                "finder".into()
            } else {
                "preview".into()
            },
            left: f64::from(u8::try_from(i % 8).unwrap_or(0)) * 400.0,
            top: f64::from(u8::try_from(i / 8).unwrap_or(0)) * 300.0,
            width: 380.0,
            height: 280.0,
        });
    }
    let target = WindowBounds {
        left: 100.0,
        top: 50.0,
        width: 1200.0,
        height: 800.0,
    };
    stack.push(ScreenWindowRect {
        owner_low: "brave browser".into(),
        left: 100.0,
        top: 50.0,
        width: 1200.0,
        height: 800.0,
    });
    (stack, target)
}

fn bench_suppression_by_stack_size(c: &mut Criterion) {
    let mut group = c.benchmark_group("decide_suppression/union-sweep");
    for size in [4, 16, 64] {
        group.bench_with_input(format!("stack-{size}"), &size, |b, &size| {
            b.iter_batched(
                || recorded_stack(size),
                |(stack, target)| {
                    black_box(decide_suppression(
                        black_box(&stack),
                        black_box(&DisplayTopology::default()),
                        black_box("brave"),
                        black_box(Some(target)),
                    ))
                },
                BatchSize::SmallInput,
            );
        });
    }
    group.finish();
}

criterion_group!(bench_geometry, bench_suppression_by_stack_size);
criterion_main!(bench_geometry);
