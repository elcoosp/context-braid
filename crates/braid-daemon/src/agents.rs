//! Process-based agent detection (M53 T3/T4, `docs/milestones/M53.md`): a
//! supervised daemon actor polls the [`ProcessTable`] sweep from
//! `braid-platform`, matches same-uid processes against the signature
//! database (`braid_model::agent_registry`), resolves cwd → repo via the git
//! root, and publishes `process.agent.started/stopped` events on a bounded
//! broadcast channel.
//!
//! Design points the milestone pins:
//! - **INV-01**: the actor only performs the (fast, non-blocking) platform
//!   sweep; nothing holds a lock across I/O and nothing blocks the runtime.
//! - **M53 T3**: only the current user's processes are detected; foreign
//!   uids are filtered before matching.
//! - **M53 A2 privacy**: observed argv reaches the matcher transiently and
//!   is never persisted — the detector state holds pid → agent id only.
//! - **INV-13**: the known map self-prunes to the live agent set every poll
//!   and carries a defensive cap ([`AGENT_DETECTOR_MAX_KNOWN`]); the event
//!   channel is a bounded ring so slow consumers lag instead of growing it.
//! - **M53 T4 adaptive polling**: the interval doubles while nothing changes
//!   (up to [`AGENT_DETECTOR_MAX_POLL`]) and resets on any event, keeping
//!   idle CPU inside the 0.2 % budget at 500 processes.

use crate::actors::supervisor::{
    RestartPolicy, SupervisedActor, shutdown_signal, spawn_supervised,
};
use braid_model::agent_registry::{AgentProcessEvent, AgentSignatureRegistry};
use braid_platform::PlatformHandles;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, watch};
use tracing::{debug, info};

/// Defensive cap on the known-agent map (INV-13). Normal machines cannot
/// host this many *agent* processes; the map additionally self-prunes to the
/// live set on every poll, so the cap only guards pathological inputs.
pub const AGENT_DETECTOR_MAX_KNOWN: usize = 4_096;

/// Base poll interval (M53 T4 adaptive polling floor).
pub const AGENT_DETECTOR_BASE_POLL: Duration = Duration::from_millis(500);

/// Maximum poll interval after quiet back-off.
pub const AGENT_DETECTOR_MAX_POLL: Duration = Duration::from_millis(5_000);

/// Bounded event ring (INV-13): consumers that fall behind see `Lagged`
/// instead of unbounded growth.
pub const AGENT_EVENTS_CHANNEL_CAP: usize = 256;

/// The detector's only persisted state: live agent pids → signature ids.
/// No argv, no cwd, no tty — M53 A2 keeps process arguments out of every
/// persisted surface.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentDetectorState {
    /// Live agent pids mapped to the signature id that matched them.
    pub known: HashMap<u32, String>,
}

/// Poll interval after `quiet_polls` unchanged sweeps: 500 ms base, doubling
/// back-off, capped at 5 s. Eventful sweeps reset the caller's counter.
#[must_use]
pub fn next_poll_interval(quiet_polls: u32) -> Duration {
    let doublings = quiet_polls.min(8);
    let scaled = AGENT_DETECTOR_BASE_POLL.saturating_mul(1u32 << doublings);
    scaled.min(AGENT_DETECTOR_MAX_POLL)
}

/// One detection pass: filter to the current user, match the signature
/// database, diff against the previous pass and emit the
/// `process.agent.started/stopped` events (M53 T3). Pure and deterministic —
/// the actor just feeds it the latest sweep.
pub fn detect_agent_changes(
    state: &mut AgentDetectorState,
    samples: &[braid_platform::ProcessSample],
    registry: &AgentSignatureRegistry,
    repo_resolver: &dyn Fn(&Path) -> Option<PathBuf>,
    self_uid: u32,
    now_ms: u64,
) -> Vec<AgentProcessEvent> {
    // Match same-uid processes only (T3: "ignore other users' processes").
    let mut matched: Vec<(u32, String, &braid_platform::ProcessSample)> = Vec::new();
    for sample in samples {
        if sample.uid != self_uid {
            continue;
        }
        let Some(exe_name) = sample.exe_name() else {
            continue;
        };
        if let Some(signature) = registry.match_process(&exe_name, &sample.args) {
            matched.push((sample.pid, signature.id.clone(), sample));
        }
    }
    // Deterministic order, then the INV-13 defensive cap (lowest pids kept).
    matched.sort_by_key(|(pid, _, _)| *pid);
    matched.truncate(AGENT_DETECTOR_MAX_KNOWN);

    let mut events = Vec::new();
    for (pid, agent_id, sample) in &matched {
        if state.known.contains_key(pid) {
            continue;
        }
        let repo = sample.cwd.as_deref().and_then(repo_resolver);
        debug!(
            pid,
            agent_id = %agent_id,
            repo = ?repo,
            "process.agent.started"
        );
        events.push(AgentProcessEvent::Started {
            pid: *pid,
            agent_id: agent_id.clone(),
            repo,
            cwd: sample.cwd.clone(),
            tty: sample.tty.clone(),
            at_ms: now_ms,
        });
    }
    for (pid, agent_id) in &state.known {
        if !matched.iter().any(|(live_pid, _, _)| live_pid == pid) {
            debug!(pid, agent_id = %agent_id, "process.agent.stopped");
            events.push(AgentProcessEvent::Stopped {
                pid: *pid,
                agent_id: agent_id.clone(),
                at_ms: now_ms,
            });
        }
    }
    // The known map self-prunes to exactly the live set (INV-13).
    state.known = matched
        .iter()
        .map(|(pid, agent_id, _)| (*pid, agent_id.clone()))
        .collect();

    // Deterministic event order: starts and stops each in pid order.
    events.sort_by_key(|event| match event {
        AgentProcessEvent::Started { pid, .. } => (*pid, 0u8),
        AgentProcessEvent::Stopped { pid, .. } => (*pid, 1u8),
    });
    events
}

/// Handle through which the daemon exposes agent lifecycle events (M53 T3).
/// `subscribe` yields the bounded broadcast receiver; the M54 ASP server and
/// the M72 session model consume this seam.
#[derive(Clone)]
pub struct AgentEventsHandle {
    tx: broadcast::Sender<AgentProcessEvent>,
}

impl AgentEventsHandle {
    pub(crate) fn new() -> Self {
        let (tx, _rx) = broadcast::channel(AGENT_EVENTS_CHANNEL_CAP);
        Self { tx }
    }

    /// Subscribes to `process.agent.started/stopped` events. Lagged
    /// consumers receive `RecvError::Lagged` (they missed events; the ring
    /// never grows).
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<AgentProcessEvent> {
        self.tx.subscribe()
    }

    /// Current number of active subscribers (observability).
    #[must_use]
    pub fn receiver_count(&self) -> usize {
        self.tx.receiver_count()
    }
}

/// Injectable cwd → repo resolver ([`crate::actors::daemon::RepoScanner`]
/// follows the same seam pattern). The production default is
/// [`default_repo_resolver`].
pub type RepoResolver = Arc<dyn Fn(&Path) -> Option<PathBuf> + Send + Sync>;

/// The production resolver: nearest git root containing the cwd (M53 T2).
#[must_use]
pub fn default_repo_resolver() -> RepoResolver {
    Arc::new(|cwd: &Path| braid_model::discovery::git_root_containing(cwd))
}

/// One-call bundle for `Daemon::build`: the events handle plus the
/// supervised `agent-detector` actor over the production resolver and the
/// built-in signature registry (M53 T3).
pub(crate) fn spawn_agent_detector_bundle(
    platform: PlatformHandles,
    shutdown: watch::Receiver<bool>,
) -> (AgentEventsHandle, SupervisedActor) {
    let events = AgentEventsHandle::new();
    let actor = spawn_agent_detector(
        platform,
        events.clone(),
        default_repo_resolver(),
        Arc::new(AgentSignatureRegistry::builtin().clone()),
        shutdown,
    );
    (events, actor)
}

/// Spawns the supervised `agent-detector` actor (M53 T3): polls, matches,
/// emits. Uses the daemon-default restart policy like the other actors.
pub(crate) fn spawn_agent_detector(
    platform: PlatformHandles,
    events: AgentEventsHandle,
    resolver: RepoResolver,
    registry: Arc<AgentSignatureRegistry>,
    shutdown: watch::Receiver<bool>,
) -> SupervisedActor {
    spawn_supervised(
        "agent-detector",
        shutdown.clone(),
        move || {
            let platform = platform.clone();
            let registry = Arc::clone(&registry);
            let resolver = Arc::clone(&resolver);
            let events = events.clone();
            let shutdown = shutdown.clone();
            async move { agent_detector_actor(platform, registry, resolver, events, shutdown).await }
        },
        RestartPolicy::daemon_default(),
    )
}

async fn agent_detector_actor(
    platform: PlatformHandles,
    registry: Arc<AgentSignatureRegistry>,
    resolver: RepoResolver,
    events: AgentEventsHandle,
    shutdown: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let mut shutdown = shutdown;
    let mut state = AgentDetectorState::default();
    let mut quiet_polls: u32 = 0;
    let self_uid = braid_platform::process_uid();
    info!(self_uid, "agent detector started (M53 T3)");
    loop {
        tokio::select! {
            () = shutdown_signal(&mut shutdown) => return Ok(()),
            () = tokio::time::sleep(next_poll_interval(quiet_polls)) => {
                let samples = platform.processes.snapshot();
                let now_ms = platform.clock.now_millis();
                let process_events = detect_agent_changes(
                    &mut state,
                    &samples,
                    &registry,
                    resolver.as_ref(),
                    self_uid,
                    now_ms,
                );
                if process_events.is_empty() {
                    quiet_polls = quiet_polls.saturating_add(1);
                } else {
                    quiet_polls = 0;
                }
                for event in &process_events {
                    // Bounded ring: send failures mean no subscriber cares.
                    let _ = events.tx.send(event.clone());
                    if let AgentProcessEvent::Started { pid, agent_id, repo, .. } = event {
                        info!(pid, agent_id = %agent_id, repo = ?repo, "agent detected");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use braid_platform::ProcessSample;

    fn sample(pid: u32, exe: &str) -> ProcessSample {
        ProcessSample {
            pid,
            ppid: 1,
            uid: braid_platform::process_uid(),
            exe_path: Some(PathBuf::from(format!("/usr/local/bin/{exe}"))),
            args: Vec::new(),
            cwd: None,
            tty: None,
        }
    }

    #[test]
    fn actor_state_starts_empty_and_poll_budgets_are_bounded() {
        let state = AgentDetectorState::default();
        assert!(state.known.is_empty());
        assert_eq!(next_poll_interval(0), AGENT_DETECTOR_BASE_POLL);
        assert_eq!(next_poll_interval(u32::MAX), AGENT_DETECTOR_MAX_POLL);
    }

    #[test]
    fn event_channel_is_bounded_and_counts_subscribers() {
        let handle = AgentEventsHandle::new();
        assert_eq!(handle.receiver_count(), 0);
        let rx = handle.subscribe();
        assert_eq!(handle.receiver_count(), 1);
        drop(rx);
    }

    #[test]
    fn sample_exe_name_is_lowercased_for_matching() {
        let mut probe = sample(1, "Claude");
        assert_eq!(probe.exe_name().as_deref(), Some("claude"));
        probe.exe_path = Some(PathBuf::from("/"));
        assert_eq!(probe.exe_name(), None);
    }

    #[test]
    fn events_handle_forward_start_events_to_subscribers() {
        let handle = AgentEventsHandle::new();
        let mut rx = handle.subscribe();
        // Best-effort send: a dropped subscriber must not fail the test.
        let _ = handle.tx.send(AgentProcessEvent::Started {
            pid: 7,
            agent_id: String::from("aider"),
            repo: None,
            cwd: None,
            tty: None,
            at_ms: 0,
        });
        assert!(matches!(
            rx.try_recv(),
            Ok(AgentProcessEvent::Started { pid: 7, .. })
        ));
    }
}
