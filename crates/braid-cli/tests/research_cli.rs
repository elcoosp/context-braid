//! M129 acceptance suite — the `braid research` CLI seam, driven through
//! the **real binary** (`docs/milestones/M129.md`). The milestone's
//! acceptance criteria, quoted verbatim:
//!
//! > **A1.** Task success ≥ 90 % and SUS ≥ 80 after the fix pass.
//! > **A2.** Top issues are tracked and closed or scheduled.
//! > **T1.** … collect SUS and task success.
//!
//! The seam is the actual `braid` executable: `argv` → clap parse → the
//! `research` handler → the filesystem edges (the responses file, the
//! task log, the findings ledger) → the exit code and the rendered
//! report. The shipped ledger (`docs/usability/findings.toml`) is
//! validated in-tree through the same seam, so A2's "tracked and closed
//! or scheduled" stays machine-checked against the real tree, not a
//! fixture copy.

use anyhow::{Context, Result};
use std::path::PathBuf;
use std::process::Command;

/// The repo root the `findings` verb resolves evidence paths against
/// (`crates/braid-cli` → the workspace root).
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

/// Runs the real `braid research` subcommand and returns (exit code,
/// stdout, stderr).
fn run_research(args: &[&str]) -> Result<(i32, String, String)> {
    let bin = env!("CARGO_BIN_EXE_braid");
    let out = Command::new(bin)
        .args(args)
        .output()
        .context("spawn braid research")?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

/// Writes a fixture file into the temp root.
fn fixture(root: &tempfile::TempDir, name: &str, body: &str) -> Result<PathBuf> {
    let path = root.path().join(name);
    std::fs::write(&path, body)?;
    Ok(path)
}

/// A1/T1: the SUS scorer runs end-to-end through the binary — argv,
/// the responses file, the standard arithmetic and the plan-bar verdict.
#[test]
fn sus_scores_through_the_real_binary() -> Result<()> {
    let root = tempfile::tempdir()?;
    let responses = fixture(
        &root,
        "sus.json",
        r#"{"participants": [
            {"participant": "p1", "answers": [5, 1, 5, 1, 5, 1, 5, 1, 5, 1]},
            {"participant": "p2", "answers": [4, 2, 4, 2, 4, 2, 4, 2, 4, 2]},
            {"participant": "p3", "answers": [5, 1, 5, 1, 5, 1, 5, 1, 5, 1]}
        ]}"#,
    )?;
    let path = responses.to_string_lossy().into_owned();

    // The human report: per-participant scores (100.0 / 75.0 / 100.0),
    // the mean (91.7) and the A1 verdict.
    let (code, stdout, stderr) = run_research(&["research", "sus", "--responses", &path])?;
    assert_eq!(code, 0, "the scorer succeeds: {stderr}");
    assert!(
        stdout.contains("p1 100.0"),
        "the p1 score renders: {stdout}"
    );
    assert!(stdout.contains("p2 75.0"), "the p2 score renders: {stdout}");
    assert!(stdout.contains("91.7"), "the mean renders: {stdout}");
    assert!(
        stdout.contains("SUS ≥ 80 (A1): yes"),
        "the plan-bar verdict renders: {stdout}"
    );

    // The JSON report parses back into the same numbers.
    let (code, stdout, stderr) =
        run_research(&["research", "sus", "--responses", &path, "--json"])?;
    assert_eq!(code, 0, "the JSON scorer succeeds: {stderr}");
    let value: serde_json::Value = serde_json::from_str(stdout.trim())?;
    assert_eq!(value["n"], 3);
    // The mean is the exact roster arithmetic (275.0 / 3.0 — the same
    // division the scorer runs), compared as f64, not as a serialized
    // literal.
    let reported = value["mean"].as_f64().expect("the mean is a number");
    assert!((reported - 275.0_f64 / 3.0_f64).abs() < 1e-12);
    assert_eq!(value["meets_plan_bar"], true);
    Ok(())
}

/// A malformed instrument is a coded operation failure (exit 1), not a
/// panic: the message names the participant and the item.
#[test]
fn malformed_sus_responses_fail_with_exit_one() -> Result<()> {
    let root = tempfile::tempdir()?;
    let responses = fixture(
        &root,
        "sus-bad.json",
        r#"{"participants": [
            {"participant": "p1", "answers": [5, 1, 5, 1, 6, 1, 5, 1, 5, 1]}
        ]}"#,
    )?;
    let path = responses.to_string_lossy().into_owned();
    let (code, _stdout, stderr) = run_research(&["research", "sus", "--responses", &path])?;
    assert_eq!(code, 1, "an out-of-range answer is an operation error");
    assert!(
        stderr.contains("p1") && stderr.contains("item 5"),
        "the error names the participant and the item: {stderr}"
    );
    Ok(())
}

/// A1/T1: the task scorer folds the observed attempts into completion
/// rates and the ≥ 90 % verdict — through the binary, from a local log.
#[test]
fn task_records_fold_through_the_real_binary() -> Result<()> {
    let root = tempfile::tempdir()?;
    let log = fixture(
        &root,
        "tasks.json",
        r#"{"tasks": [
            {"participant": "p1", "task": "find-attention", "success": true, "seconds": 95, "errors": 1},
            {"participant": "p2", "task": "find-attention", "success": true, "seconds": 240, "errors": 0},
            {"participant": "p3", "task": "find-attention", "success": false, "seconds": 300, "errors": 4},
            {"participant": "p1", "task": "apply-result", "success": true, "seconds": 120, "errors": 0}
        ]}"#,
    )?;
    let path = log.to_string_lossy().into_owned();
    let (code, stdout, stderr) = run_research(&["research", "tasks", "--log", &path])?;
    assert_eq!(code, 0, "the folder succeeds: {stderr}");
    assert!(
        stdout.contains("find-attention: 2/3 (66.7%)"),
        "the per-task rate renders: {stdout}"
    );
    assert!(
        stdout.contains("overall: 75.0% — task success ≥ 90 % (A1): no"),
        "the honest below-bar verdict renders: {stdout}"
    );
    Ok(())
}

/// A2: "Top issues are tracked and closed or scheduled." The SHIPPED
/// ledger validates in-tree through the real binary — the evidence
/// paths resolve against the actual repository and the owners are real
/// milestone rows.
#[test]
fn the_shipped_findings_ledger_validates_in_tree() -> Result<()> {
    let root = repo_root().to_string_lossy().into_owned();
    let ledger = repo_root()
        .join("docs")
        .join("usability")
        .join("findings.toml")
        .to_string_lossy()
        .into_owned();
    let (code, stdout, stderr) =
        run_research(&["research", "findings", "--ledger", &ledger, "--root", &root])?;
    assert_eq!(code, 0, "the shipped ledger is valid: {stderr}");
    assert!(
        stdout.contains("fixed") && stdout.contains("scheduled") && stdout.contains("open"),
        "the status mix renders: {stdout}"
    );
    Ok(())
}

/// A broken ledger fails closed with the coded problem (exit 1): here a
/// duplicate id and a dead evidence path, through the real seam.
#[test]
fn a_broken_ledger_fails_with_coded_problems() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ledger = fixture(
        &root,
        "findings.toml",
        r#"[[finding]]
id = "U-901"
surface = "extension-popup"
heuristic = "status-visibility"
severity = "S2"
title = "broken"
detail = "broken"
evidence = "packages/extension/entrypoints/popup/main.ts:152"
status = "fixed"
owner = "M129"

[[finding]]
id = "U-901"
surface = "extension-popup"
heuristic = "status-visibility"
severity = "S2"
title = "duplicate"
detail = "duplicate"
evidence = "packages/extension/entrypoints/popup/does-not-exist.ts:1"
status = "fixed"
owner = "M129"

[[finding]]
id = "U-902"
surface = "extension-popup"
heuristic = "status-visibility"
severity = "S2"
title = "dead evidence"
detail = "dead evidence"
evidence = "packages/extension/entrypoints/popup/does-not-exist.ts:1"
status = "open"
owner = "M129"
"#,
    )?;
    // The temp root has no docs/milestones, so the M129 owner also
    // reads as unknown — exactly the fail-closed behaviour the ledger
    // validator owes a reviewer.
    let path = ledger.to_string_lossy().into_owned();
    let root_str = root.path().to_string_lossy().into_owned();
    let (code, _stdout, stderr) = run_research(&[
        "research", "findings", "--ledger", &path, "--root", &root_str,
    ])?;
    assert_eq!(code, 1, "a broken ledger is an operation error");
    assert!(
        stderr.contains("U-901: duplicate finding id"),
        "the duplicate id is coded: {stderr}"
    );
    assert!(
        stderr.contains("evidence path does not exist"),
        "the dead evidence is coded: {stderr}"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// U-004 (`docs/usability/findings.toml`): the per-surface `--socket` policy.
//
// > **U-004.** The daemon-only `--socket` flag renders on local-only
// > subcommands — `braid research --help` lists the global `--socket <PATH>`
// > daemon override although the research instrument never talks to the
// > daemon — the flag row is noise on a non-daemon surface.
//
// The fix is a clap-level per-surface policy: the flag stays declared on the
// top level (the pre-subcommand spelling) and on the daemon-facing
// subcommands that consume it, and disappears from the local-only surfaces —
// where passing it is a usage error (exit 2) instead of a silent no-op.

/// Runs the real `braid` binary with any argv and returns (exit code,
/// stdout, stderr).
fn run_braid(args: &[&str]) -> Result<(i32, String, String)> {
    run_research(args)
}

/// U-004: the local-only research surface stops rendering the daemon
/// override — neither the verb group's help nor a verb's help lists it.
#[test]
fn research_help_omits_the_daemon_socket_flag() -> Result<()> {
    for argv in [
        vec!["research", "--help"],
        vec!["research", "sus", "--help"],
        vec!["research", "findings", "--help"],
    ] {
        let (code, stdout, stderr) = run_braid(&argv)?;
        assert_eq!(code, 0, "help renders: {stderr}");
        assert!(
            !stdout.contains("--socket"),
            "`braid {}` must not advertise the daemon-only --socket flag:\n{stdout}",
            argv.join(" ")
        );
    }
    Ok(())
}

/// U-004's honest-parse half: `--socket` passed to the local-only surface is
/// a usage error (exit 2, clap's unknown-argument report) — the flag can no
/// longer be swallowed as a silent no-op there.
#[test]
fn research_refuses_the_daemon_socket_flag() -> Result<()> {
    // A real responses file keeps clap's required-argument check quiet, so
    // the only complaint left is the unknown daemon flag.
    let root = tempfile::tempdir()?;
    let responses = fixture(&root, "sus.json", r#"{"participants": []}"#)?;
    let path = responses.to_string_lossy().into_owned();
    let (code, _stdout, stderr) = run_braid(&[
        "research",
        "--socket",
        "/tmp/braid-never.sock",
        "sus",
        "--responses",
        &path,
    ])?;
    assert_eq!(code, 2, "a usage error, not a silent parse: {stderr}");
    assert!(
        stderr.contains("unexpected argument"),
        "clap names the unknown flag: {stderr}"
    );
    Ok(())
}

/// The daemon-facing surfaces keep the override in both accepted spellings:
/// the subcommand's own flag and the top-level pre-subcommand form. Without
/// a daemon the commands fail as operations (exit 1), never as parse errors.
#[test]
fn daemon_surfaces_keep_the_socket_flag() -> Result<()> {
    let (code, stdout, _stderr) = run_braid(&["status", "--help"])?;
    assert_eq!(code, 0);
    assert!(
        stdout.contains("--socket"),
        "the daemon-facing help documents the override:\n{stdout}"
    );
    let bogus = "/tmp/braid-m129-absent.sock";
    for argv in [
        vec!["status", "--socket", bogus, "--json"],
        vec!["--socket", bogus, "status", "--json"],
    ] {
        let (code, _stdout, stderr) = run_braid(&argv)?;
        assert_eq!(
            code, 1,
            "a daemon-unreachable operation, not usage: {stderr}"
        );
        assert!(
            !stderr.contains("unexpected argument"),
            "the flag must still parse on the daemon surface: {stderr}"
        );
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// M129 slice 5 — the moderator's intake artifacts and the task-log
// vocabulary (`docs/usability/protocol.md` §session script). The protocol
// assigns exactly three task ids per session; the shipped intake templates
// are the envelopes the moderator fills in.

/// The SHIPPED intake templates fail closed through the real binary: an
/// unfilled envelope can never be mistaken for a collected report (the
/// honest-empty rule the protocol's "no synthetic scores" runs on).
#[test]
fn the_shipped_intake_templates_fail_closed_until_filled() -> Result<()> {
    let roster = repo_root()
        .join("docs")
        .join("usability")
        .join("sus-roster.template.json")
        .to_string_lossy()
        .into_owned();
    let (code, _stdout, stderr) = run_research(&["research", "sus", "--responses", &roster])?;
    assert_eq!(code, 1, "the unfilled SUS template is refused");
    assert!(
        stderr.contains("no participants"),
        "the refusal names the empty roster: {stderr}"
    );

    let log = repo_root()
        .join("docs")
        .join("usability")
        .join("task-log.template.json")
        .to_string_lossy()
        .into_owned();
    let (code, _stdout, stderr) = run_research(&["research", "tasks", "--log", &log])?;
    assert_eq!(code, 1, "the unfilled task-log template is refused");
    assert!(
        stderr.contains("no records"),
        "the refusal names the empty log: {stderr}"
    );
    Ok(())
}

/// A task id outside the protocol's vocabulary fails closed through the
/// binary, naming the offending id and the known ids — a moderator typo
/// can never open a phantom task row and skew the ≥ 90 % fold.
#[test]
fn an_unknown_task_id_is_a_coded_error_through_the_binary() -> Result<()> {
    let root = tempfile::tempdir()?;
    let log = fixture(
        &root,
        "tasks.json",
        r#"{"tasks": [
            {"participant": "p1", "task": "find-attentoin", "success": true, "seconds": 90, "errors": 1}
        ]}"#,
    )?;
    let path = log.to_string_lossy().into_owned();
    let (code, _stdout, stderr) = run_research(&["research", "tasks", "--log", &path])?;
    assert_eq!(code, 1, "a typo'd task id is an operation error");
    assert!(
        stderr.contains("find-attentoin"),
        "the error names the offending id: {stderr}"
    );
    assert!(
        stderr.contains("find-attention"),
        "the error names the known ids: {stderr}"
    );
    Ok(())
}

/// The protocol's three task ids fold through the binary into per-task
/// rows with the plan's ≥ 90 % verdict.
#[test]
fn the_protocol_task_ids_fold_through_the_real_binary() -> Result<()> {
    let root = tempfile::tempdir()?;
    let log = fixture(
        &root,
        "tasks.json",
        r#"{"tasks": [
            {"participant": "p1", "task": "setup", "success": true, "seconds": 150, "errors": 0},
            {"participant": "p1", "task": "find-attention", "success": true, "seconds": 40, "errors": 0},
            {"participant": "p1", "task": "apply-result", "success": true, "seconds": 60, "errors": 0},
            {"participant": "p2", "task": "setup", "success": true, "seconds": 170, "errors": 1},
            {"participant": "p2", "task": "find-attention", "success": false, "seconds": 300, "errors": 3},
            {"participant": "p2", "task": "apply-result", "success": true, "seconds": 90, "errors": 0}
        ]}"#,
    )?;
    let path = log.to_string_lossy().into_owned();
    let (code, stdout, stderr) = run_research(&["research", "tasks", "--log", &path])?;
    assert_eq!(code, 0, "the protocol ids fold: {stderr}");
    assert!(
        stdout.contains("setup: 2/2 (100.0%)"),
        "the per-task rows render: {stdout}"
    );
    assert!(
        stdout.contains("find-attention: 1/2 (50.0%)"),
        "the per-task rows render: {stdout}"
    );
    assert!(
        stdout.contains("overall: 83.3% — task success ≥ 90 % (A1): no"),
        "the honest below-bar verdict renders: {stdout}"
    );
    Ok(())
}
