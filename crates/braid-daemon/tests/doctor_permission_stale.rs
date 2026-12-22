//! M97 T2 — the `tcc.stale` doctor check's outcomes
//! (`docs/milestones/M97.md`: "Detect 'granted but stale after update'
//! and guide re-grant; link into `doctor`."). Split from
//! `doctor_checks.rs` (source-file budget); the helper rig mirrors that
//! file's scratch installation.

use braid_daemon::doctor::{CheckStatus, DoctorContext, DoctorOptions, run_doctor};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use braid_platform::permissions::{
    PermissionKind as FakePermissionKind, PermissionState as FakePermissionState,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

struct Scratch {
    root: PathBuf,
    permissions: Arc<braid_platform::FakePermissionProbe>,
}

impl Scratch {
    fn new(tag: &str) -> anyhow::Result<Self> {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let root =
            std::env::temp_dir().join(format!("braid-m16-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root)?;
        Ok(Self {
            root,
            permissions: Arc::new(braid_platform::FakePermissionProbe::default()),
        })
    }

    fn context(&self, config: &BraidConfig) -> DoctorContext {
        DoctorContext {
            config: config.clone(),
            handles: braid_platform::PlatformHandles {
                permissions: self.permissions.clone(),
                ..FakePlatform::new().handles()
            },
            log_dir: self.root.join("logs"),
            home_dir: self.root.join("home"),
            search_path: String::new(),
            now_ms: 1_796_371_200_000,
            config_path: None,
            secrets_to_scrub: Vec::new(),
            drop_config_path: None,
            secret_store: None,
        }
    }
}

fn config_with_socket(socket: &Path, repos_root: &Path) -> BraidConfig {
    let mut config = BraidConfig::default();
    config.daemon.socket_path = socket.to_string_lossy().into_owned();
    config.repos.root_dir = repos_root.to_string_lossy().into_owned();
    config
}

fn status_of(results: &[braid_daemon::doctor::CheckResult], id: &str) -> CheckStatus {
    results
        .iter()
        .find(|result| result.id == id)
        .cloned()
        .expect("check result present")
        .status
}

/// A granted permission last confirmed before the applied update warns
/// with the re-grant remedy; a grant confirmed after it passes; nothing
/// granted skips honestly (INV-15).
#[test]
fn tcc_stale_check_flags_grants_that_predates_the_update() -> anyhow::Result<()> {
    let scratch = Scratch::new("tcc-stale")?;
    let socket = scratch.root.join("run/braid.sock");
    let repos = scratch.root.join("repos");
    let context = scratch.context(&config_with_socket(&socket, &repos));
    let run_dir = scratch.root.join("run");

    // Granted, confirmed at 1_000, update applied at 2_000 → Warn with
    // the re-grant remedy.
    scratch.permissions.set_state(
        FakePermissionKind::Accessibility,
        FakePermissionState::Granted,
    );
    braid_daemon::permissions_ledger::record_grants(
        &run_dir,
        &["accessibility".to_string()],
        1_000,
    )?;
    braid_daemon::update::write_update_state(
        &run_dir,
        &braid_daemon::update::UpdateState {
            status: braid_daemon::update::UpdateOutcome::Applied,
            version: "0.5.0-beta.2".to_string(),
            epoch_ms: 2_000,
        },
    )?;
    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&results, "tcc.stale"), CheckStatus::Warn);
    assert_eq!(
        results
            .iter()
            .find(|r| r.id == "tcc.stale")
            .and_then(|r| r.remedy_id.clone()),
        Some("remedy.tcc.stale".to_string())
    );

    // The grant re-confirmed after the update → Pass.
    braid_daemon::permissions_ledger::record_grants(
        &run_dir,
        &["accessibility".to_string()],
        3_000,
    )?;
    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&results, "tcc.stale"), CheckStatus::Pass);

    // Nothing granted → honest Skipped, never a staleness claim.
    scratch.permissions.set_state(
        FakePermissionKind::Accessibility,
        FakePermissionState::Denied,
    );
    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&results, "tcc.stale"), CheckStatus::Skipped);

    fs::remove_dir_all(&scratch.root)?;
    Ok(())
}
