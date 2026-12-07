//! M27 T1 / M35 (`docs/milestones/M35.md`): timing benches for the
//! registry-driven hot paths — platform detection runs on every
//! notification poll and tab event, so the lookup must stay flat and cheap
//! (INV-16: budgets are code).

use braid_platform::notify::detect_platform_label;
use braid_platform::platform_registry::{
    BROWSERS, PLATFORMS, browser_bundle_id, browser_for_ua, platform_for_host,
};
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

    // M46 T3 (`docs/milestones/M46.md`): the activation bundle lookup runs
    // on every focus command, and the brand/UA detection on every tab sync;
    // both must stay flat as the browser enumeration grows.
    c.bench_function("browser_bundle_id/focus-targets", |b| {
        b.iter(|| {
            for browser in ["chrome", "arc", "vivaldi", "opera", "zen", "unknown"] {
                black_box(browser_bundle_id(black_box(browser)));
            }
        });
    });
    c.bench_function("browser_for_ua/brand-then-token", |b| {
        let edge_brands = ["Not_A Brand", "Microsoft Edge", "Chromium"];
        b.iter(|| {
            black_box(browser_for_ua(
                black_box(
                    "Mozilla/5.0 (Macintosh) AppleWebKit/537.36 Chrome/120 Safari/537.36 Edg/120",
                ),
                black_box(&edge_brands),
            ));
            black_box(browser_for_ua(
                black_box("Mozilla/5.0 Vivaldi/6.0"),
                black_box(&[]),
            ));
            black_box(BROWSERS.len());
        });
    });
}

criterion_group!(benches, bench_platform_lookup);
criterion_main!(benches);
