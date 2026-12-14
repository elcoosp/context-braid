//! M143 (`docs/milestones/M143.md`) — the publish pipeline's draft
//! assembly hot path: the provenance footer and the signing probe ride
//! every publish (INV-16). A bench never panics (workspace lints deny
//! `expect`/`panic!`).

use braid_git::publish::{PublishOptions, provenance_footer};
use criterion::{Criterion, criterion_group, criterion_main};
use std::path::PathBuf;

fn bench_provenance_footer(c: &mut Criterion) {
    c.bench_function("m143_provenance_footer", |b| {
        b.iter(|| {
            let _ = provenance_footer("art-sha256", "sess-demo", "drop-inbox", "https://x/pull/7");
        });
    });
}

fn bench_options_assembly(c: &mut Criterion) {
    let repo = PathBuf::from(".");
    c.bench_function("m143_publish_options_assembly", |b| {
        b.iter(|| PublishOptions {
            repo: &repo,
            worktree: &repo,
            branch: "braid/sess/abc",
            base_branch: "main",
            title: "feat: x",
            body: "body",
            pr_labels: Vec::new(),
            pr_assignees: Vec::new(),
            trailer: None,
            amend_message: None,
            dry_run: true,
            confirm_protected: false,
            protected_branches: Vec::new(),
            forge_ref: None,
        });
    });
}

criterion_group!(
    publish_benches,
    bench_provenance_footer,
    bench_options_assembly
);
criterion_main!(publish_benches);
