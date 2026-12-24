//! The daemon bundle (M10 T1/T3, `docs/milestones/M10.md`): the client-side
//! [`RegistryHandle`], the supervised actor set (registry actor, effects
//! executor, watchdog heartbeat) and the graceful-shutdown path (drain,
//! persist, remove socket).

pub use crate::actors::daemon_start::WATCHDOG_HEARTBEAT;
use crate::actors::registry::{CaptureReportSummary, ConfigView, RegistryMsg, TabSyncOutcome};
use crate::actors::supervisor::{ActorHealth, SupervisedActor};
use crate::agents::AgentEventsHandle;
use crate::state::{DashboardInputs, RepoMatch};
use anyhow::Result;
use braid_model::{ProjectWorkspace, TabContextPayload};
use braid_platform::PlatformHandles;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tracing::{info, warn};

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
    /// M111 T1: live `notify.subscribe` connections (the authenticated app
    /// delivery channel). The routing notifier reads it to decide the
    /// app-channel vs helper-fallback delivery; the connection loop updates
    /// it on subscribe and close (REQ-036).
    pub notify_app_clients: Arc<std::sync::atomic::AtomicUsize>,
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

    /// Applies an IPC `capture_report` (M132 T4, `docs/milestones/M132.md`):
    /// records the artifact-capture outcomes in the bounded ledger and
    /// returns the summary counts.
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the
    /// handler rejected the report.
    pub async fn capture_report(
        &self,
        outcomes: Vec<braid_proto::CaptureOutcome>,
    ) -> Result<CaptureReportSummary> {
        self.call(|reply| RegistryMsg::CaptureReport { outcomes, reply })
            .await?
            .map_err(|err| anyhow::anyhow!(err))
    }

    /// The aggregate capture counters over the bounded ledger (M132 T4
    /// operator/doctor seam). Zeroes while the actor is unavailable.
    pub async fn capture_summary(&self) -> CaptureReportSummary {
        self.call(|reply| RegistryMsg::CaptureSummary { reply })
            .await
            .unwrap_or(CaptureReportSummary {
                recorded: 0,
                captured: 0,
                skipped: 0,
            })
    }

    /// The bounded capture ledger, oldest first (M132 T4 operator seam).
    pub async fn capture_ring(&self) -> Vec<braid_proto::CaptureOutcome> {
        self.call(|reply| RegistryMsg::CaptureEventRing { reply })
            .await
            .unwrap_or_default()
    }

    /// Records an IPC `deliver_context_report` (M146,
    /// `docs/milestones/M146.md`): the worker's honest receipt for one
    /// pushed `deliver_context` command, recorded in the bounded ledger.
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the
    /// handler rejected the report.
    pub async fn deliver_context_report(
        &self,
        outcome: braid_proto::DeliverContextOutcome,
    ) -> Result<crate::actors::registry_msg::DeliverReportSummary> {
        self.call(|reply| RegistryMsg::DeliverContextReport { outcome, reply })
            .await?
            .map_err(|err| anyhow::anyhow!(err))
    }

    /// The aggregate deliver counters over the bounded ledger (M146
    /// operator/doctor seam). Zeroes while the actor is unavailable.
    pub async fn deliver_context_summary(
        &self,
    ) -> crate::actors::registry_msg::DeliverReportSummary {
        self.call(|reply| RegistryMsg::DeliverContextSummary { reply })
            .await
            .unwrap_or(crate::actors::registry_msg::DeliverReportSummary {
                recorded: 0,
                delivered: 0,
                degraded: 0,
            })
    }

    /// The bounded deliver ledger, oldest first (M146 operator seam).
    pub async fn deliver_context_ring(&self) -> Vec<braid_proto::DeliverContextOutcome> {
        self.call(|reply| RegistryMsg::DeliverEventRing { reply })
            .await
            .unwrap_or_default()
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

    /// Arms (never clears) the snooze window for one repository from an
    /// M113 preset (`docs/milestones/M113.md` T2) and reports the effective
    /// `snoozed_until_ms`.
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the
    /// handler rejected the request.
    pub async fn snooze_repo(
        &self,
        repo_name: String,
        preset: braid_model::snooze::SnoozePreset,
    ) -> Result<u64> {
        self.call(|reply| RegistryMsg::Snooze {
            repo_name,
            preset,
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

    /// M116 T2 (`docs/milestones/M116.md`): the attention inbox's honest
    /// snapshot — the active queue in the shared order plus the badge
    /// counts (the `inbox.list` read).
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the
    /// handler rejected the request.
    pub async fn inbox_list(&self) -> Result<braid_proto::v2::InboxListResult> {
        self.call(|reply| RegistryMsg::InboxList { reply })
            .await?
            .map_err(|err| anyhow::anyhow!(err))
    }

    /// M116 T2: acknowledges one attention item (the E action); `false`
    /// answers an unknown or already-resolved id honestly (INV-15).
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the
    /// handler rejected the request.
    pub async fn inbox_ack(&self, id: String) -> Result<braid_proto::v2::InboxAckResult> {
        self.call(|reply| RegistryMsg::InboxAck { id, reply })
            .await?
            .map_err(|err| anyhow::anyhow!(err))
    }

    /// M116 T2: parks one attention item until an M113 preset's bound (the
    /// S action) and reports the return time.
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the
    /// handler rejected the request.
    pub async fn inbox_snooze(
        &self,
        id: String,
        preset: braid_model::snooze::SnoozePreset,
    ) -> Result<braid_proto::v2::InboxSnoozeResult> {
        self.call(|reply| RegistryMsg::InboxSnooze { id, preset, reply })
            .await?
            .map_err(|err| anyhow::anyhow!(err))
    }

    /// M117 A1 (`docs/milestones/M117.md`): the Focus Filter intent's
    /// apply/revert — engages or clears the Focus overlay on the
    /// notification config. One actor message, so the switched set is
    /// live for the very next delivery decision (the plan's 1 s bound is
    /// this round trip, not a reload wait).
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the
    /// mapped preset does not exist (the coded `E3003`).
    pub async fn apply_focus_mode(
        &self,
        mode: String,
        active: bool,
    ) -> Result<braid_proto::v2::NotificationsFocusResult> {
        self.call(|reply| RegistryMsg::ApplyFocusMode {
            mode,
            active,
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// Validates and applies one config update (M10 T2 + the M114 sound
    /// keys riding the M13 sink struct); persists through the executor and
    /// reports the changed keys.
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the
    /// handler rejected the request.
    pub async fn update_config(
        &self,
        update: crate::commands::ConfigUpdate,
    ) -> Result<Vec<String>> {
        self.call(|reply| RegistryMsg::UpdateConfig { update, reply })
            .await?
            .map_err(|err| anyhow::anyhow!(err))
    }

    /// M114 T2 (`docs/milestones/M114.md`: "In-app preview in settings"):
    /// delivers the sound preview banner for the requested kind through
    /// the production notifier and answers the resolved sound.
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the
    /// preview could not be built.
    pub async fn sound_preview(
        &self,
        kind: braid_platform::AlertKind,
    ) -> Result<braid_proto::v2::SoundPreviewResult> {
        self.call(|reply| RegistryMsg::SoundPreview { kind, reply })
            .await?
            .map_err(|err| anyhow::anyhow!(err))
    }

    /// M91 T4 ("Quit completely"): asks the daemon to drain through the
    /// same graceful path the signal handlers use. Returns once the quit
    /// effect is enqueued (the ack must not wait on the teardown).
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable.
    pub async fn quit_daemon(&self) -> Result<()> {
        self.call(|reply| RegistryMsg::QuitDaemon { reply })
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
        remote: Option<braid_platform::workspace_parse::RemoteWorkspace>,
        uid: Option<u32>,
    ) -> Result<braid_proto::v2::AspReportResult> {
        self.call(|reply| crate::actors::registry::RegistryMsg::AspReport {
            params,
            repo,
            uid,
            remote,
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }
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
    /// M153: the CLI turn-boundary ring — the capture worker subscribes
    /// to the same handle the registry actor publishes to.
    pub cli_turns: crate::cli_capture::CliTurnSignalsHandle,
    pub(crate) shutdown_tx: watch::Sender<bool>,
    pub(crate) socket_path: Option<PathBuf>,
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
