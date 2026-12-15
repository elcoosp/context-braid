//! The M149 prompt-library benches (`docs/milestones/M149.md`, INV-16):
//! the scan + render hot path must stay fast and bounded so the CLI's
//! `list`/`render` stay interactive while every read rescans the folder
//! (the folder is the source of truth). The bench is compile+run in CI
//! (`cargo test --workspace --benches`).

use braid_store::prompt_library::{PromptDocument, PromptVars, init_folder, render, scan_library};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::path::Path;

/// Builds a realistic library: the four starters plus 246 generated
/// documents (250 files, each ~2 KiB — the T1 shape of a curated
/// library).
fn build_library(root: &Path) {
    init_folder(root).expect("the starters initialize");
    for index in 0..246 {
        let markdown = format!(
            "---\nname: prompt-{index:03}\ndescription: Generated prompt {index} for the scan bench\nscope: repo\ntags: bench, generated\n---\nReview `{{{{repo}}}}` branch `{{{{branch}}}}` with the diff below.\n\n{{{{diff}}}}\n\nLine padding {index}: {}\n",
            "detail ".repeat(24)
        );
        std::fs::write(root.join(format!("prompt-{index:03}.md")), markdown)
            .expect("the bench document writes");
    }
}

fn bench_scan_library(c: &mut Criterion) {
    let dir = tempfile::tempdir().expect("tempdir");
    build_library(dir.path());
    c.bench_function("prompt_library_scan_250_files", |b| {
        b.iter(|| {
            let scan = scan_library(black_box(dir.path())).expect("scan");
            black_box(scan.documents.len());
        });
    });
}

fn bench_render_prompt(c: &mut Criterion) {
    let dir = tempfile::tempdir().expect("tempdir");
    init_folder(dir.path()).expect("starters");
    let scan = scan_library(dir.path()).expect("scan");
    let review = scan
        .documents
        .iter()
        .find(|document| document.frontmatter.name == "code-review")
        .expect("the code-review starter");
    let vars = PromptVars {
        repo: Some("acme/widgets".to_string()),
        branch: Some("copilot/fix-42".to_string()),
        diff: Some("-old\n+new\n".repeat(64)),
        failing_tests: Some("tests::network".to_string()),
        selection: None,
    };
    c.bench_function("prompt_library_render_starter", |b| {
        b.iter(|| {
            let out = render(
                black_box(<&PromptDocument>::clone(&review)),
                black_box(&vars),
            );
            black_box(out.text.len());
        });
    });
}

criterion_group!(benches, bench_scan_library, bench_render_prompt);
criterion_main!(benches);
