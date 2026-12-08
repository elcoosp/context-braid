//! The daemon bundle (M10 T1/T3, `docs/milestones/M10.md`): the client-side
//! [`RegistryHandle`], the supervised actor set (registry actor, effects
//! executor, watchdog heartbeat) and the graceful-shutdown path (drain,
//! persist, remove socket).

use crate::actors::effects::Effect;
use crate::actors::effects::effects_executor;
use crate::actors::registry::{ConfigView, RegistryMsg, TabSyncOutcome, registry_actor};
use crate::actors::supervisor::{
    ActorHealth, RestartPolicy, SupervisedActor, shutdown_signal, spawn_supervised,
};
use crate::agents::AgentEventsHandle;
use crate::state::{DaemonState, DashboardInputs, RepoMatch};
use anyhow::Result;
use braid_model::{BraidConfig, ProjectWorkspace, TabContextPayload};
use braid_platform::PlatformHandles;
use braid_store::BraidStore;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{Mutex, broadcast, mpsc, oneshot, watch};
use tracing::{info, warn};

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

/// Client-side handle to the registry actor: typed async methods that send a
/// [`RegistryMsg`] and await the reply. Cloning is cheap; every connection
/// task holds its own clone.
#[derive(Clone)]
pub struct RegistryHandle {
    /// Actor mailbox (`pub(crate)` so the split `daemon_audit` impl block
    /// keeps sending fire-and-forget messages).
    pub(crate) tx: mpsc::UnboundedSender<RegistryMsg>,
    /// Server clock (envelope timestamps, `session.ping`).
    pub clock: Arc<dyn braid_platform::Clock>,
    /// Platform capability bundle for I/O the handler layer performs itself
    /// (frontmost window capture for the cycle decision).
    pub platform: PlatformHandles,
    /// Push broadcast (legacy v1 subscriptions and the §7 pump).
    pub push_tx: broadcast::Sender<String>,
    /// Dashboard version (M8 subscription coalescing).
    pub dashboard_changes: Arc<watch::Sender<u64>>,
    /// Published dashboard snapshots (M11): `dashboard.get` serves this
    /// store lock-free instead of recomposing per request.
    pub snapshot: Arc<crate::snapshot::SnapshotStore>,
}

impl RegistryHandle {
    pub(crate) async fn call<T>(
        &self,
        build: impl FnOnce(oneshot::Sender<T>) -> RegistryMsg,
    ) -> Result<T> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(build(reply_tx))
            .map_err(|_| anyhow::anyhow!("registry actor is not running"))?;
        reply_rx
            .await
            .map_err(|_| anyhow::anyhow!("registry actor dropped the reply"))
    }

    /// Applies an IPC `notify_tab_focused` (pure registry mutation).
    pub async fn notify_focused(
        &self,
        browser: String,
        profile_id: String,
        window_id: i64,
        tab_id: i64,
    ) {
        let _ = self
            .call(|reply| RegistryMsg::NotifyFocused {
                browser,
                profile_id,
                window_id,
                tab_id,
                reply,
            })
            .await;
    }

    /// Applies an IPC `sync_tabs` burst and reports the H-062 split.
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the handler
    /// rejected the request.
    pub async fn sync_tabs(
        &self,
        tabs: Vec<TabContextPayload>,
        profile: String,
    ) -> Result<TabSyncOutcome> {
        self.call(|reply| RegistryMsg::SyncTabs {
            tabs,
            profile,
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// Focuses one tab (M0 `focus_tab` semantics, I/O via the executor).
    pub async fn focus_tab(&self, tab: TabContextPayload, profile: String) {
        let _ = self
            .call(|reply| RegistryMsg::FocusTab {
                tab,
                profile,
                reply,
            })
            .await;
    }

    /// Focuses the requested tab inside an off-actor assembled dashboard and
    /// learns the tab→repo matches from the same pass.
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the handler
    /// rejected the request.
    pub async fn focus_target(
        &self,
        browser: String,
        profile_id: String,
        window_id: i64,
        tab_id: i64,
        learned: Vec<RepoMatch>,
        projects: Vec<ProjectWorkspace>,
    ) -> Result<()> {
        self.call(|reply| RegistryMsg::FocusTarget {
            browser,
            profile_id,
            window_id,
            tab_id,
            learned,
            projects,
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// Applies the cycle decision for an assembled dashboard.
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the handler
    /// rejected the request.
    pub async fn cycle_project(
        &self,
        repo_name: Option<String>,
        projects: Vec<ProjectWorkspace>,
        frontmost: crate::commands::Frontmost,
    ) -> Result<()> {
        self.call(|reply| RegistryMsg::CycleProject {
            repo_name,
            projects,
            frontmost,
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// Applies the jump-next-alert decision for an assembled dashboard.
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the handler
    /// rejected the request.
    pub async fn jump_next_alert(&self, projects: Vec<ProjectWorkspace>) -> Result<()> {
        self.call(|reply| RegistryMsg::JumpNextAlert { projects, reply })
            .await?
            .map_err(|err| anyhow::anyhow!(err))
    }

    /// Toggles the mute window and reports the effective `muted_until_ms`.
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the handler
    /// rejected the request.
    pub async fn toggle_mute(&self, repo_name: String, duration_ms: u64) -> Result<u64> {
        self.call(|reply| RegistryMsg::ToggleMute {
            repo_name,
            duration_ms,
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// M77 T3 (`docs/milestones/M77.md`): records the receipts visit for
    /// one repository and reports the stamp the highlight marks from.
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the
    /// handler rejected the request.
    pub async fn receipts_seen(&self, repo: String) -> Result<braid_proto::v2::ReceiptsSeenResult> {
        self.call(|reply| RegistryMsg::ReceiptsSeen { repo, reply })
            .await?
            .map_err(|err| anyhow::anyhow!(err))
    }

    /// Validates and applies `update_config`; persists through the executor
    /// and reports the changed keys.
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the handler
    /// rejected the request.
    pub async fn update_config(
        &self,
        auto_download_zip: Option<bool>,
        favorite_editor: Option<String>,
        notify_when_focused: Option<bool>,
        terminal: Option<String>,
    ) -> Result<Vec<String>> {
        self.call(|reply| RegistryMsg::UpdateConfig {
            auto_download_zip,
            favorite_editor,
            notify_when_focused,
            terminal,
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// Validates and applies `set_repos_root` (persisted via the executor).
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the handler
    /// rejected the request.
    pub async fn set_repos_root(&self, root_dir: String) -> Result<()> {
        self.call(|reply| RegistryMsg::SetReposRoot { root_dir, reply })
            .await?
            .map(|_keys| ())
            .map_err(|err| anyhow::anyhow!(err))
    }

    /// Read-only configuration view (`config.get` / v1 `sync_config`).
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the handler
    /// rejected the request.
    pub async fn config_view(&self) -> Result<ConfigView> {
        self.call(|reply| RegistryMsg::ConfigView { reply }).await
    }

    /// Cheap input snapshot for the off-actor dashboard assembly (H-026).
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the handler
    /// rejected the request.
    pub async fn dashboard_inputs(&self) -> Result<DashboardInputs> {
        self.call(|reply| RegistryMsg::DashboardInputs { reply })
            .await
    }

    /// Opens a validated repository target (I/O via the executor).
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the handler
    /// rejected the request.
    pub async fn open_target(&self, canonical: PathBuf, as_editor: bool) -> Result<()> {
        self.call(|reply| RegistryMsg::OpenTarget {
            canonical,
            as_editor,
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// Serves the published dashboard snapshot (M11 T3): O(1) `Arc` load,
    /// bounded catch-up wait when a change is pending.
    ///
    /// # Errors
    ///
    /// Returns an error when the snapshot wait subscriber cannot be created
    /// (a stopped refresh pipeline); the snapshot itself is always served.
    pub async fn dashboard_snapshot(&self) -> Result<Arc<Vec<ProjectWorkspace>>> {
        crate::snapshot::dashboard_snapshot(self).await
    }

    /// Applies one `asp.report` (M54 T2, `docs/milestones/M54.md`): the
    /// peer uid is the value the M9 admission audit recorded; rejections
    /// carry their registry code as the `Ennnn` wire prefix (M29 T3) so the
    /// router emits the coded error envelope.
    ///
    /// # Errors
    ///
    /// Returns the coded rejection (`E3004` bounds, `E4005` rate budget) or
    /// an actor-availability error.
    pub async fn asp_report(
        &self,
        params: braid_proto::v2::AspReportParams,
        repo: Option<PathBuf>,
        uid: Option<u32>,
    ) -> Result<braid_proto::v2::AspReportResult> {
        self.call(|reply| crate::actors::registry::RegistryMsg::AspReport {
            params,
            repo,
            uid,
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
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

/// The supervised daemon bundle (M10 T1/T3): registry actor, effects
/// executor and watchdog heartbeat, plus the graceful-shutdown path.
pub struct Daemon {
    /// The registry handle every connection task and test drives.
    pub registry: RegistryHandle,
    /// The supervised actors (A2 kill/restart seam lives here).
    pub actors: ActorSet,
    /// Agent lifecycle events (`process.agent.started/stopped`, M53 T3):
    /// subscribe for CLI-agent detection.
    pub agents: AgentEventsHandle,
    shutdown_tx: watch::Sender<bool>,
    socket_path: Option<PathBuf>,
}

/// The supervised actor set of one daemon.
pub struct ActorSet {
    /// Owns the session/tab/policy state.
    pub registry: SupervisedActor,
    /// Performs focus/push/persist I/O.
    pub effects: SupervisedActor,
    /// Recomposes and publishes dashboard snapshots (M11 T1).
    pub snapshot: SupervisedActor,
    /// Detects CLI-agent processes and publishes lifecycle events (M53 T3).
    pub agents: SupervisedActor,
    /// Logs periodic health snapshots (T3 watchdog heartbeat).
    pub watchdog: SupervisedActor,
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
        let mut state =
            DaemonState::with_config_path(config, push_tx.clone(), platform.clone(), config_path);
        if let Some(store) = &store {
            state
                .rehydrate_from_store(store.as_ref())
                .map_err(|err| anyhow::anyhow!("rehydrating durable state: {err:#}"))?;
        }
        state.store = store.clone();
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
        let registry = RegistryHandle {
            tx: reg_tx,
            clock: Arc::clone(&platform.clock),
            platform: platform.clone(),
            push_tx,
            dashboard_changes,
            snapshot: Arc::clone(&snapshot_store),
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
        let effects_actor_handle = spawn_supervised(
            "effects",
            shutdown_rx.clone(),
            move || {
                let mailbox = Arc::clone(&eff_mailbox_for_factory);
                let platform = platform_for_factory.clone();
                let push_tx = push_for_factory.clone();
                let store = store_for_executor.clone();
                let shutdown = eff_shutdown.clone();
                async move { effects_executor(mailbox, platform, push_tx, store, shutdown).await }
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
                        Ok(_) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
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
            shutdown_tx,
            socket_path: None,
        })
    }

    /// Pins the socket path so [`shutdown`](Self::shutdown) removes it (T3).
    pub fn with_socket_path(&mut self, path: PathBuf) -> &mut Self {
        self.socket_path = Some(path);
        self
    }

    /// A shutdown signal receiver for the accept loop.
    #[must_use]
    pub fn shutdown_subscriber(&self) -> watch::Receiver<bool> {
        self.shutdown_tx.subscribe()
    }

    /// Graceful shutdown (M10 T3): persist the configuration through the
    /// registry actor, signal every actor to drain, wait for them to stop
    /// and remove the socket file.
    ///
    /// # Errors
    ///
    /// Returns an error when the configuration persist fails.
    pub async fn shutdown(&self) -> Result<()> {
        // Persist first, while connections are still being served.
        match tokio::time::timeout(
            std::time::Duration::from_secs(2),
            self.registry.persist_now(),
        )
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(err)) => warn!("config persist during shutdown failed: {err:#}"),
            Err(_) => warn!("config persist during shutdown timed out"),
        }
        self.shutdown_tx.send_replace(true);
        self.wait_for_stop(&self.actors.registry).await;
        self.wait_for_stop(&self.actors.effects).await;
        self.wait_for_stop(&self.actors.snapshot).await;
        self.wait_for_stop(&self.actors.agents).await;
        self.wait_for_stop(&self.actors.watchdog).await;
        if let Some(sock) = &self.socket_path {
            match std::fs::remove_file(sock) {
                Ok(()) => info!(socket = %sock.display(), "socket removed on shutdown"),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => warn!("socket removal failed: {err}"),
            }
        }
        Ok(())
    }

    async fn wait_for_stop(&self, actor: &SupervisedActor) {
        let health = actor.health();
        for _ in 0..100 {
            if matches!(*health.borrow(), ActorHealth::Stopped) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        warn!(
            "actor {} did not report Stopped within the grace period",
            actor.name()
        );
    }
}
