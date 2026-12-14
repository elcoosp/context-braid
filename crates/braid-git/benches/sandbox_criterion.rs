//! M154 (`docs/milestones/M154.md`) — the sandbox launch overhead per
//! review step (INV-16): prepare + launch + wait for a trivial probe
//! under the default tier. The fixture uses a `git` CLI repository and
//! skips measurement silently if setup fails — a bench never panics.

use braid_git::sandbox::{SandboxPolicy, run_sandboxed};
use criterion::{Criterion, criterion_group, criterion_main};
use std::path::Path;
use std::process::Command;
use std::time::Duration;
use tempfile::TempDir;

fn fixture_repo() -> Option<TempDir> {
    let root = TempDir::new().ok()?;
    let repo = root.path().join("repo");
    std::fs::create_dir_all(&repo).ok()?;
    let git = |args: &[&str]| -> bool {
        Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()
            .map(|out| out.status.success())
            .unwrap_or(false)
    };
    if !git(&["init", "-b", "main"])
        || !git(&["config", "user.email", "ci@contextbraid.dev"])
        || !git(&["config", "user.name", "CI"])
        || std::fs::write(repo.join("a.txt"), "seed\n").is_err()
        || !git(&["add", "."])
        || !git(&["commit", "-m", "feat: seed"])
    {
        return None;
    }
    Some(root)
}

fn bench_sandbox_probe(c: &mut Criterion) {
    let Some(root) = fixture_repo() else {
        return;
    };
    let repo = root.path().join("repo");
    let policy = SandboxPolicy::default();
    c.bench_function("m154_sandbox_probe", |b| {
        b.iter(|| {
            let _ = run_sandboxed(
                Path::new(&repo),
                "sh",
                &["-c", "exit 0"],
                &policy,
                Duration::from_secs(10),
            );
        });
    });
}

criterion_group!(benches, bench_sandbox_probe);
criterion_main!(benches);
