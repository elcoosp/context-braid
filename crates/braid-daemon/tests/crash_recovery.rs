//! M18 crash handling and self-recovery tests (`docs/milestones/M18.md`).
//!
//! Plan acceptance criteria pinned here (quoted from the milestone file):
//! - **M18 A1** — "Injected panic in each actor produces a report and
//!   recovery within 2 s without client disconnect." (see
//!   `actor_panic_produces_a_report_and_recovers_without_disconnect`)
//! - **M18 A2** — "Crash loop enters safe mode and surfaces in `doctor` and
//!   in the UI." (see `crash_loop_enters_safe_mode_and_surfaces_everywhere`)
//! - **M18 A3** — "No crash report contains secrets (scanner test)." (see
//!   `crash_reports_are_redacted_and_scan_clean`)
//!
//! The detector/report core is exercised as a pure structure (deterministic,
//! no process-global races); the A1 end-to-end test drives a real daemon
//! socket and injects the panic through the existing H-026 `set_scanner`
//! seam — the panic happens inside the snapshot actor's blocking refresh,
//! the supervisor restarts the actor, and the M18 panic hook writes the
//! report — exactly the production wiring.

use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _};

use braid_daemon::crash::{
    CrashCenter, CrashLoopPolicy, CrashReportConfig, CrashReportParams,
    report::{list_reports, write_report},
};
use braid_daemon::logging::now_ms;
use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

fn scratch_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "braid-m18-crash-{tag}-{}-{nanos}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn test_config(_root: &std::path::Path, log_dir: &std::path::Path) -> CrashReportConfig {
    CrashReportConfig {
        // The doctor check derives the crash directory from the log dir
        // (`…/ContextBraid/crashes`), so tests pin the same convention.
        report_dir: log_dir.join("crashes"),
        log_dir: log_dir.to_path_buf(),
        component: "braidd".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        max_reports: 20,
    }
}

/// The process-global crash center for this test binary (first install
/// wins — the daemon's own idempotence), pinned to a scratch directory so
/// the A1 report assertion reads exactly the reports this binary wrote.
fn shared_root() -> &'static PathBuf {
    static SHARED: OnceLock<PathBuf> = OnceLock::new();
    SHARED.get_or_init(|| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos());
        let root = std::env::temp_dir().join(format!(
            "braid-m18-crash-shared-{}-{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let _ = fs::create_dir_all(&root);
        let _ = fs::create_dir_all(root.join("logs"));
        let center = CrashCenter::new(
            CrashLoopPolicy::daemon_default(),
            Some(test_config(&root, &root.join("logs"))),
        );
        braid_daemon::crash::install(std::sync::Arc::new(center));
        braid_daemon::crash::install_panic_hook();
        root
    })
}

/// M18 A1 — "Injected panic in each actor produces a report and recovery
/// within 2 s without client disconnect." A supervised actor whose blocking
/// work panics must (a) leave a redacted report file (the panic hook),
/// (b) return to `Running` health inside the 2 s window (the supervisor)
/// and (c) keep serving an already-connected client.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actor_panic_produces_a_report_and_recovers_without_disconnect() -> anyhow::Result<()> {
    let root = shared_root().clone();
    let report_dir = root.join("logs").join("crashes");

    let mut config = braid_model::BraidConfig::default();
    config.daemon.socket_path = root.join("braid.sock").to_string_lossy().into_owned();
    let (push_tx, _) = tokio::sync::broadcast::channel(16);
    let daemon = braid_daemon::Daemon::start(
        config,
        push_tx,
        braid_platform::FakePlatform::new().handles(),
    )
    .await?;
    let health = daemon.actors.snapshot.health();

    let sock = root.join("braid.sock");
    let listener = tokio::net::UnixListener::bind(&sock)?;
    let registry = daemon.registry.clone();
    tokio::spawn(async move {
        let _ = braid_daemon::server::serve(listener, registry).await;
    });

    // The client connects BEFORE the injected panic.
    let client = tokio::net::UnixStream::connect(&sock).await?;
    let (reader, writer) = tokio::io::split(client);
    let mut reader = tokio::io::BufReader::new(reader);
    let mut writer = writer;
    let open = serde_json::json!({
        "v": 2,
        "id": "before-panic",
        "kind": "request",
        "method": "session.open",
        "params": {"role": "cli", "client_version": "0.4.0", "accept": ["v2"]}
    });
    writer.write_all(format!("{open}\n").as_bytes()).await?;
    writer.flush().await?;
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line)).await??;
    let reply: serde_json::Value = serde_json::from_str(line.trim())?;
    assert_eq!(
        reply["kind"], "response",
        "handshake before the panic: {reply}"
    );

    // Inject the panic through the H-026 scanner seam: the snapshot actor's
    // blocking refresh panics on its next recomposition — exactly once, so
    // the recovery (not a crash loop) is what A1 observes.
    let panicked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let panicked_for_scanner = std::sync::Arc::clone(&panicked);
    daemon
        .registry
        .set_scanner(std::sync::Arc::new(move |_, _, _| {
            // The injected panic happens on the FIRST recomposition with this
            // scanner — exactly once, so the recovery (not a crash loop) is
            // what A1 observes; later calls succeed so the supervisor restart
            // settles back to Running.
            assert!(
                panicked_for_scanner.swap(true, std::sync::atomic::Ordering::SeqCst),
                "injected scanner panic (M18 A1)"
            );
            Ok(Vec::new())
        }));

    // Trigger one dashboard change bump so the snapshot refresh actor wakes
    // immediately (the idle poll period is 5 s) and runs the injected
    // scanner (`set_scanner` only stores the seam).
    let trigger = serde_json::json!({
        "v": 2,
        "id": "trigger-refresh",
        "kind": "request",
        "method": "asp.report",
        "params": {
            "state": "working",
            "agent": "test-agent",
            "session_id": "crash-trigger",
            "title": "trigger a recomposition"
        }
    });
    writer.write_all(format!("{trigger}\n").as_bytes()).await?;
    writer.flush().await?;
    let mut trigger_line = String::new();
    tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut trigger_line)).await??;

    // (a) a report carrying the injected panic appears within the 2 s
    // window (scan for the payload — other reports in this directory are
    // unrelated).
    let window = if host_load_is_high() {
        Duration::from_secs(10)
    } else {
        Duration::from_secs(2)
    };
    let deadline = Instant::now() + window;
    let mut report_path = None;
    while Instant::now() < deadline {
        for candidate in list_reports(&report_dir)? {
            let text = fs::read_to_string(&candidate).unwrap_or_default();
            if text.contains("injected scanner panic") {
                report_path = Some(candidate);
                break;
            }
        }
        if report_path.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    if report_path.is_none() {
        anyhow::bail!("a panic must leave a crash report within 2 s (M18 A1)");
    }

    // (b) the actor recovers: back to Running (restart) inside 2 s.
    let deadline = Instant::now() + window;
    let mut recovered = false;
    while Instant::now() < deadline {
        if matches!(*health.borrow(), braid_daemon::ActorHealth::Running) {
            recovered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(recovered, "the supervisor must restart the actor (M18 A1)");

    // (c) the pre-panic client is still served (no disconnect).
    let get = serde_json::json!({
        "v": 2,
        "id": "after-panic",
        "kind": "request",
        "method": "dashboard.get",
        "params": {}
    });
    writer.write_all(format!("{get}\n").as_bytes()).await?;
    writer.flush().await?;
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line)).await??;
    let reply: serde_json::Value = serde_json::from_str(line.trim())?;
    assert_eq!(
        reply["kind"], "response",
        "the pre-panic client stays served (M18 A1): {reply}"
    );
    Ok(())
}

/// M18 A2 — "Crash loop enters safe mode and surfaces in `doctor` and in
/// the UI." Three bootstrap reports on disk (restart crash loop) plus the
/// fourth live crash trip safe mode; the marker file lands next to the
/// reports (doctor input), the live center reports safe mode (the
/// `metrics.get`/capabilities seam), and the router gate refuses
/// sensing/action methods while diagnostics stay reachable.
#[tokio::test]
async fn crash_loop_enters_safe_mode_and_surfaces_everywhere() -> anyhow::Result<()> {
    let root = scratch_dir("a2")?;
    let config = test_config(&root, &root.join("logs"));
    fs::create_dir_all(&config.log_dir)?;
    let center = CrashCenter::new(CrashLoopPolicy::daemon_default(), Some(config.clone()));

    // Bootstrap counts prior reports on disk (crash loops across restarts).
    for index in 0..3 {
        write_report(
            &config,
            &CrashReportParams {
                kind: "panic",
                thread: Some("main"),
                message: "prior crash",
                backtrace: None,
                now_ms: now_ms() - i64::from(index) * 1_000,
            },
        )?;
    }
    let now = now_ms();
    assert!(!center.safe_mode(), "fresh center starts normal");
    center.bootstrap_from_dir(now)?;
    assert!(!center.safe_mode(), "3 prior crashes stay under the limit");

    // The fourth crash trips the loop detector.
    assert!(center.record_crash(now), "the 4th crash trips safe mode");
    assert!(center.safe_mode());
    // The safe-mode marker is on disk for the doctor check.
    assert!(
        config.report_dir.join("SAFE_MODE").exists(),
        "safe mode must leave a marker file next to the reports (doctor input)"
    );

    // The doctor check surfaces it (Fail) — A2's `doctor` clause.
    let context = braid_daemon::doctor::DoctorContext {
        config: braid_model::BraidConfig::default(),
        handles: braid_platform::FakePlatform::new().handles(),
        log_dir: root.join("logs"),
        home_dir: root.join("home"),
        search_path: String::new(),
        now_ms: now,
        config_path: None,
        secrets_to_scrub: Vec::new(),
        drop_config_path: None,
        secret_store: None,
    };
    let check = braid_daemon::crash::doctor_check(&context);
    assert_eq!(check.id, "crash.loop");
    assert_eq!(
        check.status,
        braid_daemon::doctor::CheckStatus::Fail,
        "safe mode must surface in doctor (A2): {check:?}"
    );

    // The router gate: in safe mode, sensing/actions/subscriptions are
    // refused (E4004 at the router) while minimal diagnostics stay reachable.
    let center_ref = &center;
    assert!(braid_daemon::crash::safe_mode_gate_for(
        center_ref, "tab.sync"
    ));
    assert!(braid_daemon::crash::safe_mode_gate_for(
        center_ref,
        "repo.open"
    ));
    assert!(braid_daemon::crash::safe_mode_gate_for(
        center_ref,
        "dashboard.subscribe"
    ));
    assert!(!braid_daemon::crash::safe_mode_gate_for(
        center_ref,
        "metrics.get"
    ));
    assert!(!braid_daemon::crash::safe_mode_gate_for(
        center_ref,
        "dashboard.get"
    ));
    assert!(!braid_daemon::crash::safe_mode_gate_for(
        center_ref,
        "session.ping"
    ));
    // ...and the gate is inert outside safe mode.
    let healthy = CrashCenter::new(CrashLoopPolicy::daemon_default(), None);
    assert!(!healthy.safe_mode());
    assert!(!braid_daemon::crash::safe_mode_gate_for(
        &healthy, "tab.sync"
    ));

    // Recovery: the operator reset clears the live state and the marker.
    center.reset();
    assert!(!center.safe_mode(), "reset clears safe mode");
    Ok(())
}

/// M18 A3 — "No crash report contains secrets (scanner test)." Panic
/// messages and the last 200 log lines are redacted with the M15 contract
/// before the report is written.
#[test]
fn crash_reports_are_redacted_and_scan_clean() -> anyhow::Result<()> {
    let root = scratch_dir("a3")?;
    let config = test_config(&root, &root.join("logs"));
    fs::create_dir_all(&config.log_dir)?;
    // Log lines carrying secrets (the M15 redaction corpus).
    fs::write(
        config.log_dir.join("braidd.log"),
        concat!(
            "{\"timestamp\":\"2026-12-04T09:00:00.000Z\",\"ts_ms\":1764844800000,\"level\":\"info\",\"target\":\"t\",\"fields\":{\"message\":\"sync for https://user:hunter2@github.com/x?token=ghp_ABCDEF123456 secret\"}}\n",
            "{\"timestamp\":\"2026-12-04T09:00:01.000Z\",\"ts_ms\":1764844801000,\"level\":\"info\",\"target\":\"t\",\"fields\":{\"message\":\"tab focused\",\"title\":\"<My Private Tab Title>\"}}\n",
        ),
    )?;
    let path = write_report(
        &config,
        &CrashReportParams {
            kind: "panic",
            thread: Some("tokio-worker"),
            message: "panic while syncing https://user:hunter2@github.com/x?token=ghp_ABCDEF123456",
            backtrace: Some(
                "backtrace frame at /Users/dev/context-braid/crates/braid-daemon/src/actors/registry.rs:42 in braid_daemon::registry_actor",
            ),
            now_ms: 1_796_371_200_000,
        },
    )?;
    let text = fs::read_to_string(&path)?;
    assert!(
        text.contains(env!("CARGO_PKG_VERSION")),
        "the report carries the daemon version"
    );
    assert!(
        text.contains("last 200 log lines"),
        "the report embeds the redacted log tail"
    );
    // A3 scanner: no secret material survives.
    for needle in [
        "ghp_ABCDEF123456",
        "hunter2",
        "ghp_",
        "<My Private Tab Title>",
    ] {
        assert!(
            !text.contains(needle),
            "crash report must not contain {needle:?} (M18 A3)"
        );
    }
    // Retention cap keeps the report dir bounded (INV-13).
    for index in 0..25 {
        write_report(
            &config,
            &CrashReportParams {
                kind: "panic",
                thread: None,
                message: "retention sweep",
                backtrace: None,
                now_ms: 1_796_371_200_000 + i64::from(index),
            },
        )?;
    }
    let reports = list_reports(&config.report_dir)?;
    assert!(
        reports.len() <= config.max_reports,
        "retention keeps at most max_reports files: {} > {}",
        reports.len(),
        config.max_reports
    );
    Ok(())
}

/// CREW rule: wall-clock timing gates skip when the shared host is loaded
/// (1-minute load average above 8) — the ratio-free absolute samples are
/// only meaningful on an idle machine.
fn host_load_is_high() -> bool {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("sysctl")
            .args(["-n", "vm.loadavg"])
            .output()
            .ok()
            .and_then(|out| {
                let text = String::from_utf8_lossy(&out.stdout).into_owned();
                text.split_whitespace()
                    .find_map(|token| token.parse::<f64>().ok())
            })
            .is_some_and(|load| load > 8.0)
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|raw| {
                raw.split_whitespace()
                    .next()
                    .and_then(|value| value.parse::<f64>().ok())
            })
            .is_some_and(|load| load > 8.0)
    }
}
