//! M73 (`docs/milestones/M73.md`): the forge-seam's pure-path costs — the
//! `gix` remote-URL parser (T3) and the compat normalizer — plus the M25
//! property-suite corpus as a timing reference. A bench never panics
//! (workspace lints deny `expect`/`panic!`).

use braid_git::forge::{ForgeRepoRef, parse_remote, remote_to_github_url};
use criterion::{Criterion, criterion_group, criterion_main};

const REMOTES: [&str; 4] = [
    "git@github.com:elcoosp/context-braid.git",
    "ssh://git@ghe.acme.dev/o/r.git",
    "https://github.com/elcoosp/context-braid",
    "https://ghe.acme.dev/team/project.git",
];

fn bench_remote_parsing(c: &mut Criterion) {
    c.bench_function("forge_parse_remote_gix", |b| {
        b.iter(|| {
            REMOTES
                .iter()
                .filter_map(|raw| parse_remote(raw))
                .map(|parsed: ForgeRepoRef| parsed.web_url())
                .fold(0_usize, |acc, url| acc + url.len())
        });
    });
    c.bench_function("forge_compat_normalizer", |b| {
        b.iter(|| {
            REMOTES
                .iter()
                .map(|raw| remote_to_github_url(raw))
                .fold(0_usize, |acc, url| acc + url.len())
        });
    });
}

criterion_group!(benches, bench_remote_parsing);
criterion_main!(benches);
