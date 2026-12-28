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
use braid_platform::FakePlatform;
use braid_platform::traits::Clock as _;
use tokio::net::UnixListener;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

use crate::actors::daemon::{ActorSet, Daemon};
use crate::actors::supervisor::ActorHealth;
use crate::doctor::{DoctorContext, DoctorOptions, run_doctor};
use crate::server::serve_with_shutdown;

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
            .sync_tabs(
                vec![probe_tab(tab_id)],
                braid_proto::DEFAULT_PROFILE_ID.to_string(),
            )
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
            drop_config_path: None,
            secret_store: None,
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

pub(crate) fn broadcast_channel() -> broadcast::Sender<String> {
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
        // M35 A3: the probe URL comes from the platform registry, never a
        // host literal.
        url: format!(
            "https://chat.{}/c/{tab_id}",
            braid_platform::platform_registry::PLATFORMS
                .iter()
                .find(|platform| platform.id == "zai")
                .and_then(|platform| platform.hosts.first())
                .copied()
                .unwrap_or_default(),
        ),
        title: "chaos probe".to_string(),
        context_snippet: String::new(),
        status: AgentStatus::Idle,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 1,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

pub(crate) fn all_running(actors: &ActorSet) -> bool {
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

pub(crate) fn health_summary(actors: &ActorSet) -> String {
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

/// The eight concrete T2 scenarios live in [`crate::chaos_scenarios`]; every
/// public path is re-exported here so the M28 public API is unchanged.
pub use crate::chaos_scenarios::{
    ClockJump, ExtensionReload, FillDisk, KillDaemon, RemoveRunDir, RemoveSocket, RestartBrowser,
    RevokeAccessibility, SleepWake, all_scenarios,
};
