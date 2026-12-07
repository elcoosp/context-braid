//! M68 (`docs/milestones/M68.md`): the worktree service's native-metadata
//! cost — list (main + linked entries) and the parent-relation
//! classification — on a fixture repository with linked worktrees. The
//! fixture uses `git` CLI repos (workspace convention) and skips
//! measurement silently if setup fails — a bench never panics (workspace
//! lints deny `expect`/`panic!`).

use braid_git::worktrees::{classify_worktree, create_worktree, list_worktrees};
use criterion::{Criterion, criterion_group, criterion_main};
use std::process::Command;
use tempfile::TempDir;

fn fixture_with_worktrees(worktrees: usize) -> Option<TempDir> {
    let root = TempDir::new().ok()?;
    let repo = root.path().join("oxide-core");
    std::fs::create_dir_all(&repo).ok()?;
    std::fs::write(repo.join("seed.txt"), "seed\n").ok()?;
    let steps: [&[&str]; 5] = [
        &["init", "-b", "main"],
        &["config", "user.email", "ci@contextbraid.dev"],
        &["config", "user.name", "CI"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
    ];
    for args in steps {
        let out = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
    }
    for i in 0..worktrees {
        if create_worktree(&repo, &format!("feat/agent-{i}"), None).is_err() {
            return None;
        }
    }
    Some(root)
}

fn bench_worktrees(c: &mut Criterion) {
    let Some(root) = fixture_with_worktrees(8) else {
        return;
    };
    let repo = root.path().join("oxide-core");
    let first_worktree = root.path().join("oxide-core-feat-agent-0");
    c.bench_function("worktree_list_native_metadata", |b| {
        b.iter(|| list_worktrees(&repo).map_or(0, |w| w.len()));
    });
    c.bench_function("worktree_classify_parent_relation", |b| {
        b.iter(|| classify_worktree(&first_worktree).is_some());
    });
}

criterion_group!(benches, bench_worktrees);
criterion_main!(benches);
