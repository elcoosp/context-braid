//! M53 — process-based agent detection: the daemon detector engine and its
//! Linux end-to-end path (`docs/milestones/M53.md`).
//!
//! Milestone acceptance criteria pinned here (quote for plan-fidelity):
//! - **M53 A1** — "Launching `claude`, `codex`, `gemini` or `aider` in a repo
//!   directory produces a session mapped to that repo within 2 s."
//! - **M53 A2** — "Idle CPU budget met on the benchmark rig; no process
//!   arguments are persisted (privacy test)."
//! - **M53 T3** — "Emit `process.agent.started/stopped` with
//!   `(pid, tty, cwd, repo, agent_id)`; ignore other users' processes."
//!
//! The pure detector is deterministic (fake samples, injected resolver, no
//! sleeps); the Linux test below exercises the real `/proc` reader against a
//! real spawned process, which is the platform-independent verification
//! subset the milestone's verification plan expects on Linux.

#[cfg(target_os = "linux")]
use anyhow::Context as _;
use braid_daemon::agents::{
    AGENT_DETECTOR_MAX_KNOWN, AgentDetectorState, detect_agent_changes, next_poll_interval,
};
use braid_model::agent_registry::{AgentProcessEvent, AgentSignatureRegistry};
use braid_platform::ProcessSample;
#[cfg(target_os = "linux")]
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn registry() -> AgentSignatureRegistry {
    AgentSignatureRegistry::builtin().clone()
}

/// Resolver mirroring the production git-root walk: a real repo root has
/// `.git`; the synthetic `/repos/…` fixture world resolves to itself so the
/// deterministic tests need no real repositories on disk.
fn test_resolver(cwd: &Path) -> Option<PathBuf> {
    if cwd.join(".git").exists() || cwd.starts_with("/repos") {
        Some(cwd.to_path_buf())
    } else {
        None
    }
}

fn sample(pid: u32, uid: u32, exe: &str, cwd: Option<&str>, args: &[&str]) -> ProcessSample {
    ProcessSample {
        pid,
        ppid: 1,
        uid,
        exe_path: Some(PathBuf::from(format!("/usr/local/bin/{exe}"))),
        args: args.iter().map(|arg| String::from(*arg)).collect(),
        cwd: cwd.map(PathBuf::from),
        tty: Some(String::from("/dev/pts/7")),
    }
}

#[test]
fn started_events_carry_the_full_t3_context_once() {
    // M53 T3 + INV-14 (idempotent, exactly-once user-visible effects): one
    // agent start produces exactly one `process.agent.started`.
    let registry = registry();
    let mut state = AgentDetectorState::default();
    let samples = vec![sample(
        101,
        1000,
        "claude",
        Some("/repos/demo"),
        &["--resume"],
    )];

    let events = detect_agent_changes(&mut state, &samples, &registry, &test_resolver, 1000, 5_000);
    assert_eq!(
        events.len(),
        1,
        "exactly one started event expected, got {events:?}"
    );
    let Some(AgentProcessEvent::Started {
        pid,
        agent_id,
        repo,
        cwd,
        tty,
        at_ms,
    }) = events.first()
    else {
        return;
    };
    assert_eq!(*pid, 101);
    assert_eq!(agent_id, "claude-code");
    assert_eq!(repo.as_deref(), Some(Path::new("/repos/demo")));
    assert_eq!(cwd.as_deref(), Some(Path::new("/repos/demo")));
    assert_eq!(tty.as_deref(), Some("/dev/pts/7"));
    assert_eq!(*at_ms, 5_000);

    let again = detect_agent_changes(&mut state, &samples, &registry, &test_resolver, 1000, 5_100);
    assert_eq!(again, Vec::new(), "a known agent must not re-emit started");
}

#[test]
fn stopping_an_agent_emits_stopped_and_forgets_the_pid() {
    let registry = registry();
    let mut state = AgentDetectorState::default();
    let samples = vec![sample(202, 1000, "aider", Some("/repos/demo"), &[])];
    let events = detect_agent_changes(&mut state, &samples, &registry, &test_resolver, 1000, 1_000);
    assert!(matches!(
        events.as_slice(),
        [AgentProcessEvent::Started { .. }]
    ));

    let events = detect_agent_changes(&mut state, &[], &registry, &test_resolver, 1000, 2_000);
    assert_eq!(
        events.len(),
        1,
        "exactly one stopped event expected, got {events:?}"
    );
    let Some(AgentProcessEvent::Stopped { pid, agent_id, .. }) = events.first() else {
        return;
    };
    assert_eq!(*pid, 202);
    assert_eq!(agent_id, "aider");
    let again = detect_agent_changes(&mut state, &[], &registry, &test_resolver, 1000, 2_100);
    assert_eq!(again, Vec::new(), "stopping is one-shot too");
}

#[test]
fn other_users_processes_are_ignored() {
    // M53 T3: "ignore other users' processes."
    let registry = registry();
    let mut state = AgentDetectorState::default();
    let samples = vec![
        sample(303, 4242, "claude", Some("/other-user/repo"), &[]),
        sample(304, 1000, "codex", Some("/repos/mine"), &[]),
    ];
    let events = detect_agent_changes(&mut state, &samples, &registry, &test_resolver, 1000, 0);
    assert_eq!(
        events.len(),
        1,
        "only the same-uid agent is detected, got {events:?}"
    );
    let Some(AgentProcessEvent::Started { pid, agent_id, .. }) = events.first() else {
        return;
    };
    assert_eq!(*pid, 304);
    assert_eq!(agent_id, "codex-cli");
    assert!(!state.known.contains_key(&303), "foreign pid never tracked");
}

#[test]
fn agents_running_outside_a_repo_map_to_no_repo() {
    let registry = registry();
    let mut state = AgentDetectorState::default();
    let samples = vec![sample(404, 1000, "gemini", Some("/tmp"), &[])];
    let events = detect_agent_changes(&mut state, &samples, &registry, &test_resolver, 1000, 0);
    assert_eq!(
        events.len(),
        1,
        "one started event expected, got {events:?}"
    );
    let Some(AgentProcessEvent::Started { agent_id, repo, .. }) = events.first() else {
        return;
    };
    assert_eq!(agent_id, "gemini-cli");
    assert!(repo.is_none(), "cwd outside a repo maps to no repo");
}

#[test]
fn the_known_map_stays_bounded() {
    // INV-13 (bounded resources): the map self-prunes to the live agent set;
    // the cap is a defensive backstop documented on the constant.
    let registry = registry();
    let mut state = AgentDetectorState::default();
    let count = AGENT_DETECTOR_MAX_KNOWN + 10;
    let mut samples = Vec::with_capacity(count);
    for index in 0..count {
        let pid = 10_000u32 + u32::try_from(index).unwrap_or(u32::MAX);
        samples.push(sample(pid, 1000, "claude", Some("/repos/demo"), &[]));
    }
    let events = detect_agent_changes(&mut state, &samples, &registry, &test_resolver, 1000, 0);
    assert_eq!(state.known.len(), AGENT_DETECTOR_MAX_KNOWN);
    assert_eq!(events.len(), AGENT_DETECTOR_MAX_KNOWN);
}

#[test]
fn detection_at_500_processes_stays_within_the_cpu_budget() {
    // M53 A2/T4: "Budget: <= 0.2 % CPU at 500 processes; adaptive polling."
    // One poll/s at 0.2 % of one core leaves ~2 ms of budget per sweep; the
    // detector must come in well under it so adaptive polling has headroom.
    let registry = registry();
    let mut state = AgentDetectorState::default();
    let mut samples = Vec::new();
    for index in 0..500u32 {
        // 20 agents among 500 processes: matching work + filter work.
        let exe = if index % 25 == 0 { "claude" } else { "worker" };
        samples.push(sample(
            2_000 + index,
            1000,
            exe,
            Some("/repos/demo"),
            &["--flag", "value"],
        ));
    }

    let started = Instant::now();
    let events = detect_agent_changes(&mut state, &samples, &registry, &test_resolver, 1000, 0);
    let elapsed = started.elapsed();
    assert_eq!(events.len(), 20);
    assert!(
        elapsed < Duration::from_millis(2),
        "500-process sweep took {elapsed:?}; the 0.2% CPU budget allows ~2ms/s"
    );

    // The steady-state pass (no changes) must be at least as cheap.
    let started = Instant::now();
    let events = detect_agent_changes(&mut state, &samples, &registry, &test_resolver, 1000, 1_000);
    assert_eq!(events, Vec::new());
    assert!(
        started.elapsed() < Duration::from_millis(2),
        "steady-state sweep took {:?}",
        started.elapsed()
    );
}

#[test]
fn no_process_arguments_are_persisted_anywhere() {
    // M53 A2 privacy test: argv is matched transiently and never stored in
    // the detector state or the emitted events.
    let registry = registry();
    let mut state = AgentDetectorState::default();
    let samples = vec![sample(
        505,
        1000,
        "claude",
        Some("/repos/demo"),
        &["--resume", "--session-token=cb-privacy-probe-2026"],
    )];
    let events = detect_agent_changes(&mut state, &samples, &registry, &test_resolver, 1000, 0);
    let serialized = format!("{events:?}\n{state:?}");
    assert!(
        !serialized.contains("cb-privacy-probe-2026"),
        "process arguments must never reach events or detector state"
    );
    assert!(
        !state.known.values().any(|agent_id| agent_id.contains("--")),
        "the known map holds agent ids only: {state:?}"
    );
}

#[test]
fn adaptive_polling_backs_off_when_quiet_and_resets_on_activity() {
    // M53 T4: adaptive polling. 500ms base, doubling back-off to a 5s cap
    // while nothing changes, reset to the base the moment an event fires.
    assert_eq!(next_poll_interval(0), Duration::from_millis(500));
    assert_eq!(next_poll_interval(1), Duration::from_millis(1_000));
    assert_eq!(next_poll_interval(2), Duration::from_millis(2_000));
    assert_eq!(next_poll_interval(3), Duration::from_millis(4_000));
    assert_eq!(next_poll_interval(4), Duration::from_millis(5_000));
    assert_eq!(next_poll_interval(10), Duration::from_millis(5_000));
}

/// The Linux `/proc` reader against a real spawned process (A1 end-to-end).
#[cfg(target_os = "linux")]
#[test]
fn a_real_agent_process_in_a_repo_is_detected_within_the_budget() -> anyhow::Result<()> {
    use braid_platform::{LinuxProcTable, ProcessTable as _};
    use std::process::{Command, Stdio};

    let workspace = tempfile::tempdir().context("workspace tempdir")?;
    let repo = workspace.path().join("demo-repo");
    fs::create_dir_all(&repo).context("fake repo root")?;
    gix::init(&repo).context("fake repo root")?;
    let bin_dir = workspace.path().join("bin");
    fs::create_dir_all(&bin_dir).context("bin dir")?;
    let agent_bin = bin_dir.join("aider");
    fs::copy("/bin/sleep", &agent_bin).context("sleep binary is present on Linux")?;

    let mut child = Command::new(&agent_bin)
        // `sleep` rejects unknown flags, so the long-lived fake agent runs
        // with a plain duration; argv privacy is pinned by the synthetic
        // test above, which feeds a distinctive token to the matcher.
        .arg("3600")
        .current_dir(&repo)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("spawned fake agent")?;

    let table = LinuxProcTable::new();
    let started = Instant::now();
    let mut events = Vec::new();
    let mut state = AgentDetectorState::default();
    let self_uid = braid_platform::process_uid();
    let registry = registry();

    // Poll the real process table (bounded deadline loop, 20 ms steps) until
    // the agent shows up and the detector emits its start event.
    while started.elapsed() < Duration::from_secs(2) {
        let samples = table.snapshot();
        if samples.iter().any(|probe| probe.pid == child.id()) {
            events =
                detect_agent_changes(&mut state, &samples, &registry, &test_resolver, self_uid, 0);
            if !events.is_empty() {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let elapsed = started.elapsed();

    let started = events.iter().find(
        |event| matches!(event, AgentProcessEvent::Started { pid, .. } if *pid == child.id()),
    );
    assert!(
        started.is_some(),
        "expected a started event for the spawned agent, got {events:?}"
    );
    let Some(AgentProcessEvent::Started {
        agent_id,
        repo: repo_path,
        cwd,
        ..
    }) = started
    else {
        return Ok(());
    };
    assert_eq!(agent_id, "aider");
    assert_eq!(repo_path.as_deref(), Some(repo.as_path()));
    assert_eq!(cwd.as_deref(), Some(repo.as_path()));
    assert!(
        elapsed <= Duration::from_secs(2),
        "A1 requires the mapping within 2 s, took {elapsed:?}"
    );

    // Privacy (A2): only the derived agent identity persists — the spawned
    // binary's path and argv never reach the events.
    let serialized = format!("{events:?}");
    assert!(
        !serialized.contains("bin/aider"),
        "the process exe path must not persist into events"
    );

    // T3 stop path: reap the child and the detector reports the stop (other
    // agents on the machine keep their own lifecycle events).
    let _ = child.kill();
    let _ = child.wait();
    let events = detect_agent_changes(
        &mut state,
        &table.snapshot(),
        &registry,
        &test_resolver,
        self_uid,
        1_000,
    );
    assert!(
        matches!(
            events.as_slice(),
            [.., AgentProcessEvent::Stopped { pid, .. }] if *pid == child.id()
        ),
        "the stopped agent must emit exactly one stopped event, got {events:?}"
    );
    Ok(())
}
