//! M142 (`docs/milestones/M142.md`) — the review loop's detection and
//! excerpt hot paths (INV-16). Detection runs on every trigger (the
//! daemon worker, the CLI verbs); the excerpt extraction runs at every
//! step completion. The fixture uses `git` CLI repos and a real `sh`
//! step (workspace convention) and skips measurement silently if setup
//! fails — a bench never panics (workspace lints deny `expect`/`panic!`).

use braid_git::review::{ReviewOptions, detect_commands, first_failure_excerpt, run_review};
use criterion::{Criterion, criterion_group, criterion_main};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use tempfile::TempDir;

fn fixture_repo() -> Option<TempDir> {
    let root = TempDir::new().ok()?;
    let dir = root.path().join("repo");
    std::fs::create_dir_all(&dir).ok()?;
    std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"x\"\n").ok()?;
    std::fs::write(
        dir.join(".braid-review.toml"),
        "[commands]\ntest = [\"sh\", \"-c\", \"echo ok\"]\n",
    )
    .ok()?;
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
            .current_dir(&dir)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
    }
    Some(root)
}

fn bench_detection(c: &mut Criterion) {
    let Some(root) = fixture_repo() else {
        return;
    };
    c.bench_function("m142_detect_commands", |b| {
        b.iter(|| {
            let _ = detect_commands(root.path());
        });
    });
}

/// One log line of realistic build output (40 chars, the failure marker
/// placed 40 lines in).
fn chatty_log() -> String {
    let mut log = String::new();
    for index in 0..400 {
        if index == 40 {
            log.push_str("error[E0308]: mismatched types\n");
        } else {
            log.push_str("Compiling module 0123456789012345678901234567890\n");
        }
    }
    log
}

fn bench_excerpt(c: &mut Criterion) {
    let log = chatty_log();
    c.bench_function("m142_first_failure_excerpt", |b| {
        b.iter(|| {
            let _ = first_failure_excerpt(&log);
        });
    });
}

fn bench_full_loop(c: &mut Criterion) {
    let Some(root) = fixture_repo() else {
        return;
    };
    let plan = match detect_commands(root.path()) {
        Ok(plan) if !plan.steps.is_empty() => plan,
        _ => return,
    };
    let cancel = AtomicBool::new(false);
    let mut options = ReviewOptions::new(&cancel);
    options.per_step_timeout = std::time::Duration::from_secs(30);
    c.bench_function("m142_run_review_configured_step", |b| {
        b.iter(|| {
            let _ = run_review(root.path(), &plan.steps, &options, &mut |_| {});
        });
    });
}

criterion_group!(
    review_benches,
    bench_detection,
    bench_excerpt,
    bench_full_loop
);
criterion_main!(review_benches);
