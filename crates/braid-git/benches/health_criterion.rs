//! M85 (`docs/milestones/M85.md`): the scanner hot path (INV-16, A2
//! "bounded") — the rule set + entropy run over a realistic changed-
//! content corpus, plus the artifact-body bound. A bench never panics
//! (workspace lints deny `expect`/`panic!`) and skips measurement silently
//! if setup fails.

use braid_git::health::{ScanOptions, scan_text};
use criterion::{Criterion, criterion_group, criterion_main};
use std::fmt::Write as _;

/// A realistic mixed corpus: mostly code and prose, with a planted secret
/// every 25 lines (the ratio a review queue sees in practice).
fn corpus() -> String {
    let mut text = String::with_capacity(256 * 1024);
    for index in 0..2_000_usize {
        if index % 25 == 0 {
            writeln!(text, "line {index}: aws_key = \"AKIAQ2FBA3VNYFGXB4AH\"").ok();
        } else if index % 3 == 0 {
            writeln!(
                text,
                "    let value_{index} = compute(batch_{index}, threshold) + margin;"
            )
            .ok();
        } else {
            writeln!(
                text,
                "// line {index}: the retry policy rides the shared helper module"
            )
            .ok();
        }
    }
    text
}

fn bench_health_scan(c: &mut Criterion) {
    let text = corpus();
    let lines = text.lines().count();
    c.bench_function("m85_scan_2k_lines", |b| {
        b.iter(|| {
            let report = scan_text(&text, "fixture.diff", &ScanOptions::default());
            !report.findings.is_empty()
        });
    });
    println!("m85 fixture: {lines} lines, {} bytes", text.len());
}

criterion_group!(benches, bench_health_scan);
criterion_main!(benches);
