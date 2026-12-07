//! Doctor demo (M16, `docs/milestones/M16.md`): runs the full check suite
//! and the redacted support bundle against a scratch installation, then
//! prints the `{id, status, evidence, remedy_id}` table and the bundle
//! contents.
//!
//! Run with: `cargo run -p braid-daemon --example doctor_demo`.

use braid_daemon::doctor::{DoctorContext, DoctorOptions, remedy_text, run_doctor};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

/// Epoch millis without a truncating cast (saturates at `i64::MAX`).
fn crate_now_ms() -> i64 {
    use braid_daemon::logging::now_ms;
    now_ms()
}

fn main() -> anyhow::Result<()> {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let root =
        std::env::temp_dir().join(format!("braid-doctor-demo-{}-{nanos}", std::process::id()));
    fs::create_dir_all(root.join("run"))?;
    fs::create_dir_all(root.join("logs"))?;
    fs::create_dir_all(root.join("repos/demo/.git"))?;
    fs::write(
        root.join("logs/braidd.log"),
        "{\"timestamp\":\"2026-12-04T09:00:00.000Z\",\"ts_ms\":1764844800000,\"level\":\"info\",\"target\":\"t\",\"fields\":{\"message\":\"demo log line with https://example.com/x?token=abc123\"}}\n",
    )?;

    let mut config = BraidConfig::default();
    config.daemon.socket_path = root.join("run/braid.sock").to_string_lossy().into_owned();
    config.repos.root_dir = root.join("repos").to_string_lossy().into_owned();

    let context = DoctorContext {
        config,
        handles: FakePlatform::new().handles(),
        log_dir: root.join("logs"),
        home_dir: root.join("home"),
        search_path: String::new(),
        now_ms: crate_now_ms(),
        config_path: None,
        secrets_to_scrub: Vec::new(),
        drop_config_path: None,
        secret_store: None,
    };

    let options = DoctorOptions {
        bundle: true,
        bundle_path: Some(root.join("contextbraid-doctor.zip")),
        ..DoctorOptions::default()
    };

    let results = run_doctor(&context, &options)?;
    println!(
        "braid doctor (M16 demo, scratch installation at {}):",
        root.display()
    );
    for result in &results {
        let remedy = result
            .remedy_id
            .as_deref()
            .map_or(String::new(), |id| format!(" → {}", remedy_text(id, "en")));
        println!(
            "  [{:?}] {} — {}{remedy}",
            result.status, result.id, result.evidence
        );
    }
    println!(
        "bundle: {}",
        options
            .bundle_path
            .as_ref()
            .map_or("?".into(), |p| p.display().to_string())
    );
    Ok(())
}
