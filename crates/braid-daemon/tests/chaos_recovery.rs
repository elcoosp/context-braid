//! M28 soak and chaos testing rig — recovery and budget tests
//! (`docs/milestones/M28.md`).
//!
//! Milestone acceptance criteria pinned here (quote for plan-fidelity):
//! - **M28 T2** — "Chaos scenarios: kill -9 daemon, remove socket, fill
//!   disk, revoke Accessibility mid-run, restart browser, extension reload,
//!   clock jump, sleep/wake (simulated via platform fake + real on
//!   dedicated runner)."
//! - **M28 A2** — "All chaos scenarios recover to correct state without
//!   manual action within 10 s (or surface a precise doctor remedy)."
//! - **M28 T1 / A1** — soak sampling of RSS / fds / threads with the
//!   "> 5 %/h after warm-up" growth budget (the 8 h wall-clock soak itself
//!   is the nightly CI job; this suite pins the sampling + budget math the
//!   job runs).
//!
//! Every scenario is simulated in-process against the real supervised actor
//! system over `FakePlatform` (M2/M24 fakes), deterministically and without
//! sleeps longer than the A2 bound.

use anyhow::Context as _;
use std::path::PathBuf;
use std::time::Duration;

use braid_daemon::chaos::{
    ChaosHarness, ChaosScenario as _, RecoveryOutcome, all_scenarios, run_scenario,
};
use braid_daemon::soak::{ProcessSample, SoakBudget, SoakRun};
use braid_model::{AgentStatus, BraidConfig, TabContextPayload};

fn harness_tag(tag: &str) -> String {
    format!("m28-{tag}-{}", std::process::id())
}

fn tab(browser: &str, tab_id: i64, updated_at_ms: u64) -> TabContextPayload {
    TabContextPayload {
        browser: browser.to_string(),
        window_id: 1,
        tab_id,
        opener_tab_id: None,
        incognito: false,
        url: format!("https://chat.z.ai/c/{tab_id}"),
        title: "soak turn".to_string(),
        context_snippet: String::new(),
        status: AgentStatus::Idle,
        is_focused: false,
        window_bounds: None,
        updated_at_ms,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

fn config_with(root: &std::path::Path) -> BraidConfig {
    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = root.to_string_lossy().into_owned();
    cfg
}

// ---------------------------------------------------------------------------
// M28 A2 — the eight T2 scenarios recover on their own (or doctor names it)
// ---------------------------------------------------------------------------

/// M28 A2: every scenario in the rig's registry comes back green — recovered
/// without manual action inside the 10 s bound, or surfaced as a precise
/// doctor remedy.
#[tokio::test]
async fn every_chaos_scenario_recovers_or_surfaces_a_doctor_remedy() -> anyhow::Result<()> {
    let scenarios = all_scenarios();
    assert!(
        scenarios.len() >= 8,
        "M28 T2 pins eight chaos scenarios, found {}",
        scenarios.len()
    );
    let mut failures = Vec::new();
    for scenario in &scenarios {
        let outcome = run_scenario(scenario.as_ref()).await?;
        if !outcome.is_green() {
            failures.push(format!(
                "{}: recovered={:?} remedy={:?} detail={}",
                scenario.name(),
                outcome.recovered_within,
                outcome.doctor_remedy,
                outcome.detail
            ));
        }
        if let Some(within) = outcome.recovered_within {
            assert!(
                within <= Duration::from_secs(10),
                "M28 A2: {} recovered in {within:?} (> 10 s)",
                scenario.name()
            );
        }
    }
    assert!(
        failures.is_empty(),
        "M28 A2: scenarios failing recovery:\n{}",
        failures.join("\n")
    );
    Ok(())
}

/// T2 "kill -9 daemon": the in-process equivalent — the supervisor kill seam
/// terminates every actor task at once; the supervisor restarts them and a
/// client operation succeeds again (M10 A2 machinery) within the bound.
#[tokio::test]
async fn kill_daemon_recovers_with_all_actors_running() -> anyhow::Result<()> {
    let mut harness = ChaosHarness::start(&harness_tag("kill")).await?;
    let outcome = braid_daemon::chaos::KillDaemon.run(&mut harness).await?;
    assert!(
        outcome.recovered_within.is_some(),
        "detail: {}",
        outcome.detail
    );
    harness.shutdown().await?;
    Ok(())
}

/// T2 "remove socket": after the socket file vanishes, new connections fail
/// and the doctor surfaces a precise remedy for the socket check (A2's OR
/// branch: "or surface a precise doctor remedy").
#[tokio::test]
async fn remove_socket_surfaces_the_precise_doctor_remedy() -> anyhow::Result<()> {
    let mut harness = ChaosHarness::start(&harness_tag("socket")).await?;
    let outcome = braid_daemon::chaos::RemoveSocket.run(&mut harness).await?;
    let remedy = outcome
        .doctor_remedy
        .context("remove-socket must surface the doctor remedy")?;
    assert!(
        remedy.contains("socket") || remedy.contains("doctor"),
        "remedy must name the socket: {remedy}"
    );
    harness.shutdown().await?;
    Ok(())
}

/// T2 "fill disk": the persistence seam fails (simulated with the
/// deterministic EISDIR variant — the config path is an existing directory,
/// so the atomic write fails for any user; ENOSPC itself belongs to the
/// dedicated runner); the daemon reports the failure gracefully and keeps
/// serving (bounded degradation, INV-13/15).
#[tokio::test]
async fn fill_disk_fails_the_persist_gracefully_and_keeps_serving() -> anyhow::Result<()> {
    let root = std::env::temp_dir().join(harness_tag("disk"));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root)?;
    let cfg = config_with(&root);
    // The unwritable "config file": an existing directory — the atomic
    // write fails with EISDIR, the same graceful-degradation seam ENOSPC
    // exercises.
    let block_dir = root.join("config.toml");
    std::fs::create_dir_all(&block_dir)?;
    let outcome = braid_daemon::chaos::FillDisk
        .run_with_config(cfg, block_dir)
        .await?;
    assert!(outcome.is_green(), "detail: {}", outcome.detail);
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}

/// T2 "clock jump": a wall-clock jump inside the dedup retention window
/// never resurrects a deduplicated alert (INV-14), and the daemon keeps
/// serving.
#[tokio::test]
async fn clock_jump_keeps_dedup_and_service_correct() -> anyhow::Result<()> {
    let mut harness = ChaosHarness::start(&harness_tag("clock")).await?;
    let outcome = braid_daemon::chaos::ClockJump.run(&mut harness).await?;
    assert!(
        outcome.recovered_within.is_some(),
        "detail: {}",
        outcome.detail
    );
    harness.shutdown().await?;
    Ok(())
}

/// T2 "sleep/wake": after a long clock jump the resync path restores a
/// consistent dashboard (tabs re-reported, snapshot rebuilt).
#[tokio::test]
async fn sleep_wake_resyncs_to_a_consistent_state() -> anyhow::Result<()> {
    let mut harness = ChaosHarness::start(&harness_tag("sleepwake")).await?;
    let outcome = braid_daemon::chaos::SleepWake.run(&mut harness).await?;
    assert!(
        outcome.recovered_within.is_some(),
        "detail: {}",
        outcome.detail
    );
    harness.shutdown().await?;
    Ok(())
}

/// T2 "extension reload" + INV-14: a byte-identical `sync_tabs` replay after
/// the worker reconnects is deduplicated — the dashboard artifact count
/// never doubles.
#[tokio::test]
async fn extension_replay_is_deduplicated() -> anyhow::Result<()> {
    let mut harness = ChaosHarness::start(&harness_tag("reload")).await?;
    let outcome = braid_daemon::chaos::ExtensionReload
        .run(&mut harness)
        .await?;
    assert!(
        outcome.recovered_within.is_some(),
        "detail: {}",
        outcome.detail
    );
    harness.shutdown().await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// M28 T1/A1 — soak sampling and the growth budget
// ---------------------------------------------------------------------------

/// M28 T1: the rig samples RSS, open fds and thread count (Linux /proc;
/// honestly absent elsewhere, INV-15).
#[test]
fn soak_sampler_captures_process_gauges() {
    let sample = ProcessSample::capture(1_000);
    assert_eq!(sample.at_ms, 1_000);
    // On Linux all three answer; elsewhere the rig records None (honest).
    if sample.rss_bytes.is_some() {
        assert!(sample.open_fds.is_some());
        assert!(sample.thread_count.is_some());
    }
}

/// M28 A1: flat memory/fds/threads over the run pass the budget.
#[test]
fn flat_soak_run_passes_the_budget() {
    let mut run = SoakRun::new();
    run.record(ProcessSample {
        at_ms: 600_000,
        rss_bytes: Some(40_000_000),
        open_fds: Some(100),
        thread_count: Some(20),
    });
    run.record(ProcessSample {
        at_ms: 3_600_000,
        rss_bytes: Some(41_000_000),
        open_fds: Some(101),
        thread_count: Some(20),
    });
    let violations = run.evaluate(&SoakBudget::roadmap_default());
    assert!(
        violations.is_empty(),
        "flat run must pass, got {violations:?}"
    );
}

/// M28 A1: growth above 5 %/h after warm-up is a violation; growth inside
/// the warm-up window is not measured.
#[test]
fn growing_soak_run_fails_the_budget() {
    let budget = SoakBudget::roadmap_default();
    let mut run = SoakRun::new();
    // Warm-up window (first 10 min): growth here is excluded from the baseline.
    run.record(ProcessSample {
        at_ms: 0,
        rss_bytes: Some(10_000_000),
        open_fds: Some(10),
        thread_count: Some(5),
    });
    // Baseline after warm-up.
    run.record(ProcessSample {
        at_ms: 600_000,
        rss_bytes: Some(40_000_000),
        open_fds: Some(100),
        thread_count: Some(20),
    });
    // +1 h after the baseline: > 5 %/h on RSS and fds.
    run.record(ProcessSample {
        at_ms: 4_200_000,
        rss_bytes: Some(60_000_000),
        open_fds: Some(200),
        thread_count: Some(20),
    });
    let violations = run.evaluate(&budget);
    let metrics: Vec<&str> = violations.iter().map(|v| v.metric).collect();
    assert!(
        metrics.contains(&"rss"),
        "rss growth must trip: {violations:?}"
    );
    assert!(
        metrics.contains(&"fds"),
        "fd growth must trip: {violations:?}"
    );
    assert!(
        !metrics.contains(&"threads"),
        "flat threads must not trip: {violations:?}"
    );
    for violation in &violations {
        assert!(
            violation.growth_per_hour > violation.budget,
            "reported growth must exceed the budget"
        );
    }
}

/// The harness serves a real socket and the registry answers a sync (the
/// rig's substrate works before any fault is applied).
#[tokio::test]
async fn harness_baseline_serves_a_real_socket() -> anyhow::Result<()> {
    let harness = ChaosHarness::start(&harness_tag("baseline")).await?;
    let sock: PathBuf = harness.sock_path().to_path_buf();
    assert!(sock.exists(), "harness must bind its socket");
    harness
        .registry()
        .sync_tabs(
            vec![tab("chrome", 1, 1)],
            braid_daemon::session::DEFAULT_PROFILE.to_string(),
        )
        .await?;
    harness.shutdown().await?;
    Ok(())
}

/// Recovery outcome reporting is explicit about which A2 branch fired.
#[test]
fn recovery_outcome_green_requires_healing_or_remedy() {
    let healed = RecoveryOutcome {
        recovered_within: Some(Duration::from_millis(250)),
        doctor_remedy: None,
        detail: String::new(),
    };
    let remedied = RecoveryOutcome {
        recovered_within: None,
        doctor_remedy: Some("doctor: restart the daemon to recreate /tmp/braid.sock".to_string()),
        detail: String::new(),
    };
    let lost = RecoveryOutcome {
        recovered_within: None,
        doctor_remedy: None,
        detail: "no recovery observed".to_string(),
    };
    assert!(healed.is_green() && remedied.is_green() && !lost.is_green());
}

/// M165 T3 (`docs/milestones/M165.md`): "Chaos suite extended to all
/// components; failure-injection in CI." The M28 registry grows by the
/// auto-repair scenario — the run directory vanishes, `doctor --fix`
/// recreates it at 0700 and the remedy is precise (A2: self-recovery or a
/// precise remedy, within the bound).
#[tokio::test]
async fn m165_remove_run_dir_is_repaired_by_doctor_fix() -> anyhow::Result<()> {
    let scenarios = all_scenarios();
    assert!(
        scenarios.len() >= 9,
        "M165 T3 extends the eight M28 scenarios with the run-dir repair, found {}",
        scenarios.len()
    );
    let outcome = run_scenario(&braid_daemon::chaos::RemoveRunDir).await?;
    assert!(
        outcome.is_green(),
        "remove run dir must recover or name a remedy: {outcome:?}"
    );
    let remedy = outcome.doctor_remedy.as_deref().unwrap_or_default();
    assert!(
        remedy.contains("socket") || remedy.contains("daemon"),
        "the remedy must name the restart path for the socket, got: {remedy}"
    );
    assert!(
        outcome
            .detail
            .contains("recreated the private run directory"),
        "the repair is part of the outcome detail: {}",
        outcome.detail
    );
    Ok(())
}
