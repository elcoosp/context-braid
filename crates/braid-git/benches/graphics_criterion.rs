//! M109 graphics-service benchmark (`docs/milestones/M109.md` A2: the
//! "< 3 ms per chart" render budget at both densities plus the INV-02
//! cache-hit short-circuit) — INV-16: budgets are code.

use braid_git::graphics::{ChartRequest, ChartScale, ChartTheme, GraphicsService, TinySkiaCharts};
use criterion::{BatchSize, BenchmarkId, Criterion, criterion_group, criterion_main};
use std::cell::Cell;
use std::hint::black_box;
use tempfile::TempDir;

fn counts(seed: u64) -> Vec<u32> {
    (0..30_u32)
        .map(|day| u32::try_from((seed + u64::from(day) * 7) % 23).unwrap_or(0))
        .collect()
}

fn bench_render(c: &mut Criterion) {
    let Some(dir) = TempDir::new().ok() else {
        return;
    };
    let service = TinySkiaCharts::with_cache(dir.path().to_path_buf(), u64::MAX);
    let seed = Cell::new(0_u64);

    let mut group = c.benchmark_group("graphics_render");
    for (scale, name) in [(ChartScale::OneX, "1x"), (ChartScale::TwoX, "2x")] {
        group.bench_with_input(BenchmarkId::new("cold", name), &scale, |b, &scale| {
            // Each iteration gets a fresh content signature so the cold
            // path (render + encode + cache write) actually runs.
            b.iter_batched(
                || {
                    let next = seed.get().wrapping_add(1);
                    seed.set(next);
                    ChartRequest {
                        theme: ChartTheme::Light,
                        scale,
                        ..ChartRequest::new(
                            "/bench/repo",
                            "bench-repo",
                            counts(next),
                            (10, 132, 255),
                        )
                    }
                },
                |req| {
                    service
                        .render_velocity_chart(&req)
                        .map_or(0_usize, |render| black_box(render.png_bytes.len()))
                },
                BatchSize::SmallInput,
            );
        });
    }
    group.finish();
}

fn bench_cache_hit(c: &mut Criterion) {
    let Some(dir) = TempDir::new().ok() else {
        return;
    };
    let service = TinySkiaCharts::with_cache(dir.path().to_path_buf(), u64::MAX);
    let req = ChartRequest::new("/bench/repo", "bench-repo", counts(42), (10, 132, 255));
    let _ = service.render_velocity_chart(&req);
    c.bench_function("graphics_render/hot_cache_hit", |b| {
        b.iter(|| {
            service
                .render_velocity_chart(&req)
                .is_some_and(|render| black_box(render).cache_hit)
        });
    });
}

criterion_group!(graphics_benches, bench_render, bench_cache_hit);
criterion_main!(graphics_benches);
