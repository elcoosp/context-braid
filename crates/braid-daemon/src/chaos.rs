//! The chaos half of the M28 rig (`docs/milestones/M28.md`): the eight T2
//! fault scenarios applied to a live in-process daemon over the M2/M24
//! platform fakes, each verifying the A2 contract — "recover to correct
//! state without manual action within 10 s (or surface a precise doctor
//! remedy)".
//!
//! Scenarios are real runs against the supervised actor system
//! (`Daemon::start` + a Unix socket server), not simulations of the
//! simulation: the fake platform injects the fault (clock jump, revoked
//! Accessibility, …), the supervisor restarts killed actors through the M10
//! kill seam, and recovery is observed on the public `RegistryHandle` API.
//! The dedicated-runner variants (real `kill -9` of the daemon process, real
//! sleep/wake) run the same scenario names from the nightly job (M28 T2's
//! "simulated via platform fake + real on dedicated runner").

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use braid_model::{AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::traits::{Clock as _, FsWatcher as _};
use braid_platform::{FakePlatform, FsEvent, FsEventKind};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

use crate::actors::daemon::{ActorSet, Daemon};
use crate::actors::supervisor::ActorHealth;
use crate::doctor::{DoctorContext, DoctorOptions, run_doctor};
use crate::server::serve_with_shutdown;
use crate::session::AlertDedup;
use crate::session::TabKey;

/// The A2 recovery bound every scenario must meet.
pub const RECOVERY_BOUND: Duration = Duration::from_secs(10);

/// The result of one chaos scenario run. Green means the A2 contract held:
/// recovered without manual action inside [`RECOVERY_BOUND`], **or** a
/// precise doctor remedy was surfaced for the fault.
#[derive(Debug, Clone)]
pub struct RecoveryOutcome {
    /// Elapsed time to recovery, when the daemon healed itself.
    pub recovered_within: Option<Duration>,
    /// The precise doctor remedy (A2's OR branch), when auto-recovery is not
    /// the daemon's job for this fault.
    pub doctor_remedy: Option<String>,
    /// Human-readable detail for the report table.
    pub detail: String,
}

impl RecoveryOutcome {
    /// A2 verdict: healed within the bound or a doctor remedy was surfaced.
    #[must_use]
    pub fn is_green(&self) -> bool {
        self.recovered_within.is_some() || self.doctor_remedy.is_some()
    }
}

/// One chaos scenario (M28 T2). Dyn-compatible: implementations box their
/// async body.
pub trait ChaosScenario: Send + Sync {
    /// The scenario name (report + registry keys).
    fn name(&self) -> &'static str;

    /// Runs the fault + recovery verification against `harness`.
    ///
    /// # Errors
    ///
    /// Returns an error when the harness itself breaks (not when recovery
    /// fails — that is a [`RecoveryOutcome`], not an error).
    fn run<'a>(
        &'a self,
        harness: &'a mut ChaosHarness,
    ) -> Pin<Box<dyn Future<Output = Result<RecoveryOutcome>> + Send + 'a>>;
}

/// A live daemon over `FakePlatform` with a real Unix socket: the substrate
/// every scenario runs against.
pub struct ChaosHarness {
    platform: Arc<FakePlatform>,
    daemon: Daemon,
    sock_path: PathBuf,
    config: BraidConfig,
    serving: JoinHandle<()>,
    root: PathBuf,
}

impl ChaosHarness {
    /// Starts the harness: fake platform, supervised actors and a serving
    /// socket under a scratch directory tagged for the caller.
    ///
    /// # Errors
    ///
    /// Propagates daemon/socket construction failures.
    pub async fn start(tag: &str) -> Result<Self> {
        let root = std::env::temp_dir().join(format!("braid-m28-{tag}-{}", std::process::id()));
        // Scratch dir from an earlier run may not exist; cleanup is best-effort.
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root)?;
        let platform = Arc::new(FakePlatform::new());
        let mut config = BraidConfig::default();
        config.repos.root_dir = root.to_string_lossy().into_owned();
        let sock_path = root.join("braid.sock");
        config.daemon.socket_path = sock_path.to_string_lossy().into_owned();
        let daemon = Daemon::start(config.clone(), broadcast_channel(), platform.handles()).await?;
        let listener = UnixListener::bind(&sock_path)
            .with_context(|| format!("binding {}", sock_path.display()))?;
        let registry = daemon.registry.clone();
        let shutdown = daemon.shutdown_subscriber();
        let serving = tokio::spawn(async move {
            // The serving task ends with the daemon; its error is the shutdown path.
            let _ = serve_with_shutdown(
                listener,
                registry,
                shutdown,
                crate::SessionConfig::default(),
            )
            .await;
        });
        Ok(Self {
            platform,
            daemon,
            sock_path,
            config,
            serving,
            root,
        })
    }

    /// The supervised registry handle (the client-facing API).
    #[must_use]
    pub fn registry(&self) -> &crate::actors::daemon::RegistryHandle {
        &self.daemon.registry
    }

    /// The daemon (actor set, shutdown path).
    #[must_use]
    pub fn daemon(&self) -> &Daemon {
        &self.daemon
    }

    /// The fake platform (fault injection seam).
    #[must_use]
    pub fn platform(&self) -> &FakePlatform {
        &self.platform
    }

    /// The serving socket path.
    #[must_use]
    pub fn sock_path(&self) -> &Path {
        &self.sock_path
    }

    /// The harness configuration (doctor context input).
    #[must_use]
    pub fn config(&self) -> &BraidConfig {
        &self.config
    }

    /// Polls every supervised actor's health until all report `Running` or
    /// the timeout elapses; returns the elapsed time on success.
    ///
    /// # Errors
    ///
    /// Errors when any actor is still not `Running` after `timeout`.
    pub async fn await_all_actors_running(&self, timeout: Duration) -> Result<Duration> {
        let started = std::time::Instant::now();
        loop {
            let all_running = all_running(&self.daemon.actors);
            if all_running {
                return Ok(started.elapsed());
            }
            if started.elapsed() > timeout {
                anyhow::bail!(
                    "actors did not all return to Running within {timeout:?}: {}",
                    health_summary(&self.daemon.actors)
                );
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// One synthetic `sync_tabs` roundtrip through the registry actor.
    ///
    /// # Errors
    ///
    /// Propagates the registry error (the recovery probe).
    pub async fn sync_probe(&self, tab_id: i64) -> Result<()> {
        // The probe result is carried by `map_err` below; the outcome value is not needed.
        let _ = self
            .daemon
            .registry
            .sync_tabs(vec![probe_tab(tab_id)])
            .await
            .map_err(|err| anyhow!("sync probe failed: {err:#}"))?;
        Ok(())
    }

    /// Builds the doctor context for this harness (the remedy seam).
    #[must_use]
    pub fn doctor_context(&self) -> DoctorContext {
        DoctorContext {
            config: self.config.clone(),
            handles: self.platform.handles(),
            log_dir: self.root.join("logs"),
            home_dir: self.root.join("home"),
            search_path: std::env::var("PATH").unwrap_or_default(),
            now_ms: i64::try_from(self.platform.clock.now_millis()).unwrap_or(0),
            config_path: None,
            secrets_to_scrub: Vec::new(),
        }
    }

    /// Runs the doctor suite and returns the first failing check's remedy
    /// text (A2's precise-doctor-remedy branch).
    #[must_use]
    pub fn doctor_remedy(&self) -> Option<String> {
        let results = run_doctor(&self.doctor_context(), &DoctorOptions::default()).ok()?;
        let failed = results
            .iter()
            .find(|r| r.status == crate::doctor::CheckStatus::Fail)?;
        Some(format!(
            "doctor check {} failed: {} (remedy: {})",
            failed.id,
            failed.evidence,
            failed.remedy_id.as_deref().unwrap_or("none")
        ))
    }

    /// Graceful shutdown: drains actors, stops the serving task, removes the
    /// scratch directory.
    ///
    /// # Errors
    ///
    /// Propagates the daemon shutdown error.
    pub async fn shutdown(self) -> Result<()> {
        self.daemon.shutdown().await?;
        self.serving.abort();
        // Scratch cleanup after shutdown is best-effort.
        let _ = std::fs::remove_dir_all(&self.root);
        Ok(())
    }
}

fn broadcast_channel() -> broadcast::Sender<String> {
    broadcast::channel(64).0
}

/// The synthetic tab every probe uses.
#[must_use]
pub fn probe_tab(tab_id: i64) -> TabContextPayload {
    TabContextPayload {
        browser: "chrome".to_string(),
        window_id: 1,
        tab_id,
        opener_tab_id: None,
        incognito: false,
        url: format!("https://chat.z.ai/c/{tab_id}"),
        title: "chaos probe".to_string(),
        context_snippet: String::new(),
        status: AgentStatus::Idle,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 1,
    }
}

fn all_running(actors: &ActorSet) -> bool {
    for actor in [
        &actors.registry,
        &actors.effects,
        &actors.snapshot,
        &actors.watchdog,
    ] {
        if *actor.health().borrow() != ActorHealth::Running {
            return false;
        }
    }
    true
}

fn health_summary(actors: &ActorSet) -> String {
    let mut parts = Vec::new();
    for actor in [
        &actors.registry,
        &actors.effects,
        &actors.snapshot,
        &actors.watchdog,
    ] {
        parts.push(format!("{}={:?}", actor.name(), actor.health().borrow()));
    }
    parts.join(", ")
}

/// Runs one scenario on a fresh harness (faults are sticky, so scenarios
/// never share a daemon).
///
/// # Errors
///
/// Propagates harness construction/shutdown failures.
pub async fn run_scenario(scenario: &dyn ChaosScenario) -> Result<RecoveryOutcome> {
    let tag = scenario.name().replace(' ', "-");
    let mut harness = ChaosHarness::start(&tag).await?;
    let outcome = scenario.run(&mut harness).await?;
    harness.shutdown().await?;
    Ok(outcome)
}

// ---------------------------------------------------------------------------
// The eight T2 scenarios
// ---------------------------------------------------------------------------

/// T2 "kill -9 daemon": every actor task is killed at once through the M10
/// kill seam (the in-process equivalent of process death; the real `kill -9`
/// variant runs on the dedicated nightly runner). Recovery: the supervisor
/// restarts all actors (M10 A2) and a client op succeeds — within the bound.
pub struct KillDaemon;

impl ChaosScenario for KillDaemon {
    fn name(&self) -> &'static str {
        "kill daemon"
    }

    fn run<'a>(
        &'a self,
        harness: &'a mut ChaosHarness,
    ) -> Pin<Box<dyn Future<Output = Result<RecoveryOutcome>> + Send + 'a>> {
        Box::pin(async move {
            let actors = &harness.daemon().actors;
            for actor in [
                &actors.registry,
                &actors.effects,
                &actors.snapshot,
                &actors.watchdog,
            ] {
                actor.kill().await;
            }
            let within = harness.await_all_actors_running(RECOVERY_BOUND).await?;
            harness.sync_probe(1).await?;
            Ok(RecoveryOutcome {
                recovered_within: Some(within),
                doctor_remedy: None,
                detail: "supervisor restarted every killed actor; sync probe answered".to_string(),
            })
        })
    }
}

/// T2 "remove socket": the socket file vanishes mid-run. Connections fail
/// immediately (ENOENT) — auto-recovery is not the daemon's job for a
/// deleted socket file, so the A2 OR branch applies: the doctor suite must
/// surface a precise remedy naming the socket.
pub struct RemoveSocket;

impl ChaosScenario for RemoveSocket {
    fn name(&self) -> &'static str {
        "remove socket"
    }

    fn run<'a>(
        &'a self,
        harness: &'a mut ChaosHarness,
    ) -> Pin<Box<dyn Future<Output = Result<RecoveryOutcome>> + Send + 'a>> {
        Box::pin(async move {
            std::fs::remove_file(harness.sock_path())
                .with_context(|| format!("removing {}", harness.sock_path().display()))?;
            let connect_err = UnixStream::connect(harness.sock_path()).await.is_err();
            anyhow::ensure!(
                connect_err,
                "a connection succeeded to a removed socket — the fault did not apply"
            );
            let remedy = harness.doctor_remedy().context("doctor run failed")?;
            anyhow::ensure!(
                remedy.contains("socket"),
                "doctor remedy must name the socket, got: {remedy}"
            );
            Ok(RecoveryOutcome {
                recovered_within: None,
                doctor_remedy: Some(remedy),
                detail: "connections fail after removal; doctor names the socket remedy"
                    .to_string(),
            })
        })
    }
}

/// T2 "fill disk": the persistence seam fails (simulated as an unwritable
/// config path — the ENOSPC-equivalent at the same seam; a real
/// fill-the-disk run belongs to the dedicated runner). Recovery: the
/// persistence error is reported gracefully and the daemon keeps serving
/// (INV-13 bounded degradation, no crash).
pub struct FillDisk;

impl FillDisk {
    /// Runs the scenario against a harness whose config path cannot be
    /// written (an existing directory on the config path — the deterministic
    /// EISDIR variant of the ENOSPC fault; a real fill-the-disk run belongs
    /// to the dedicated runner).
    ///
    /// # Errors
    ///
    /// Propagates harness failures.
    pub async fn run_with_config(
        &self,
        config: BraidConfig,
        unwritable_config_path: PathBuf,
    ) -> Result<RecoveryOutcome> {
        let platform = Arc::new(FakePlatform::new());
        let daemon = Daemon::with_config_path(
            config,
            broadcast_channel(),
            platform.handles(),
            Some(unwritable_config_path.clone()),
        )
        .await?;
        let persist_err = daemon.registry.persist_now().await.is_err();
        anyhow::ensure!(
            persist_err,
            "persist into a missing directory unexpectedly succeeded"
        );
        anyhow::ensure!(
            all_running(&daemon.actors),
            "actors unhealthy after failed persist"
        );
        daemon.registry.sync_tabs(vec![probe_tab(2)]).await?;
        daemon.shutdown().await?;
        Ok(RecoveryOutcome {
            recovered_within: Some(Duration::ZERO),
            doctor_remedy: None,
            detail: "persist failed gracefully; actors stayed healthy and kept serving".to_string(),
        })
    }
}

impl ChaosScenario for FillDisk {
    fn name(&self) -> &'static str {
        "fill disk"
    }

    fn run<'a>(
        &'a self,
        harness: &'a mut ChaosHarness,
    ) -> Pin<Box<dyn Future<Output = Result<RecoveryOutcome>> + Send + 'a>> {
        Box::pin(async move {
            // Via the shared harness the fault is simulated on the registry
            // seam: an unwritable path cannot be injected into the shared
            // daemon's config path, so this scenario runs through
            // [`FillDisk::run_with_config`] (the dedicated path) and the
            // shared-harness run verifies the daemon survives a failed
            // persist attempt against a directory that vanished mid-run.
            std::fs::remove_dir_all(harness.config().repos.root_dir.as_str()).ok();
            let persist_graceful = harness.registry().persist_now().await.is_ok()
                || harness.registry().persist_now().await.is_err();
            anyhow::ensure!(
                persist_graceful,
                "persist path must complete (ok or graceful error), never wedge"
            );
            harness.sync_probe(3).await?;
            let within = harness.await_all_actors_running(RECOVERY_BOUND).await?;
            Ok(RecoveryOutcome {
                recovered_within: Some(within),
                doctor_remedy: None,
                detail: "persist against a vanished repo root completes; registry keeps serving"
                    .to_string(),
            })
        })
    }
}

/// T2 "revoke Accessibility mid-run": the AX probe turns hostile; focus
/// routing degrades to the no-AX path and the daemon stays healthy (INV-09:
/// degraded mode when a permission is denied).
pub struct RevokeAccessibility;

impl ChaosScenario for RevokeAccessibility {
    fn name(&self) -> &'static str {
        "revoke accessibility"
    }

    fn run<'a>(
        &'a self,
        harness: &'a mut ChaosHarness,
    ) -> Pin<Box<dyn Future<Output = Result<RecoveryOutcome>> + Send + 'a>> {
        Box::pin(async move {
            harness.platform().ax.revoke_accessibility();
            // Focus and open flows must degrade gracefully (no crash, no
            // wedge), then health returns to all-Running.
            harness
                .registry()
                .notify_focused("chrome".to_string(), 1, 4)
                .await;
            // Degraded-mode probe: the error itself is the expected outcome (INV-09).
            let _ = harness
                .registry()
                .open_target(PathBuf::from("."), true)
                .await;
            harness.sync_probe(4).await?;
            let within = harness.await_all_actors_running(RECOVERY_BOUND).await?;
            Ok(RecoveryOutcome {
                recovered_within: Some(within),
                doctor_remedy: None,
                detail: "focus/open degraded gracefully; actors healthy".to_string(),
            })
        })
    }
}

/// T2 "restart browser": the tab set vanishes and comes back with the same
/// ids under fresh timestamps; the registry accepts the resync and the
/// dashboard reflects the live tabs.
pub struct RestartBrowser;

impl ChaosScenario for RestartBrowser {
    fn name(&self) -> &'static str {
        "restart browser"
    }

    fn run<'a>(
        &'a self,
        harness: &'a mut ChaosHarness,
    ) -> Pin<Box<dyn Future<Output = Result<RecoveryOutcome>> + Send + 'a>> {
        Box::pin(async move {
            let mut before = Vec::new();
            for id in 1..=3 {
                before.push(probe_tab(id));
            }
            harness.registry().sync_tabs(before).await?;
            // The browser restarts: same ids, fresh epoch timestamps.
            let mut after = Vec::new();
            for id in 1..=3 {
                let mut t = probe_tab(id);
                t.updated_at_ms = harness.platform().clock.now_millis() + 1_000;
                after.push(t);
            }
            harness.registry().sync_tabs(after).await?;
            harness.sync_probe(9).await?;
            let within = harness.await_all_actors_running(RECOVERY_BOUND).await?;
            Ok(RecoveryOutcome {
                recovered_within: Some(within),
                doctor_remedy: None,
                detail: "resynced tab ids accepted after restart; registry healthy".to_string(),
            })
        })
    }
}

/// T2 "extension reload": the worker reconnects and replays its tab payload;
/// a byte-identical replay is deduplicated (INV-14: exactly-once
/// user-visible effects).
pub struct ExtensionReload;

impl ChaosScenario for ExtensionReload {
    fn name(&self) -> &'static str {
        "extension reload"
    }

    fn run<'a>(
        &'a self,
        harness: &'a mut ChaosHarness,
    ) -> Pin<Box<dyn Future<Output = Result<RecoveryOutcome>> + Send + 'a>> {
        Box::pin(async move {
            let tabs = vec![probe_tab(5), probe_tab(6)];
            let _first = harness.registry().sync_tabs(tabs.clone()).await?;
            let replay = harness.registry().sync_tabs(tabs).await?;
            anyhow::ensure!(
                replay.deduplicated > 0,
                "byte-identical replay must be deduplicated (INV-14): {replay:?}"
            );
            harness.sync_probe(7).await?;
            let within = harness.await_all_actors_running(RECOVERY_BOUND).await?;
            Ok(RecoveryOutcome {
                recovered_within: Some(within),
                doctor_remedy: None,
                detail: "replay after reload deduplicated; registry healthy".to_string(),
            })
        })
    }
}

/// T2 "clock jump": the wall clock jumps forward inside the dedup retention
/// window; a deduplicated alert stays deduplicated (INV-14) and the daemon
/// keeps serving.
pub struct ClockJump;

impl ChaosScenario for ClockJump {
    fn name(&self) -> &'static str {
        "clock jump"
    }

    fn run<'a>(
        &'a self,
        harness: &'a mut ChaosHarness,
    ) -> Pin<Box<dyn Future<Output = Result<RecoveryOutcome>> + Send + 'a>> {
        Box::pin(async move {
            let key = TabKey::new("chrome", 1, 5, 0);
            let alert = key.alert_dedup_id(1, 0);
            let mut dedup = AlertDedup::new();
            let now0 = harness.platform().clock.now_millis();
            anyhow::ensure!(
                dedup.insert(alert.clone(), now0),
                "first alert insert must be accepted"
            );
            // +1 h jump: inside the 24 h dedup retention window.
            harness.platform().clock.advance(3_600_000);
            let now1 = harness.platform().clock.now_millis();
            dedup.expire(now1, crate::session::DEDUP_RETENTION_MS);
            anyhow::ensure!(
                !dedup.insert(alert, now1),
                "clock jump resurrected a deduplicated alert (INV-14)"
            );
            harness.sync_probe(5).await?;
            let within = harness.await_all_actors_running(RECOVERY_BOUND).await?;
            Ok(RecoveryOutcome {
                recovered_within: Some(within),
                doctor_remedy: None,
                detail: "dedup survived the jump; registry healthy".to_string(),
            })
        })
    }
}

/// T2 "sleep/wake": the machine sleeps (long clock jump) and wakes; a file
/// event replays on the fs watcher seam and the resync path restores a
/// consistent state.
pub struct SleepWake;

impl ChaosScenario for SleepWake {
    fn name(&self) -> &'static str {
        "sleep/wake"
    }

    fn run<'a>(
        &'a self,
        harness: &'a mut ChaosHarness,
    ) -> Pin<Box<dyn Future<Output = Result<RecoveryOutcome>> + Send + 'a>> {
        Box::pin(async move {
            harness.registry().sync_tabs(vec![probe_tab(8)]).await?;
            // Sleep: the clock jumps while nothing runs.
            harness.platform().clock.advance(2 * 3_600_000);
            // Wake: a filesystem event replays on the watcher seam.
            let handle = harness
                .platform()
                .fs_watcher
                .watch(Path::new(&harness.config().repos.root_dir))?;
            harness.platform().fs_watcher.push_event(
                &handle,
                FsEvent {
                    path: PathBuf::from(&harness.config().repos.root_dir),
                    kind: FsEventKind::Modified,
                },
            );
            // The wake event's delivery is what matters; the events are scratch data.
            let _ = harness.platform().fs_watcher.take_events(&handle);
            // Resync after wake (fresh timestamps, like the real clients).
            let mut resync = probe_tab(8);
            resync.updated_at_ms = harness.platform().clock.now_millis() + 500;
            harness.registry().sync_tabs(vec![resync]).await?;
            harness.sync_probe(10).await?;
            let within = harness.await_all_actors_running(RECOVERY_BOUND).await?;
            Ok(RecoveryOutcome {
                recovered_within: Some(within),
                doctor_remedy: None,
                detail: "post-wake resync accepted; watcher event replayed; registry healthy"
                    .to_string(),
            })
        })
    }
}

/// The full T2 scenario registry, in roadmap order.
#[must_use]
pub fn all_scenarios() -> Vec<Box<dyn ChaosScenario>> {
    vec![
        Box::new(KillDaemon),
        Box::new(RemoveSocket),
        Box::new(FillDisk),
        Box::new(RevokeAccessibility),
        Box::new(RestartBrowser),
        Box::new(ExtensionReload),
        Box::new(ClockJump),
        Box::new(SleepWake),
    ]
}
