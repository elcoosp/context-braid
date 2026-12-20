//! The auto-detection sources' hot path (M66 T1, INV-16): the bounded
//! shell-history parse and the candidate pre-check the blocking discovery
//! pass pays on every watcher-triggered rescan.
//!
//! Run: `cargo bench -p braid-git --bench auto_detect_criterion`.

use braid_git::auto_detect::{AutoDetectInputs, candidate_paths, history_targets_from};
use criterion::{Criterion, criterion_group, criterion_main};
use std::fs;
use std::hint::black_box;
use tempfile::TempDir;

fn bench_home() -> (TempDir, usize) {
    let home = TempDir::new().expect("bench temp home");
    // A realistic overgrown zsh history: 4,000 mixed entries, half of them
    // `cd` commands naming existing directories (10 real repositories).
    let mut raw = String::with_capacity(128 * 4_000);
    let mut repos = 0;
    for index in 0..4_000 {
        if index % 2 == 0 {
            let target = if index % 20 == 0 {
                repos += 1;
                let dir = home.path().join(format!("repo-{repos:02}"));
                fs::create_dir_all(&dir).expect("bench repo dir");
                fs::write(dir.join(".git"), "gitdir: /dev/null\n").expect("bench .git file");
                format!("{}/repo-{repos:02}", home.path().to_string_lossy())
            } else {
                format!("{}/scratch/dir-{}", home.path().to_string_lossy(), index)
            };
            raw.push_str(": 1700000000:0;cd ");
            raw.push_str(&target);
            raw.push('\n');
        } else {
            raw.push_str("git commit -m 'work ");
            raw.push_str(&index.to_string());
            raw.push_str("'\n");
        }
    }
    fs::write(home.path().join(".zsh_history"), raw).expect("bench history");
    (home, repos)
}

fn history_parse(c: &mut Criterion) {
    let raw = ": 1700000000:0;cd ~/code/repo\n".repeat(4_000);
    c.bench_function("auto_detect/history_parse_4000_lines", |b| {
        b.iter(|| history_targets_from(black_box(&raw)));
    });
}

fn candidate_pass(c: &mut Criterion) {
    let (home, _repos) = bench_home();
    let inputs = AutoDetectInputs::new(home.path());
    c.bench_function("auto_detect/candidate_pass_history_source", |b| {
        b.iter(|| candidate_paths(black_box(&inputs)));
    });
}

criterion_group!(auto_detect_benches, history_parse, candidate_pass);
criterion_main!(auto_detect_benches);
