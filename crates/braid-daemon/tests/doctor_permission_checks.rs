//! M60 + M74 doctor-surface tests (`docs/milestones/M60.md`, `M74.md`):
//! the Screen Recording TCC check through the M60 probe and the M74 A1
//! `forge.credentials` audit, split out of `doctor_checks.rs` to keep both
//! files under the M1 A3 source-line budget.

use braid_daemon::doctor::{CheckStatus, DoctorOptions, run_doctor};
use braid_platform::FakePermissionProbe;
use braid_platform::secrets::SecretStore as _;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// Everything the doctor needs, pinned to a scratch tree — no process env.
struct Scratch {
    root: PathBuf,
    permissions: Arc<FakePermissionProbe>,
    secrets: Arc<braid_platform::secrets::MemorySecretStore>,
}

impl Scratch {
    fn new(tag: &str) -> anyhow::Result<Self> {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let root =
            std::env::temp_dir().join(format!("braid-m16-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root)?;
        Ok(Self {
            root,
            permissions: Arc::new(FakePermissionProbe::default()),
            secrets: Arc::new(braid_platform::secrets::MemorySecretStore::default()),
        })
    }

    fn context(&self, config: &braid_model::BraidConfig) -> braid_daemon::doctor::DoctorContext {
        braid_daemon::doctor::DoctorContext {
            config: config.clone(),
            handles: braid_platform::PlatformHandles {
                permissions: self.permissions.clone(),
                ..braid_platform::FakePlatform::new().handles()
            },
            log_dir: self.root.join("logs"),
            home_dir: self.root.join("home"),
            search_path: self.root.join("bin").to_string_lossy().into_owned(),
            now_ms: 1_796_371_200_000,
            config_path: None,
            secrets_to_scrub: Vec::new(),
            drop_config_path: Some(self.root.join("data/drop.json")),
            secret_store: Some(self.secrets.clone()),
        }
    }
}

fn config_with_socket(
    socket: &std::path::Path,
    repos_root: &std::path::Path,
) -> braid_model::BraidConfig {
    let mut config = braid_model::BraidConfig::default();
    config.daemon.socket_path = socket.to_string_lossy().into_owned();
    config.repos.root_dir = repos_root.to_string_lossy().into_owned();
    config
}

fn status_of(results: &[braid_daemon::doctor::CheckResult], id: &str) -> CheckStatus {
    results
        .iter()
        .find(|r| r.id == id)
        .map_or(CheckStatus::Skipped, |r| r.status)
}

#[test]
fn tcc_screen_capture_check_uses_the_m60_probe() -> anyhow::Result<()> {
    let scratch = Scratch::new("tcc-screen")?;
    let socket = scratch.root.join("run/braid.sock");
    let repos = scratch.root.join("repos");
    let context = scratch.context(&config_with_socket(&socket, &repos));

    // The preflight-backed probe: denied → Fail, granted → Pass.
    scratch.permissions.set_state(
        braid_platform::permissions::PermissionKind::ScreenRecording,
        braid_platform::permissions::PermissionState::Denied,
    );
    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&results, "tcc.screen_capture"), CheckStatus::Fail);
    scratch.permissions.set_state(
        braid_platform::permissions::PermissionKind::ScreenRecording,
        braid_platform::permissions::PermissionState::Granted,
    );
    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&results, "tcc.screen_capture"), CheckStatus::Pass);
    fs::remove_dir_all(&scratch.root)?;
    Ok(())
}
#[test]
fn forge_credentials_check_audits_the_m74_vault() -> anyhow::Result<()> {
    let scratch = Scratch::new("forge-creds")?;
    let socket = scratch.root.join("run/braid.sock");
    let repos = scratch.root.join("repos");
    fs::create_dir_all(scratch.root.join("data"))?;
    let drop_path = scratch.root.join("data/drop.json");
    fs::write(
        &drop_path,
        r#"{"repo":"elcoosp/agent-drops","release_id":42,"token":"ghp_plaintext1234567890"}"#,
    )?;
    let context = scratch.context(&config_with_socket(&socket, &repos));

    // Persistent store + plaintext token → Fail: the M74 migration should
    // have scrubbed the file (M74 A1).
    scratch.secrets.set_persistent(true);
    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&results, "forge.credentials"), CheckStatus::Fail);

    // Vault-backed steady state: scrubbed file + store item → Pass.
    fs::write(
        &drop_path,
        r#"{"repo":"elcoosp/agent-drops","release_id":42}"#,
    )?;
    scratch
        .secrets
        .set(
            braid_git::vault::DROP_SERVICE,
            braid_git::vault::GITHUB_ACCOUNT,
            b"ghp_in_store1234567890",
        )
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&results, "forge.credentials"), CheckStatus::Pass);

    // Session-only store + plaintext token → honest Warn (INV-15), never a
    // silent pass.
    fs::write(
        &drop_path,
        r#"{"repo":"elcoosp/agent-drops","release_id":42,"token":"ghp_plaintext1234567890"}"#,
    )?;
    scratch.secrets.set_persistent(false);
    scratch
        .secrets
        .delete(
            braid_git::vault::DROP_SERVICE,
            braid_git::vault::GITHUB_ACCOUNT,
        )
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let results = run_doctor(&context, &DoctorOptions::default())?;
    assert_eq!(status_of(&results, "forge.credentials"), CheckStatus::Warn);
    fs::remove_dir_all(&scratch.root)?;
    Ok(())
}
