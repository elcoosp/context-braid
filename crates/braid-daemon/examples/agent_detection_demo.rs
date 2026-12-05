//! M53 demo — process-based agent detection
//! (`docs/milestones/M53.md`): scripts the `FakeProcessTable` with a
//! synthetic process sweep, runs the daemon's detector engine and prints the
//! emitted `process.agent.started/stopped` events plus the adaptive-poll
//! schedule.
//!
//! Run with:
//! ```
//! cargo run -p braid-daemon --example agent_detection_demo
//! ```

use braid_daemon::agents::{AgentDetectorState, detect_agent_changes, next_poll_interval};
use braid_model::agent_registry::AgentSignatureRegistry;
use braid_platform::{Clock as _, FakePlatform, ProcessSample, ProcessTable as _};
use std::path::{Path, PathBuf};

fn fixture_resolver(cwd: &Path) -> Option<PathBuf> {
    if cwd.join(".git").exists() || cwd.starts_with("/repos") {
        Some(cwd.to_path_buf())
    } else {
        None
    }
}

fn main() {
    let platform = FakePlatform::new();
    let registry = AgentSignatureRegistry::builtin().clone();
    println!(
        "signature database: {} signatures for {}",
        registry.signatures.len(),
        registry.schema
    );

    // Poll 1: a claude session in one repo, an aider session in another, one
    // foreign-uid agent (filtered out, M53 T3) and two unrelated processes.
    let self_uid = braid_platform::process_uid();
    let sweep_one = vec![
        ProcessSample {
            pid: 101,
            ppid: 1,
            uid: self_uid,
            exe_path: Some(PathBuf::from("/usr/local/bin/claude")),
            args: vec![String::from("--resume")],
            cwd: Some(PathBuf::from("/repos/context-braid")),
            tty: Some(String::from("/dev/pts/2")),
        },
        ProcessSample {
            pid: 102,
            ppid: 1,
            uid: self_uid,
            exe_path: Some(PathBuf::from("/usr/local/bin/aider")),
            args: Vec::new(),
            cwd: Some(PathBuf::from("/repos/side-project")),
            tty: Some(String::from("/dev/pts/4")),
        },
        ProcessSample {
            pid: 103,
            ppid: 1,
            uid: self_uid + 1,
            exe_path: Some(PathBuf::from("/usr/local/bin/claude")),
            args: Vec::new(),
            cwd: Some(PathBuf::from("/other-user/repo")),
            tty: None,
        },
        ProcessSample {
            pid: 104,
            ppid: 1,
            uid: self_uid,
            exe_path: Some(PathBuf::from("/usr/local/bin/node")),
            args: vec![String::from("server.js")],
            cwd: Some(PathBuf::from("/repos/context-braid")),
            tty: None,
        },
    ];
    platform.processes.set_samples(sweep_one);

    let mut state = AgentDetectorState::default();
    let samples = platform.processes.snapshot();
    let events = detect_agent_changes(
        &mut state,
        &samples,
        &registry,
        &fixture_resolver,
        self_uid,
        platform.clock.now_millis(),
    );
    println!("\npoll 1 → {} events:", events.len());
    for event in &events {
        println!("  {event:?}");
    }

    // Poll 2: pid 102 disappeared → exactly one `process.agent.stopped`; the
    // claude session stays silent (INV-14: no duplicate starts).
    platform.processes.set_samples(vec![samples[0].clone()]);
    let samples = platform.processes.snapshot();
    let events = detect_agent_changes(
        &mut state,
        &samples,
        &registry,
        &fixture_resolver,
        self_uid,
        platform.clock.now_millis() + 5_000,
    );
    println!("\npoll 2 → {} events:", events.len());
    for event in &events {
        println!("  {event:?}");
    }
    println!(
        "\nknown agents after both polls: {:?}\n(the detector state holds pid → agent id only; argv is never persisted, M53 A2)",
        state.known
    );

    // Adaptive polling (M53 T4): back-off while quiet, 5 s cap.
    println!("\nadaptive poll schedule:");
    for quiet in 0u32..=5 {
        println!("  quiet_polls={quiet} → {:?}", next_poll_interval(quiet));
    }
}
