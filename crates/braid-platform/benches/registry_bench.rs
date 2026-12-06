//! M27 T1 / M35 (`docs/milestones/M35.md`): timing benches for the
//! registry-driven hot paths — platform detection runs on every
//! notification poll and tab event, so the lookup must stay flat and cheap
//! (INV-16: budgets are code).

use braid_platform::notify::detect_platform_label;
use braid_platform::platform_registry::{PLATFORMS, platform_for_host};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

fn bench_platform_lookup(c: &mut Criterion) {
    c.bench_function("platform_for_host/agent-hosts", |b| {
        b.iter(|| {
            for host in ["chat.z.ai", "gemini.google.com", "buzz.ai", "example.com"] {
                black_box(platform_for_host(black_box(host)));
            }
        });
    });

    c.bench_function("detect_platform_label/urls", |b| {
        b.iter(|| {
            for url in [
                "https://chat.z.ai/c/123",
                "https://www.google.com/search?q=test&udm=50",
                // M44 T2: the ccTLD variants ride the same aiMode rules —
                // the lookup cost must stay flat as the enumeration grows.
                "https://www.google.co.jp/search?q=test&udm=50",
                "https://buzz.ai/c/1",
            ] {
                black_box(detect_platform_label(black_box(url)));
            }
        });
    });

    c.bench_function("registry/table-scan-bound", |b| {
        b.iter(|| {
            black_box(PLATFORMS.len());
        });
    });
}

criterion_group!(benches, bench_platform_lookup);
criterion_main!(benches);
