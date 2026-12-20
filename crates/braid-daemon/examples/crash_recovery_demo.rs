//! Crash recovery demo (M18, `docs/milestones/M18.md`): installs the crash
//! center and panic hook against a scratch installation, injects an actor
//! panic through the H-026 scanner seam, prints the redacted report the
//! hook wrote, trips the crash-loop detector into safe mode and shows the
//! doctor check + router gate + explicit share link.
//!
//! Run with: `cargo run -p braid-daemon --example crash_recovery_demo`.

use braid_daemon::crash::{
    CrashCenter, CrashLoopPolicy, CrashReportParams, doctor_check,
    report::{list_reports, prefill_issue_url, write_report},
    safe_mode_gate_for,
};
use braid_daemon::doctor::{CheckStatus, DoctorContext};
use braid_platform::FakePlatform;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

fn main() -> anyhow::Result<()> {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let root =
        std::env::temp_dir().join(format!("braid-crash-demo-{}-{nanos}", std::process::id()));
    let log_dir = root.join("logs");
    fs::create_dir_all(&log_dir)?;
    let report_dir = log_dir.join("crashes");

    // T1: the configured center + panic hook, exactly as the daemon start
    // path wires them.
    let center = std::sync::Arc::new(CrashCenter::new(
        CrashLoopPolicy::daemon_default(),
        Some(braid_daemon::crash::CrashReportConfig {
            report_dir: report_dir.clone(),
            log_dir: log_dir.clone(),
            component: "braidd".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            max_reports: 20,
        }),
    ));
    braid_daemon::crash::install(std::sync::Arc::clone(&center));
    braid_daemon::crash::install_panic_hook();

    // An injected actor panic (the supervisor seam) — the hook writes the
    // report, the supervisor counts the crash. The daemon start is async,
    // so the demo drives it on a small current-thread runtime.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let daemon = rt.block_on(async {
        braid_daemon::Daemon::start(
            braid_model::BraidConfig::default(),
            tokio::sync::broadcast::channel(8).0,
            FakePlatform::new().handles(),
        )
        .await
    })?;
    // Keep the runtime alive in the background so actor restarts progress
    // while the demo prints.
    let _rt_guard = rt.enter();
    std::thread::spawn(move || {
        let _ = rt;
    });
    let panicked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = std::sync::Arc::clone(&panicked);
    daemon
        .registry
        .set_scanner(std::sync::Arc::new(move |_, _, _auto| {
            assert!(
                !flag.swap(true, std::sync::atomic::Ordering::SeqCst),
                "demo: injected actor panic"
            );
            Ok(Vec::new())
        }));
    std::thread::sleep(std::time::Duration::from_millis(300));
    println!("crash reporting active (M18): dir {}", report_dir.display());
    for report in list_reports(&report_dir)? {
        println!("  report: {}", report.display());
    }

    // T2: the crash loop — the 4th crash inside the window enters safe mode.
    let now = braid_daemon::logging::now_ms();
    let mut tripped = false;
    for index in 0..4 {
        tripped = center.record_crash(now + i64::from(index)) || tripped;
    }
    println!("safe mode after 4 crashes in window: {tripped}");
    println!(
        "  router gate: tab.sync blocked = {} · metrics.get blocked = {} (E4004)",
        safe_mode_gate_for(&center, "tab.sync"),
        safe_mode_gate_for(&center, "metrics.get")
    );

    // A2: the doctor check surfaces the safe mode.
    let context = DoctorContext {
        config: braid_model::BraidConfig::default(),
        handles: FakePlatform::new().handles(),
        log_dir: log_dir.clone(),
        home_dir: root.join("home"),
        search_path: String::new(),
        now_ms: now,
        config_path: None,
        secrets_to_scrub: Vec::new(),
        drop_config_path: None,
        secret_store: None,
    };
    let check = doctor_check(&context);
    println!(
        "  doctor: [{}] {} — {}",
        match check.status {
            CheckStatus::Pass => "ok",
            CheckStatus::Warn => "warn",
            CheckStatus::Fail => "fail",
            CheckStatus::Skipped => "skip",
        },
        check.id,
        check.evidence
    );

    print_report_shape(&center, now)?;
    Ok(())
}

/// T1 shape + T3 share: one synthetic redacted report printed end to end.
fn print_report_shape(_center: &std::sync::Arc<CrashCenter>, now: i64) -> anyhow::Result<()> {
    let path = write_report(
        braid_daemon::crash::global()
            .report_config()
            .ok_or_else(|| anyhow::anyhow!("demo center lost its config"))?,
        &CrashReportParams {
            kind: "panic",
            thread: Some("demo"),
            message: "demo panic syncing https://user:secret@github.com/x?token=ghp_DEMO123",
            backtrace: None,
            now_ms: now,
        },
    )?;
    println!("redacted report {}:", path.display());
    for line in fs::read_to_string(&path)?.lines().take(8) {
        println!("  | {line}");
    }

    // T3: the explicit share link (nothing uploads itself).
    let report_name = path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    println!(
        "share (explicit): {}",
        prefill_issue_url(env!("CARGO_PKG_VERSION"), &report_name)
    );
    Ok(())
}
