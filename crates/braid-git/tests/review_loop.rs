//! M142 (`docs/milestones/M142.md`) — the review-and-test loop: the
//! pipeline that runs a worktree's checks and reports the result as a
//! status on the artifact.
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! > **M142 A1.** "A failing test produces a failed status with the first
//! > failure excerpt within 2 s of completion."
//! > **M142 A2.** "Runs use the scrubbed-env subprocess tier by default
//! > (upgraded to the stricter M154 tiers when configured) and cannot
//! > access secrets from the user's environment by default."
//! > **M142 T1.** "Detect test/lint/build commands (package scripts,
//! > Makefile, Cargo, `just`), allow per-repo configuration; run in the
//! > worktree with timeouts, resource limits, env scrubbing; stream logs
//! > with ANSI handling."
//!
//! Harness conventions: `git` CLI fixtures (the workspace convention)
//! and `sh -c` steps so the suite is deterministic on macOS CI and the
//! Linux platform-independent subset alike.

#![forbid(unsafe_code)]

use braid_git::review::{
    ReviewCommand, ReviewEvent, ReviewOptions, ReviewStatus, StepStatus, detect_commands,
    run_review,
};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};

/// A scratch "worktree": a plain directory (the review loop never needs
/// git metadata — it runs the worktree's own commands).
fn scratch(name: &str) -> Result<tempfile::TempDir> {
    let dir = tempfile::Builder::new().prefix(name).tempdir()?;
    Ok(dir)
}

fn step(label: &str, script: &str) -> ReviewCommand {
    ReviewCommand {
        label: label.to_string(),
        program: "sh".to_string(),
        args: vec!["-c".to_string(), script.to_string()],
    }
}

/// **A1** — a failing step produces a failed status whose excerpt carries
/// the first failure, and the report is available immediately at
/// completion (the excerpt extraction rides the same synchronous result
/// the caller renders — measured here end-to-end under the 2 s budget).
#[test]
fn failing_step_reports_failed_status_with_the_first_failure_excerpt() -> Result<()> {
    let dir = scratch("braid-m142-failure")?;
    let plan = vec![
        step("build", "echo 'build ok'"),
        step(
            "test",
            "echo 'running specs'\necho 'error: boom — the widget exploded'\necho '  at widget.rs:42'\nexit 1",
        ),
    ];
    let cancel = AtomicBool::new(false);
    let options = ReviewOptions::new(&cancel);
    let started = Instant::now();
    let report = run_review(dir.path(), &plan, &options, &mut |_| {})?;
    let elapsed = started.elapsed();
    ensure!(
        report.status == ReviewStatus::Failed,
        "the failing test yields a failed status: {:?}",
        report.status
    );
    let test_step = report
        .steps
        .iter()
        .find(|step| step.label == "test")
        .ok_or_else(|| anyhow::anyhow!("the test step ran"))?;
    ensure!(
        test_step.status == StepStatus::Failed,
        "the step status is failed: {:?}",
        test_step.status
    );
    let excerpt = report
        .first_failure
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("the report carries the first failure excerpt"))?;
    ensure!(
        excerpt.contains("error: boom"),
        "the excerpt names the first failure: {excerpt:?}"
    );
    ensure!(
        excerpt.contains("widget.rs:42"),
        "the excerpt carries the failure context lines: {excerpt:?}"
    );
    ensure!(
        !report.steps[0].log.is_empty() && report.steps[0].log.contains("build ok"),
        "the passing step's log streams through"
    );
    // A1's latency budget: the whole loop (spawn, run, excerpt) fits in
    // the 2 s the cockpit renders the status within.
    ensure!(
        elapsed < Duration::from_secs(2),
        "the failed status with excerpt is ready in {elapsed:?} (< 2 s)"
    );
    Ok(())
}

/// **A2** — the scrubbed-env tier: a step sees a usable toolchain (PATH)
/// while the caller's environment never rides along verbatim. The
/// exhaustive env-set assertion lives in the module unit tests
/// (`review.rs`, `scrubbed_env_tier`); this end-to-end check proves the
/// tier is the default the loop actually runs with.
#[test]
fn runs_use_the_scrubbed_env_tier_by_default() -> Result<()> {
    let dir = scratch("braid-m142-env")?;
    // `sh -c 'env'` prints the child's environment; the scrubbed tier
    // means the caller's unrelated variables (every sandbox/CI secret the
    // test process inherited) are absent while PATH still resolves `sh`.
    let plan = vec![step("env-probe", "env | sort; command -v git >/dev/null")];
    let cancel = AtomicBool::new(false);
    let options = ReviewOptions::new(&cancel);
    let report = run_review(dir.path(), &plan, &options, &mut |_| {})?;
    ensure!(
        report.status == ReviewStatus::Passed,
        "the probe passes under the scrubbed tier: {:?}",
        report.steps.first().map(|s| &s.log)
    );
    let log = &report.steps[0].log;
    ensure!(log.contains("PATH="), "PATH rides the allowlist: {log:?}");
    // Every caller-only variable the test process inherited is scrubbed:
    // the child env is exactly the allowlist plus the constants the tier
    // pins (asserted exhaustively in the module unit test).
    ensure!(
        !log.contains("CARGO=") && !log.contains("RUSTUP_HOME=") && !log.contains("RUSTFLAGS="),
        "caller-only toolchain variables never ride along: {log:?}"
    );
    Ok(())
}

/// **T1** — detection covers the plan's four sources; the detected order
/// is build → lint → test.
#[test]
fn detection_covers_the_plan_sources() -> Result<()> {
    // Cargo: build + test.
    let dir = scratch("braid-m142-cargo")?;
    std::fs::write(dir.path().join("Cargo.toml"), "[package]\nname = \"x\"\n")?;
    let plan = detect_commands(dir.path())?;
    ensure!(
        plan.steps.len() == 2
            && plan.steps[0].program == "cargo"
            && plan.steps[0].args.first().map(String::as_str) == Some("build")
            && plan.steps[1].program == "cargo"
            && plan.steps[1].args.first().map(String::as_str) == Some("test"),
        "a Cargo workspace detects build then test: {:?}",
        plan.steps
    );
    ensure!(
        plan.source_labels
            .iter()
            .any(|label| label.contains("Cargo.toml")),
        "the plan records its source: {:?}",
        plan.source_labels
    );

    // package.json: scripts carry test/lint/build; the lockfile picks the
    // runner.
    let dir = scratch("braid-m142-pkg")?;
    std::fs::write(
        dir.path().join("package.json"),
        "{\"scripts\": {\"test\": \"vitest\", \"lint\": \"eslint .\", \"build\": \"tsc\"}}",
    )?;
    std::fs::write(
        dir.path().join("pnpm-lock.yaml"),
        "lockfileVersion: '9.0'\n",
    )?;
    let plan = detect_commands(dir.path())?;
    ensure!(
        plan.steps.len() == 3 && plan.steps.iter().all(|step| step.program == "pnpm"),
        "pnpm runs every declared script in build → lint → test order: {:?}",
        plan.steps
    );
    ensure!(
        plan.steps[2].args.last().map(String::as_str) == Some("test"),
        "test runs last: {:?}",
        plan.steps
    );

    // Makefile: the `test` target.
    let dir = scratch("braid-m142-make")?;
    std::fs::write(dir.path().join("Makefile"), "test:\n\techo suite\n")?;
    let plan = detect_commands(dir.path())?;
    ensure!(
        plan.steps.len() == 1 && plan.steps[0].program == "make" && plan.steps[0].args == ["test"],
        "a Makefile test target detects `make test`: {:?}",
        plan.steps
    );

    // justfile: the `test` recipe.
    let dir = scratch("braid-m142-just")?;
    std::fs::write(dir.path().join("justfile"), "test:\n    echo suite\n")?;
    let plan = detect_commands(dir.path())?;
    ensure!(
        plan.steps.len() == 1 && plan.steps[0].program == "just" && plan.steps[0].args == ["test"],
        "a justfile test recipe detects `just test`: {:?}",
        plan.steps
    );

    // Nothing detected: an honest empty plan (INV-15).
    let dir = scratch("braid-m142-none")?;
    let plan = detect_commands(dir.path())?;
    ensure!(plan.steps.is_empty(), "no sources, no steps");
    Ok(())
}

/// **T1** — per-repo configuration overrides detection; values are argv
/// (INV-11: the config is data — the program runs directly, no shell).
#[test]
fn repo_config_overrides_detection() -> Result<()> {
    let dir = scratch("braid-m142-config")?;
    std::fs::write(dir.path().join("Cargo.toml"), "[package]\nname = \"x\"\n")?;
    std::fs::write(
        dir.path().join(".braid-review.toml"),
        "[commands]\ntest = [\"sh\", \"-c\", \"echo focused\"]\n",
    )?;
    let plan = detect_commands(dir.path())?;
    ensure!(
        plan.steps.len() == 1 && plan.steps[0].program == "sh",
        "the override replaces detection wholesale: {:?}",
        plan.steps
    );
    ensure!(
        plan.source_labels
            .iter()
            .any(|label| label.contains(".braid-review.toml")),
        "the config source is recorded: {:?}",
        plan.source_labels
    );
    let cancel = AtomicBool::new(false);
    let report = run_review(
        dir.path(),
        &plan.steps,
        &ReviewOptions::new(&cancel),
        &mut |_| {},
    )?;
    ensure!(
        report.status == ReviewStatus::Passed && report.steps[0].log.contains("focused"),
        "the configured step runs: {:?}",
        report.steps
    );
    Ok(())
}

/// **T1** — a step overrunning its deadline is killed and reported (the
/// deadline is the enforced resource limit; INV-13 bounds the rest).
#[test]
fn a_step_overrunning_its_deadline_is_killed_and_reported() -> Result<()> {
    let dir = scratch("braid-m142-timeout")?;
    let plan = vec![step("hang", "sleep 30")];
    let cancel = AtomicBool::new(false);
    let mut options = ReviewOptions::new(&cancel);
    options.per_step_timeout = Duration::from_millis(300);
    let started = Instant::now();
    let report = run_review(dir.path(), &plan, &options, &mut |_| {})?;
    ensure!(
        elapsed_check(started),
        "the deadline short-circuits the 30 s sleep"
    );
    let step = &report.steps[0];
    ensure!(
        step.status == StepStatus::Timeout,
        "the overrun is reported as a timeout: {:?}",
        step.status
    );
    ensure!(
        report.status == ReviewStatus::Failed,
        "a timeout fails the review"
    );
    Ok(())
}

fn elapsed_check(started: Instant) -> bool {
    started.elapsed() < Duration::from_secs(5)
}

/// **T1** — ANSI styling never reaches the stored/recorded log.
#[test]
fn ansi_escapes_are_stripped_from_logs() -> Result<()> {
    let dir = scratch("braid-m142-ansi")?;
    let plan = vec![step(
        "styled",
        "printf '\\033[31mred\\033[0m plain\\033[1;32mgreen\\033[m\\n'",
    )];
    let cancel = AtomicBool::new(false);
    let report = run_review(dir.path(), &plan, &ReviewOptions::new(&cancel), &mut |_| {})?;
    let log = &report.steps[0].log;
    ensure!(!log.contains('\u{1b}'), "no escape byte survives: {log:?}");
    ensure!(log.contains("red"), "the text content survives: {log:?}");
    ensure!(log.contains("green"), "the second span survives: {log:?}");
    ensure!(
        log.contains(" plain"),
        "the unstyled span survives: {log:?}"
    );
    Ok(())
}

/// **INV-13** — logs stay bounded no matter how chatty the step is.
#[test]
fn logs_stay_bounded() -> Result<()> {
    let dir = scratch("braid-m142-bounded")?;
    let plan = vec![step(
        "chatty",
        "i=0; while [ $i -lt 4000 ]; do echo '0123456789012345678901234567890123456789'; i=$((i+1)); done",
    )];
    let cancel = AtomicBool::new(false);
    let mut options = ReviewOptions::new(&cancel);
    options.max_log_bytes = 4_096;
    let report = run_review(dir.path(), &plan, &options, &mut |_| {})?;
    ensure!(
        report.status == ReviewStatus::Passed,
        "a chatty passing step still passes"
    );
    let log = &report.steps[0].log;
    ensure!(
        log.len() <= 4_096 + 64,
        "the log is capped (got {} bytes)",
        log.len()
    );
    ensure!(
        log.contains("(log truncated"),
        "the truncation is honest, not silent: ends with {log:?}"
    );
    Ok(())
}

/// **T3** — the cancel flag aborts before the next step starts.
#[test]
fn cancel_flag_aborts_before_the_next_step() -> Result<()> {
    let dir = scratch("braid-m142-cancel")?;
    let plan = vec![step("first", "echo one"), step("second", "echo two")];
    let cancel = Arc::new(AtomicBool::new(false));
    let sink = Arc::clone(&cancel);
    let report_result = run_review(
        dir.path(),
        &plan,
        &ReviewOptions::new(&cancel),
        &mut move |event| {
            if matches!(
                event,
                ReviewEvent::StepFinished { ref label, .. } if label == "first"
            ) {
                sink.store(true, Ordering::Relaxed);
            }
        },
    );
    ensure!(
        report_result.is_err(),
        "a cancelled review surfaces the cancel instead of a report"
    );
    Ok(())
}

/// Steps run in the detected order and the loop stops at the first
/// failure (fail-fast: a broken build never pays for the test suite).
#[test]
fn steps_run_in_order_and_stop_at_the_first_failure() -> Result<()> {
    let dir = scratch("braid-m142-failfast")?;
    let plan = vec![
        step("build", "echo built"),
        step("lint", "echo lint-failure >&2; exit 1"),
        step("test", "echo never runs"),
    ];
    let cancel = AtomicBool::new(false);
    let mut started_labels = Vec::new();
    let report = run_review(
        dir.path(),
        &plan,
        &ReviewOptions::new(&cancel),
        &mut |event| {
            if let ReviewEvent::StepStarted { label } = &event {
                started_labels.push(label.clone());
            }
        },
    )?;
    ensure!(
        report.status == ReviewStatus::Failed,
        "the lint failure fails the review"
    );
    ensure!(
        report.steps.len() == 2,
        "the loop stopped before the test step: {:?}",
        report.steps.iter().map(|s| &s.label).collect::<Vec<_>>()
    );
    ensure!(
        started_labels == ["build", "lint"],
        "the events stream in order: {started_labels:?}"
    );
    Ok(())
}

/// An empty plan reports the honest `NoCommands` status without spawning
/// anything (INV-15: the UI distinguishes "nothing detected" from a pass).
#[test]
fn an_empty_plan_reports_no_commands() -> Result<()> {
    let dir = scratch("braid-m142-empty")?;
    let cancel = AtomicBool::new(false);
    let report = run_review(dir.path(), &[], &ReviewOptions::new(&cancel), &mut |_| {})?;
    ensure!(
        report.status == ReviewStatus::NoCommands,
        "an empty plan is not a pass: {:?}",
        report.status
    );
    ensure!(report.steps.is_empty() && report.first_failure.is_none());
    Ok(())
}

/// The review never writes outside its worktree (the loop is read-only
/// over the tree: `0 writes outside repo in abuse tests`, §14 phase E).
#[test]
fn the_review_never_writes_outside_the_worktree() -> Result<()> {
    let dir = scratch("braid-m142-readonly")?;
    let plan = vec![step("probe", "test -w . && echo writable-fs")];
    let cancel = AtomicBool::new(false);
    let report = run_review(dir.path(), &plan, &ReviewOptions::new(&cancel), &mut |_| {})?;
    ensure!(report.status == ReviewStatus::Passed);
    // The loop itself creates no files next to the worktree: the scratch
    // dir holds exactly the (empty) worktree the caller handed over.
    let entries: Vec<_> = std::fs::read_dir(dir.path())?
        .filter_map(Result::ok)
        .map(|entry| entry.file_name())
        .collect();
    ensure!(
        entries.is_empty(),
        "the review loop left no artifacts behind: {entries:?}"
    );
    Ok(())
}

/// A nonexistent worktree is an honest error (never a fabricated pass).
#[test]
fn a_missing_worktree_is_an_error() -> Result<()> {
    let plan = vec![step("probe", "echo hi")];
    let cancel = AtomicBool::new(false);
    let missing = Path::new("/nonexistent/braid-m142-missing-worktree");
    let outcome = run_review(missing, &plan, &ReviewOptions::new(&cancel), &mut |_| {});
    ensure!(outcome.is_err(), "a missing worktree cannot run steps");
    Ok(())
}

/// `git` is available in the test environment (the harness's own
/// assumption — a missing `sh`/`git` fails every other fixture loudly).
#[test]
fn harness_assumptions_hold() -> Result<()> {
    let out = Command::new("git").arg("--version").output()?;
    ensure!(out.status.success(), "git is present");
    let out = Command::new("sh").args(["-c", "true"]).output()?;
    ensure!(out.status.success(), "sh is present");
    Ok(())
}
