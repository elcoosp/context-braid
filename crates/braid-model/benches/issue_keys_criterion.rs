//! M80 (`docs/milestones/M80.md`): the issue-key parser is on the hot
//! path of every forge cycle (the branch/PR/commit text is re-parsed per
//! refresh) and every match decision (the branch evidence scan). The
//! bench pins both shapes against the M27 budget discipline: a branch
//! name, a commit-message-sized text and the capped flood. A bench never
//! panics (workspace lints deny `expect`/`panic!`).

use braid_model::issues::{IssueLinkConfig, issue_key_prefixes, parse_issue_keys};
use criterion::{Criterion, Throughput, criterion_group, criterion_main};

const BRANCH: &str = "feat/ABC-123-x";
const COMMIT_SUBJECT: &str = "fix: restore cart totals, closes #123, refs PROJ-7 and ABC-123";

fn bench_branch_parse(c: &mut Criterion) {
    let cfg = IssueLinkConfig::default();
    let mut group = c.benchmark_group("issue_keys_branch");
    group.throughput(Throughput::Bytes(BRANCH.len() as u64));
    group.bench_function("feat/ABC-123-x", |b| {
        b.iter(|| std::hint::black_box(parse_issue_keys(std::hint::black_box(BRANCH), &cfg)));
    });
    group.finish();
}

fn bench_commit_subject_parse(c: &mut Criterion) {
    let cfg = IssueLinkConfig::default();
    let mut group = c.benchmark_group("issue_keys_commit");
    group.throughput(Throughput::Bytes(COMMIT_SUBJECT.len() as u64));
    group.bench_function("three keys in a subject", |b| {
        b.iter(|| {
            std::hint::black_box(parse_issue_keys(std::hint::black_box(COMMIT_SUBJECT), &cfg));
        });
    });
    group.finish();
}

fn bench_prefix_extraction(c: &mut Criterion) {
    let cfg = IssueLinkConfig::default();
    let mut group = c.benchmark_group("issue_key_prefixes");
    group.throughput(Throughput::Bytes(BRANCH.len() as u64));
    group.bench_function("feat/ABC-123-x", |b| {
        b.iter(|| std::hint::black_box(issue_key_prefixes(std::hint::black_box(BRANCH), &cfg)));
    });
    group.finish();
}

fn bench_flood_is_capped(c: &mut Criterion) {
    let cfg = IssueLinkConfig::default();
    // INV-13: the yield caps at 8 keys — the parse cost stays bounded no
    // matter how noisy the evidence text is.
    let flood = "ABC-1 ".repeat(400);
    let mut group = c.benchmark_group("issue_keys_flood");
    group.throughput(Throughput::Bytes(flood.len() as u64));
    group.bench_function("capped at 8 keys", |b| {
        b.iter(|| std::hint::black_box(parse_issue_keys(std::hint::black_box(&flood), &cfg)));
    });
    group.finish();
}

criterion_group!(
    issue_benches,
    bench_branch_parse,
    bench_commit_subject_parse,
    bench_prefix_extraction,
    bench_flood_is_capped,
);
criterion_main!(issue_benches);
