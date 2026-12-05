//! Tiny actor supervisor on Tokio (M10 T1, `docs/milestones/M10.md`):
//! restart with exponential backoff, escalation after N consecutive crashes
//! and per-actor health reporting on a watch channel.
//!
//! Design: the supervisor owns each actor's *monitor* task and the actor's
//! mailbox lives behind an `Arc<Mutex<UnboundedReceiver>>`, so a killed
//! actor task loses neither the queued messages nor the mailbox — the
//! monitor re-spawns the actor against the same queue (A2: "Killing any
//! single actor task results in automatic restart without dropping client
//! connections"). Clean exits (shutdown signal, closed mailbox) are never
//! restarted; crashes (panic, abort, actor-reported error) restart with
//! backoff until `RestartPolicy::max_restarts` consecutive crashes escalate
//! the actor to [`ActorHealth::Escalated`].

use std::future::Future;
use std::time::Duration;
use tokio::sync::watch;
use tracing::{error, info, warn};

/// Resolves only when the shutdown flag actually flips to `true`. A dropped
/// sender (`changed()` returning `Err`) means nobody controls shutdown any
/// more — the actor keeps running instead of exiting spuriously.
pub async fn shutdown_signal(rx: &mut watch::Receiver<bool>) {
    loop {
        match rx.changed().await {
            Ok(()) if *rx.borrow() => return,
            Ok(()) => {}
            Err(_) => std::future::pending::<()>().await,
        }
    }
}

/// Restart policy for one supervised actor (M10 T1): exponential backoff
/// from `base_backoff_ms` capped at `max_backoff_ms`, escalation after
/// `max_restarts` consecutive crashes.
#[derive(Debug, Clone, Copy)]
pub struct RestartPolicy {
    pub max_restarts: u32,
    pub base_backoff_ms: u64,
    pub max_backoff_ms: u64,
}

impl RestartPolicy {
    /// The daemon default: 3 consecutive crashes escalate, backoff grows
    /// 50 ms → 100 → 200 → … capped at 2 s.
    #[must_use]
    pub const fn daemon_default() -> Self {
        Self {
            max_restarts: 3,
            base_backoff_ms: 50,
            max_backoff_ms: 2_000,
        }
    }
}

/// Health of one supervised actor (M10 T1 health reporting).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActorHealth {
    /// The actor has not produced its first successful start yet.
    Starting,
    /// Running (after the initial start or a restart).
    Running,
    /// Crashed and scheduled for a restart (crash count since last stable
    /// run).
    Restarting { crashes: u32 },
    /// Gave up after `max_restarts` consecutive crashes — the actor stays
    /// down and the condition is surfaced for operator action.
    Escalated,
    /// Exited cleanly (shutdown signal or closed mailbox).
    Stopped,
}

/// Control commands from the supervisor handle to the monitor task.
enum MonitorCmd {
    /// Abort the current actor child (the A2 kill seam) and restart it.
    Kill,
}

/// One supervised actor: monitor task handle, health watch and the kill seam.
pub struct SupervisedActor {
    name: String,
    monitor: tokio::task::JoinHandle<()>,
    health: watch::Receiver<ActorHealth>,
    cmd_tx: tokio::sync::mpsc::UnboundedSender<MonitorCmd>,
}

impl SupervisedActor {
    /// The actor name (for logs and the watchdog heartbeat).
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Subscribe to this actor's health (M10 T1: health reporting; the
    /// watchdog heartbeat and tests consume this).
    #[must_use]
    pub fn health(&self) -> watch::Receiver<ActorHealth> {
        self.health.clone()
    }

    /// Kills the current actor task; the supervisor restarts it (A2). The
    /// mailbox survives behind its `Arc`, so queued messages and client
    /// connections are unaffected.
    pub async fn kill(&self) {
        if self.cmd_tx.send(MonitorCmd::Kill).is_err() {
            warn!(
                "supervision monitor for {} is gone; kill ignored",
                self.name
            );
        }
        // Give the monitor a beat to observe the command, so tests can rely
        // on the restart having been scheduled when this returns.
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    /// Awaits the monitor task (used at daemon shutdown).
    pub async fn join(self) {
        let _ = self.monitor.await;
    }
}

/// Spawns one supervised actor.
///
/// * `shutdown` — a `true` value ends the actor cleanly (never restarted).
/// * `factory` — builds the actor future for each (re)start; it must be
///   cheaply repeatable. Actors capture their state and mailbox behind
///   `Arc`s so a restart observes the same queue and state.
pub fn spawn_supervised<F, Fut>(
    name: &str,
    shutdown: watch::Receiver<bool>,
    factory: F,
    policy: RestartPolicy,
) -> SupervisedActor
where
    F: Fn() -> Fut + Send + 'static,
    Fut: Future<Output = anyhow::Result<()>> + Send + 'static,
{
    let (health_tx, health_rx) = watch::channel(ActorHealth::Starting);
    let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::unbounded_channel::<MonitorCmd>();
    let name_owned = name.to_string();
    let name_for_log = name_owned.clone();
    let monitor = tokio::spawn(async move {
        let name_owned = name_for_log;
        let mut shutdown = shutdown;
        let mut crashes: u32 = 0;
        loop {
            health_tx.send_replace(ActorHealth::Running);
            let mut child = tokio::spawn(factory());
            let outcome = tokio::select! {
                done = &mut child => done,
                () = shutdown_signal(&mut shutdown) => {
                    // Shutdown wins: stop the child cleanly, never restart.
                    child.abort();
                    health_tx.send_replace(ActorHealth::Stopped);
                    return;
                }
                Some(MonitorCmd::Kill) = cmd_rx.recv() => {
                    child.abort();
                    // Await the abort so the restart observes a clean slate.
                    let _ = child.await;
                    crashes = crashes.saturating_add(1);
                    warn!(actor = %name_owned, crashes, "actor task killed; restarting");
                    if crashes > policy.max_restarts {
                        error!(actor = %name_owned, "escalating: too many consecutive crashes");
                        health_tx.send_replace(ActorHealth::Escalated);
                        return;
                    }
                    health_tx.send_replace(ActorHealth::Restarting { crashes });
                    tokio::time::sleep(backoff_for(crashes, policy)).await;
                    continue;
                }
            };
            match outcome {
                Ok(Ok(())) => {
                    // Clean exit: shutdown or mailbox closed. Never restarted.
                    info!(actor = %name_owned, "actor stopped cleanly");
                    health_tx.send_replace(ActorHealth::Stopped);
                    return;
                }
                Ok(Err(err)) => {
                    crashes = crashes.saturating_add(1);
                    error!(actor = %name_owned, crashes, "actor reported a crash: {err:#}");
                    // M18 T1/T2: the crash feeds the loop detector and leaves
                    // a redacted report (no panic hook fired for Err exits).
                    crate::crash::record_actor_error(&name_owned, &format!("{err:#}"));
                }
                Err(join) if join.is_cancelled() => {
                    crashes = crashes.saturating_add(1);
                    warn!(actor = %name_owned, crashes, "actor task was cancelled");
                }
                Err(join) => {
                    crashes = crashes.saturating_add(1);
                    error!(
                        actor = %name_owned,
                        crashes,
                        "actor task panicked: {join}"
                    );
                    // M18 T1/T2: the panic hook already wrote the report;
                    // the crash is counted for the loop detector.
                    crate::crash::note_actor_panic(&name_owned);
                }
            }
            if *shutdown.borrow() {
                health_tx.send_replace(ActorHealth::Stopped);
                return;
            }
            if crashes > policy.max_restarts {
                error!(actor = %name_owned, "escalating: too many consecutive crashes");
                health_tx.send_replace(ActorHealth::Escalated);
                return;
            }
            health_tx.send_replace(ActorHealth::Restarting { crashes });
            tokio::time::sleep(backoff_for(crashes, policy)).await;
        }
    });
    SupervisedActor {
        name: name_owned,
        monitor,
        health: health_rx,
        cmd_tx,
    }
}

/// Exponential backoff for the n-th consecutive crash, capped.
fn backoff_for(crashes: u32, policy: RestartPolicy) -> Duration {
    let shift = crashes.saturating_sub(1).min(16);
    let ms = policy
        .base_backoff_ms
        .saturating_mul(1u64 << shift)
        .min(policy.max_backoff_ms);
    Duration::from_millis(ms)
}

#[cfg(test)]
mod tests {
    use super::{ActorHealth, RestartPolicy, spawn_supervised};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;
    use tokio::sync::{mpsc, watch};

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn killed_actor_restarts_with_backoff() {
        let (tx, _rx) = mpsc::unbounded_channel::<u64>();
        let (_, shutdown_rx) = watch::channel(false);
        let starts = Arc::new(AtomicU32::new(0));
        let starts_clone = Arc::clone(&starts);
        let actor = spawn_supervised(
            "test",
            shutdown_rx,
            move || {
                let starts = Arc::clone(&starts_clone);
                async move {
                    starts.fetch_add(1, Ordering::Relaxed);
                    // Idle actor: hold the mailbox so it stays alive.
                    let _guard = tokio::time::sleep(Duration::from_secs(3600)).await;
                    Ok(())
                }
            },
            RestartPolicy::daemon_default(),
        );
        let health = actor.health();
        // Let the first instance actually run before the kill, so the
        // assertion counts one killed run plus one restarted run.
        for _ in 0..100 {
            if starts.load(Ordering::Relaxed) >= 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        actor.kill().await;
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            if matches!(*health.borrow(), ActorHealth::Restarting { .. }) {
                break;
            }
        }
        assert!(
            matches!(*health.borrow(), ActorHealth::Restarting { crashes: 1 }),
            "one kill must be reported as one restart: {:?}",
            health.borrow()
        );
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            if matches!(*health.borrow(), ActorHealth::Running) {
                break;
            }
        }
        assert!(matches!(*health.borrow(), ActorHealth::Running));
        // The rebuilt future must actually run (the health flag can precede
        // the child's first poll by a tick).
        for _ in 0..100 {
            if starts.load(Ordering::Relaxed) >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            starts.load(Ordering::Relaxed) >= 2,
            "the actor future must have been rebuilt after the kill"
        );
        drop(tx);
    }

    #[tokio::test]
    async fn repeated_crashes_escalate() {
        let (tx, _rx) = mpsc::unbounded_channel::<u64>();
        let (_, shutdown_rx) = watch::channel(false);
        let actor = spawn_supervised(
            "doomed",
            shutdown_rx,
            || async { anyhow::bail!("deterministic crash for the escalation test") },
            RestartPolicy {
                max_restarts: 2,
                base_backoff_ms: 1,
                max_backoff_ms: 5,
            },
        );
        let health = actor.health();
        // Escalation needs max_restarts + 1 crashes.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(*health.borrow(), ActorHealth::Escalated);
        drop(tx);
    }

    #[tokio::test]
    async fn clean_shutdown_is_not_restarted() {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let actor_shutdown = shutdown_rx.clone();
        let actor = spawn_supervised(
            "stoppable",
            shutdown_rx,
            move || {
                let mut shutdown = actor_shutdown.clone();
                async move {
                    // Drain until the shutdown flag flips.
                    loop {
                        tokio::select! {
                            changed = shutdown.changed() => {
                                let _ = changed;
                                return Ok(());
                            }
                            () = tokio::time::sleep(Duration::from_secs(3600)) => {}
                        }
                    }
                }
            },
            RestartPolicy::daemon_default(),
        );
        let health = actor.health();
        shutdown_tx.send_replace(true);
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            if matches!(*health.borrow(), ActorHealth::Stopped) {
                break;
            }
        }
        assert_eq!(*health.borrow(), ActorHealth::Stopped);
    }
}
