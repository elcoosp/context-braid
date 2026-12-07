//! Doctor benchmark (M16, `docs/milestones/M16.md`): the full check suite
//! and the bundle writer against a scratch installation. Runs with
//! `cargo test -p braid-daemon --benches`.

use braid_daemon::doctor::{DoctorContext, DoctorOptions, run_doctor};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use std::fs;
use std::hint::black_box;
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

fn scratch(tag: &str) -> anyhow::Result<PathBuf> {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let root = std::env::temp_dir().join(format!(
        "braid-doctor-bench-{tag}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(root.join("run"))?;
    fs::create_dir_all(root.join("logs"))?;
    fs::create_dir_all(root.join("repos/demo/.git"))?;
    fs::write(
        root.join("logs/braidd.log"),
        "{\"timestamp\":\"2026-12-04T09:00:00.000Z\",\"ts_ms\":0,\"level\":\"info\",\"target\":\"t\",\"fields\":{\"message\":\"bench log line\"}}\n",
    )?;
    Ok(root)
}

fn context(root: &std::path::Path) -> DoctorContext {
    let mut config = BraidConfig::default();
    config.daemon.socket_path = root.join("run/braid.sock").to_string_lossy().into_owned();
    config.repos.root_dir = root.join("repos").to_string_lossy().into_owned();
    DoctorContext {
        config,
        handles: FakePlatform::new().handles(),
        log_dir: root.join("logs"),
        home_dir: root.join("home"),
        search_path: String::new(),
        now_ms: 1_796_371_200_000,
        config_path: None,
        secrets_to_scrub: Vec::new(),
        drop_config_path: None,
        secret_store: None,
    }
}

fn main() -> anyhow::Result<()> {
    println!("== braid doctor bench (M16) ==");
    let root = scratch("checks")?;
    let doctor_context = context(&root);
    let rounds = 200_u32;
    let start = Instant::now();
    for _ in 0..rounds {
        black_box(run_doctor(&doctor_context, &DoctorOptions::default())?);
    }
    let elapsed = start.elapsed();
    println!(
        "check suite: {} ns for {rounds} runs ({:.0} ns/run, {} checks/run)",
        elapsed.as_nanos(),
        elapsed.as_secs_f64() / f64::from(rounds) * 1_000_000_000.0,
        black_box(13_usize),
    );

    let bundle_root = scratch("bundle")?;
    let bundle_context = context(&bundle_root);
    let options = DoctorOptions {
        bundle: true,
        bundle_path: Some(bundle_root.join("bench-bundle.zip")),
        ..DoctorOptions::default()
    };
    let start = Instant::now();
    for _ in 0..rounds {
        black_box(run_doctor(&bundle_context, &options)?);
    }
    let bundle_elapsed = start.elapsed();
    println!(
        "bundle writer: {} ns for {rounds} bundles ({:.0} ns/bundle)",
        bundle_elapsed.as_nanos(),
        bundle_elapsed.as_secs_f64() / f64::from(rounds) * 1_000_000_000.0,
    );
    Ok(())
}
