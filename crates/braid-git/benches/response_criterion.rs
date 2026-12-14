//! M148 (`docs/milestones/M148.md`) — the response seam's hot path:
//! bounded JSON parse + path-hint normalization + fence planning for a
//! 64-block response document (INV-16).

#![forbid(unsafe_code)]

use braid_git::response::{ResponseBlock, ResponseBlockKind, parse_blocks_json, plan_patch_text};
use criterion::{Criterion, criterion_group, criterion_main};
use std::fmt::Write as _;
use std::hint::black_box;

fn blocks_document(blocks: usize) -> String {
    let mut doc = String::from("[");
    for index in 0..blocks {
        if index > 0 {
            doc.push(',');
        }
        let _ = write!(
            doc,
            "{{\"kind\":\"code\",\"language\":\"rust\",\"path_hint\":\"src/mod_{index}.rs\",\"text\":\"pub fn item{index}() {{}}\\n\"}}"
        );
    }
    doc.push(']');
    doc
}

fn bench_response_plan(c: &mut Criterion) {
    let json = blocks_document(64);
    c.bench_function("m148_response_parse_plan_64_blocks", |b| {
        b.iter(|| {
            let parsed = parse_blocks_json(black_box(&json));
            let blocks: Vec<ResponseBlock> = parsed.unwrap_or_default();
            let plan = plan_patch_text(black_box(&blocks));
            black_box(plan.applied_blocks)
        });
    });
}

fn bench_command_skip(c: &mut Criterion) {
    let doc = r#"[{"kind":"command","language":"bash","text":"cargo test"}]"#;
    c.bench_function("m148_response_command_skip", |b| {
        b.iter(|| {
            let parsed = parse_blocks_json(black_box(doc));
            let blocks: Vec<ResponseBlock> = parsed.unwrap_or_default();
            let _ = ResponseBlockKind::Code;
            black_box(plan_patch_text(black_box(&blocks)).skipped_commands)
        });
    });
}

criterion_group!(benches, bench_response_plan, bench_command_skip);
criterion_main!(benches);
