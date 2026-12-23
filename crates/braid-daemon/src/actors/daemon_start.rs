//! Mechanical M1 A3 split from `actors/daemon.rs` (the source-file budget, `docs/milestones/M1.md` A3); public paths are unchanged — `actors/daemon.rs` re-exports these items.

use crate::actors::daemon::{ActorSet, Daemon, RegistryHandle};
use crate::actors::effects::Effect;
use crate::actors::effects::effects_executor;
use crate::actors::registry::{RegistryMsg, registry_actor};
use crate::actors::supervisor::{
    ActorHealth, RestartPolicy, SupervisedActor, shutdown_signal, spawn_supervised,
};
use crate::state::DaemonState;
use anyhow::Result;
use braid_model::BraidConfig;
use braid_platform::PlatformHandles;
use braid_store::BraidStore;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{Mutex, broadcast, mpsc, watch};
use tracing::info;

/// How long the watchdog heartbeat waits between health snapshots (M10 T3).
pub const WATCHDOG_HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(5);

/// The watchdog heartbeat (M10 T3): logs the health of every supervised
/// actor so a degraded daemon is visible in the journal.
async fn watchdog(
    shutdown: watch::Receiver<bool>,
    actors: Vec<(String, watch::Receiver<ActorHealth>)>,
) -> Result<()> {
    let mut shutdown = shutdown;
    let mut timer = tokio::time::interval(WATCHDOG_HEARTBEAT);
    timer.tick().await; // first tick completes immediately
    loop {
        tokio::select! {
            () = shutdown_signal(&mut shutdown) => return Ok(()),
            _ = timer.tick() => {
                for (name, health) in &actors {
                    info!(actor = %name, health = ?*health.borrow(), "watchdog heartbeat");
                }
            }
        }
    }
}

/// Name + health snapshot pairs for the watchdog heartbeat (M10 T3).
fn watchdog_health_list(
    actors: [&SupervisedActor; 4],
) -> Vec<(String, watch::Receiver<ActorHealth>)> {
    actors
        .into_iter()
        .map(|actor| (actor.name().to_string(), actor.health()))
        .collect()
}

impl Daemon {
    /// Starts the actor system over the given platform bundle (same shape as
    /// [`DaemonState::new`]).
    ///
    /// # Errors
    ///
    /// Returns an error when the actor state cannot be constructed.
    pub async fn start(
        config: BraidConfig,
        push_tx: broadcast::Sender<String>,
        platform: PlatformHandles,
    ) -> Result<Self> {
        Self::with_config_path(config, push_tx, platform, None).await
    }

    /// Like [`start`](Self::start) but wires the durable store (M13 T2): the
    /// daemon rehydrates mutes, bindings, dedup ids and browser epochs from
    /// it, and every durable mirror batch flows through the effects executor.
    ///
    /// # Errors
    ///
    /// Returns an error when the actor state or the rehydration fails.
    pub async fn start_with_store(
        config: BraidConfig,
        push_tx: broadcast::Sender<String>,
        platform: PlatformHandles,
        store: Arc<dyn BraidStore>,
    ) -> Result<Self> {
        Self::build(config, push_tx, platform, None, Some(store)).await
    }

    /// Like [`start`](Self::start) but pins the configuration file path
    /// (tests; mirrors [`DaemonState::with_config_path`]).
    ///
    /// # Errors
    ///
    /// Returns an error when the actor state cannot be constructed.
    pub async fn with_config_path(
        config: BraidConfig,
        push_tx: broadcast::Sender<String>,
        platform: PlatformHandles,
        config_path: Option<PathBuf>,
    ) -> Result<Self> {
        Self::build(config, push_tx, platform, config_path, None).await
    }

    /// The common constructor: builds state, rehydrates from the store when
    /// one is wired, and spawns the supervised actor set.
    async fn build(
        config: BraidConfig,
        push_tx: broadcast::Sender<String>,
        platform: PlatformHandles,
        config_path: Option<PathBuf>,
        store: Option<Arc<dyn BraidStore>>,
    ) -> Result<Self> {
        // M111 T1 (`docs/milestones/M111.md`): the delivery tail routes
        // through the authenticated app channel first; the platform notifier
        // (the macOS helper / headless one-shot launch) stays the fallback
        // for the no-app-subscribed case. The counter is shared with the
        // push pump, whose subscribe/close updates keep it honest (REQ-036).
        let notify_app_clients = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut platform = platform;
        platform.notifier = Arc::new(crate::app_notify::AppDeliveryNotifier::new(
            Arc::clone(&platform.notifier),
            push_tx.clone(),
            Arc::clone(&notify_app_clients),
        ));
        let mut state =
            DaemonState::with_config_path(config, push_tx.clone(), platform.clone(), config_path);
        if let Some(store) = &store {
            state
                .rehydrate_from_store(store.as_ref())
                .map_err(|err| anyhow::anyhow!("rehydrating durable state: {err:#}"))?;
        }
        state.store = store.clone();
        // M153: the CLI turn-boundary ring is cloned out before the state
        // moves under the actor lock — the capture worker subscribes to the
        // same ring the registry actor publishes to.
        let cli_turns = state.cli_turns.clone();
        let state = Arc::new(Mutex::new(state));
        let (reg_tx, reg_rx) = mpsc::unbounded_channel::<RegistryMsg>();
        let reg_mailbox = Arc::new(Mutex::new(reg_rx));
        let (eff_tx, eff_rx) = mpsc::channel::<Effect>(64);
        let eff_mailbox = Arc::new(Mutex::new(eff_rx));
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let dashboard_changes = Arc::clone(&state.lock().await.dashboard_changes);
        let snapshot_store = Arc::new(crate::snapshot::SnapshotStore::new(
            platform.clock.now_millis(),
        ));
        // M112 T2 (`docs/milestones/M112.md`): the delivery tail resolves
        // notification attachments from the published snapshot (the M109
        // chart paths) — a lock-free read, never a render (INV-01).
        state.lock().await.snapshot_charts = Some(Arc::clone(&snapshot_store));
        let registry = RegistryHandle {
            tx: reg_tx,
            clock: Arc::clone(&platform.clock),
            platform: platform.clone(),
            push_tx,
            dashboard_changes,
            snapshot: Arc::clone(&snapshot_store),
            notify_app_clients,
        };

        let reg_state = Arc::clone(&state);
        let reg_mailbox_for_factory = Arc::clone(&reg_mailbox);
        let eff_for_factory = eff_tx.clone();
        let actor_shutdown = shutdown_rx.clone();
        let registry_actor_handle = spawn_supervised(
            "registry",
            shutdown_rx.clone(),
            move || {
                let state = Arc::clone(&reg_state);
                let mailbox = Arc::clone(&reg_mailbox_for_factory);
                let effects = eff_for_factory.clone();
                let shutdown = actor_shutdown.clone();
                async move { registry_actor(state, mailbox, effects, shutdown).await }
            },
            RestartPolicy::daemon_default(),
        );

        let eff_mailbox_for_factory = Arc::clone(&eff_mailbox);
        let platform_for_factory = platform.clone();
        let push_for_factory = registry.push_tx.clone();
        let store_for_executor = store.clone();
        let eff_shutdown = shutdown_rx.clone();
        // M91 T4: the executor needs the sender half so ``Effect::QuitDaemon``
        // can flip the same watch the graceful-shutdown loop observes.
        let eff_shutdown_tx = shutdown_tx.clone();
        let effects_actor_handle = spawn_supervised(
            "effects",
            shutdown_rx.clone(),
            move || {
                let mailbox = Arc::clone(&eff_mailbox_for_factory);
                let platform = platform_for_factory.clone();
                let push_tx = push_for_factory.clone();
                let store = store_for_executor.clone();
                let shutdown = eff_shutdown.clone();
                let shutdown_tx = eff_shutdown_tx.clone();
                async move {
                    effects_executor(mailbox, platform, push_tx, store, shutdown, shutdown_tx).await
                }
            },
            RestartPolicy::daemon_default(),
        );

        // M11 T1: the snapshot refresh pipeline — supervised like the other
        // actors, restarted with state (the store) intact.
        let snapshot_actor_handle =
            crate::snapshot::spawn_snapshot_actor(&registry, &snapshot_store, shutdown_rx.clone());

        // M53 T3: the process-based agent detector — its own supervised
        // actor over `platform.processes`, publishing to a bounded ring.
        let (agents_events, agents_actor_handle) =
            crate::agents::spawn_agent_detector_bundle(platform.clone(), shutdown_rx.clone());

        // M72 T1 (`docs/milestones/M72.md`): forward the process events
        // into the session registry — the CLI-session derivation input.
        // A plain task: it holds no state, and the actor restarts make the
        // registry the authority (the ring back-pressure is the design).
        let mut forward_shutdown = shutdown_rx.clone();
        let forward_registry = registry.clone();
        let mut agent_event_rx = agents_events.subscribe();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = crate::actors::supervisor::shutdown_signal(&mut forward_shutdown) => {
                        return;
                    }
                    event = agent_event_rx.recv() => match event {
                        Ok(braid_model::AgentProcessEvent::Started {
                            pid, agent_id, repo, at_ms, ..
                        }) => {
                            let registry = forward_registry.clone();
                            registry.tx
                                .send(RegistryMsg::SessionProcessObserved {
                                    agent_id,
                                    pid,
                                    repo,
                                    title: None,
                                    at_ms,
                                })
                                .ok(); // fire-and-forget: the actor owns the session bookkeeping.
                        }
                        Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                        Err(_) => return,
                    },
                }
            }
        });

        let watchdog_actors = watchdog_health_list([
            &registry_actor_handle,
            &effects_actor_handle,
            &snapshot_actor_handle,
            &agents_actor_handle,
        ]);
        let watchdog_shutdown = shutdown_rx.clone();
        let watchdog_handle = spawn_supervised(
            "watchdog",
            shutdown_rx.clone(),
            move || {
                let actors = watchdog_actors.clone();
                let shutdown = watchdog_shutdown.clone();
                async move { watchdog(shutdown, actors).await }
            },
            RestartPolicy::daemon_default(),
        );

        Ok(Self {
            registry,
            actors: ActorSet {
                registry: registry_actor_handle,
                effects: effects_actor_handle,
                snapshot: snapshot_actor_handle,
                agents: agents_actor_handle,
                watchdog: watchdog_handle,
            },
            agents: agents_events,
            cli_turns,
            shutdown_tx,
            socket_path: None,
        })
    }
}
