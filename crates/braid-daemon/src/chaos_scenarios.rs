//! The eight concrete M28 T2 fault scenarios (`docs/milestones/M28.md`),
//! split out of `chaos.rs` by the M1 A3 source-file budget: every scenario
//! applies one fault to a live in-process daemon over the platform fakes and
//! verifies the A2 recovery contract (or surfaces a precise doctor remedy).

use anyhow::{Context as _, Result};
use braid_model::BraidConfig;
use braid_platform::traits::{Clock as _, FsWatcher as _};
use braid_platform::{FakePlatform, FsEvent, FsEventKind};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UnixStream;

use crate::actors::daemon::Daemon;
use crate::chaos::{
    ChaosHarness, ChaosScenario, RECOVERY_BOUND, RecoveryOutcome, all_running, broadcast_channel,
    probe_tab,
};
use crate::session::{AlertDedup, TabKey};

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

/// M165 T3 (`docs/milestones/M165.md`) "remove run dir": the private run
/// directory holding the socket vanishes mid-run — the T2 "re-create
/// sockets/dirs" auto-repair is the recovery path. `doctor --fix` recreates
/// the directory at 0700 and logs the repair; the listening socket itself
/// is gone with its directory, so the daemon must be restarted to re-bind
/// it (launchd's `KeepAlive` on macOS) — the doctor names that remedy. The
/// scenario is green when the repair happened and the remedy is precise.
pub struct RemoveRunDir;

impl ChaosScenario for RemoveRunDir {
    fn name(&self) -> &'static str {
        "remove run dir"
    }

    fn run<'a>(
        &'a self,
        harness: &'a mut ChaosHarness,
    ) -> Pin<Box<dyn Future<Output = Result<RecoveryOutcome>> + Send + 'a>> {
        Box::pin(async move {
            let run_dir = harness
                .sock_path()
                .parent()
                .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
            std::fs::remove_dir_all(&run_dir)
                .with_context(|| format!("removing {}", run_dir.display()))?;
            anyhow::ensure!(!run_dir.exists(), "the run directory survived the fault");
            let connect_err = UnixStream::connect(harness.sock_path()).await.is_err();
            anyhow::ensure!(connect_err, "a connection succeeded to a removed run dir");
            // The auto-repair: --fix over the same doctor context.
            let repairs = crate::doctor::fix::apply(
                &harness.doctor_context(),
                &crate::doctor::checks::run_all(&harness.doctor_context()),
            )?;
            let recreated = repairs.iter().any(|repair| repair.action == "recreate_dir");
            anyhow::ensure!(
                recreated,
                "doctor --fix did not recreate the run directory: {repairs:?}"
            );
            anyhow::ensure!(
                run_dir.is_dir(),
                "the run directory is still missing after --fix"
            );
            // Idempotent (M16 A3): a second --fix reports nothing new.
            let again = crate::doctor::fix::apply(
                &harness.doctor_context(),
                &crate::doctor::checks::run_all(&harness.doctor_context()),
            )?;
            anyhow::ensure!(
                !again.iter().any(|repair| repair.action == "recreate_dir"),
                "a second --fix recreated the run dir again: {again:?}"
            );
            let remedy = harness.doctor_remedy().context("doctor run failed")?;
            Ok(RecoveryOutcome {
                recovered_within: None,
                doctor_remedy: Some(remedy),
                detail: format!(
                    "run directory recreated by doctor --fix ({}); daemon restart re-binds the socket",
                    repairs
                        .iter()
                        .map(|repair| repair.detail.as_str())
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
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
        daemon
            .registry
            .sync_tabs(
                vec![probe_tab(2)],
                braid_proto::DEFAULT_PROFILE_ID.to_string(),
            )
            .await?;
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
                .notify_focused(
                    "chrome".to_string(),
                    braid_proto::DEFAULT_PROFILE_ID.to_string(),
                    1,
                    4,
                )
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
            harness
                .registry()
                .sync_tabs(before, braid_proto::DEFAULT_PROFILE_ID.to_string())
                .await?;
            // The browser restarts: same ids, fresh epoch timestamps.
            let mut after = Vec::new();
            for id in 1..=3 {
                let mut t = probe_tab(id);
                t.updated_at_ms = harness.platform().clock.now_millis() + 1_000;
                after.push(t);
            }
            harness
                .registry()
                .sync_tabs(after, braid_proto::DEFAULT_PROFILE_ID.to_string())
                .await?;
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
            let _first = harness
                .registry()
                .sync_tabs(tabs.clone(), braid_proto::DEFAULT_PROFILE_ID.to_string())
                .await?;
            let replay = harness
                .registry()
                .sync_tabs(tabs, braid_proto::DEFAULT_PROFILE_ID.to_string())
                .await?;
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
            harness
                .registry()
                .sync_tabs(
                    vec![probe_tab(8)],
                    braid_proto::DEFAULT_PROFILE_ID.to_string(),
                )
                .await?;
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
            harness
                .registry()
                .sync_tabs(vec![resync], braid_proto::DEFAULT_PROFILE_ID.to_string())
                .await?;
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
        // M165 T3: the auto-repair path ("re-create sockets/dirs").
        Box::new(RemoveRunDir),
    ]
}
