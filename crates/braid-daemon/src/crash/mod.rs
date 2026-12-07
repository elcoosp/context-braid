//! Crash handling and self-recovery (M18, `docs/milestones/M18.md`):
//! redacted local crash reports, a crash-loop detector with a safe mode,
//! and the explicit share path.
//!
//! > **T1.** Install a panic hook writing a redacted crash report (backtrace,
//! > version, last 200 log lines) to `~/Library/Logs/ContextBraid/crashes/`;
//! > enable `panic = "abort"` + `catch_unwind` at actor boundaries as
//! > appropriate.
//! > **T2.** Crash-loop detector: > 3 crashes in 5 min → enter "safe mode"
//! > (no sensors, minimal IPC) and notify the user with a doctor link.
//! > **T3.** Optional, explicit, user-initiated "Share crash report" — never
//! > automatic upload.
//!
//! Design decisions (recorded per the agent protocol §11):
//! - **No `panic = "abort"`.** The M10 supervisor already isolates actor
//!   panics at the Tokio task boundary (the `catch_unwind` seam): a panicking
//!   actor is caught, counted and restarted without dropping client
//!   connections (M18 A1 requires recovery *without* client disconnect).
//!   Flipping `panic = "abort"` workspace-wide would kill the process on the
//!   first actor panic and contradict A1; it stays off, documented here.
//! - **The panic hook writes the report; the supervisor counts the crash.**
//!   The hook fires in the panicking thread (unwinding is still running), so
//!   it has the payload and backtrace; the supervisor then records the crash
//!   into the center (both the panic and actor-reported-error arms), which
//!   drives the loop detector.
//! - **Safe mode** is live state (a `tokio::sync::watch`) plus the on-disk
//!   `SAFE_MODE` marker (doctor input across restarts). The router refuses
//!   sensing/action methods with `E4004`, `metrics.get`/`dashboard.get`
//!   stay reachable (minimal IPC), and the negotiated capabilities carry a
//!   `safe_mode` feature flag (INV-15: honest state).

pub mod cli;
pub mod detector;
pub mod report;

pub use detector::{CrashCenter, CrashLoopPolicy};
pub use report::{CrashReportConfig, CrashReportParams};

use anyhow::Result;
use std::backtrace::Backtrace;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use tracing::error;

/// The protocol-level methods that stay reachable in safe mode (minimal
/// IPC): the handshake/heartbeat trio, status reads and diagnostics.
const SAFE_MODE_MINIMAL_METHODS: [&str; 5] = [
    "session.open",
    "session.ping",
    "session.close",
    "dashboard.get",
    "metrics.get",
];

/// The process-global crash center. `None` until [`install`]; the daemon
/// installs a configured center at startup. First install wins (mirrors
/// [`crate::logging::init`]).
static GLOBAL_CENTER: RwLock<Option<Arc<CrashCenter>>> = RwLock::new(None);

/// Installs the process-global crash center (first install wins).
pub fn install(center: Arc<CrashCenter>) {
    if let Ok(mut guard) = GLOBAL_CENTER.write() {
        guard.get_or_insert_with(|| center);
    }
}

/// The process-global center (an in-memory default when nothing was
/// installed — counting works, disk reports do not).
#[must_use]
pub fn global() -> Arc<CrashCenter> {
    if let Ok(guard) = GLOBAL_CENTER.read()
        && let Some(center) = guard.as_ref()
    {
        return Arc::clone(center);
    }
    Arc::new(CrashCenter::new(CrashLoopPolicy::daemon_default(), None))
}

/// Installs the M18 panic hook (T1): chains the previous hook (stderr
/// visibility is preserved) and writes a redacted report when the global
/// center carries a report config. Safe to call once per process.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        let center = global();
        let Some(config) = center.report_config().cloned() else {
            return;
        };
        let message = payload_message(info);
        let thread = std::thread::current()
            .name()
            .map_or_else(|| "<unnamed>".to_string(), std::string::ToString::to_string);
        let params = CrashReportParams {
            kind: "panic",
            thread: Some(&thread),
            message: &message,
            backtrace: Some(&Backtrace::force_capture().to_string()),
            now_ms: crate::logging::now_ms(),
        };
        if let Err(err) = report::write_report(&config, &params) {
            // The hook must never panic: fall back to stderr (INV-01 — no
            // blocking work, no locks held across the write).
            eprintln!("braid: crash report write failed: {err:#}");
        }
    }));
}

/// The panic payload as a redactable string (`&str` payloads verbatim,
/// `String` payloads verbatim, anything else typed).
fn payload_message(info: &std::panic::PanicHookInfo<'_>) -> String {
    let payload = info.payload();
    if let Some(text) = payload.downcast_ref::<&str>() {
        return (*text).to_string();
    }
    if let Some(text) = payload.downcast_ref::<String>() {
        return text.clone();
    }
    "opaque panic payload".to_string()
}

/// Records one actor panic into the global center (supervisor wiring). The
/// report itself was written by the panic hook — this only counts.
pub fn note_actor_panic(actor: &str) {
    global().record_crash(crate::logging::now_ms());
    error!(
        actor,
        "actor panicked (M18): crash counted for the loop detector"
    );
}

/// Records one actor-reported error into the global center and writes its
/// report (no panic hook fires for `Err` exits — the supervisor carries the
/// summary here).
pub fn record_actor_error(actor: &str, summary: &str) {
    let center = global();
    center.record_crash(crate::logging::now_ms());
    if let Some(config) = center.report_config().cloned() {
        let params = CrashReportParams {
            kind: "actor_error",
            thread: Some(actor),
            message: summary,
            backtrace: Some(&Backtrace::force_capture().to_string()),
            now_ms: crate::logging::now_ms(),
        };
        if let Err(err) = report::write_report(&config, &params) {
            error!(actor, "actor-error crash report write failed: {err:#}");
        }
    }
}

/// The router gate (M18 T2 minimal IPC): whether `method` is refused while
/// safe mode is active. Protocol-level and status/diagnostic methods stay
/// reachable; sensing, actions, subscriptions and config writes are refused
/// with `E4004`.
#[must_use]
pub fn safe_mode_gate_blocks(method: &str) -> bool {
    safe_mode_gate_for(&global(), method)
}

/// [`safe_mode_gate_blocks`] against an explicit center (pure, testable).
#[must_use]
pub fn safe_mode_gate_for(center: &CrashCenter, method: &str) -> bool {
    center.safe_mode() && !SAFE_MODE_MINIMAL_METHODS.contains(&method)
}

/// The doctor check for the crash-loop class (M18 A2: "surfaces in
/// `doctor`"): Fail when the safe-mode marker is present or when recent
/// reports exceed the policy budget; Pass otherwise.
#[must_use]
pub fn doctor_check(context: &crate::doctor::DoctorContext) -> crate::doctor::CheckResult {
    use crate::doctor::{CheckResult, CheckStatus};
    let report_dir: PathBuf = context.log_dir.join("crashes");
    let policy = CrashLoopPolicy::daemon_default();
    let recent =
        report::count_recent_reports(&report_dir, policy.window_ms(), context.now_ms).unwrap_or(0);
    if report::marker_path(&report_dir).exists() {
        return CheckResult {
            id: "crash.loop".to_string(),
            status: CheckStatus::Fail,
            evidence: format!(
                "safe-mode marker present under {} ({recent} report(s) in the last 5 min) — the daemon entered safe mode after repeated crashes",
                report_dir.display()
            ),
            remedy_id: Some("remedy.crash.safe_mode".to_string()),
        };
    }
    if u32::try_from(recent).unwrap_or(u32::MAX) > policy.max_crashes {
        return CheckResult {
            id: "crash.loop".to_string(),
            status: CheckStatus::Fail,
            evidence: format!(
                "{recent} crash report(s) within the {} min window (limit {})",
                policy.window.as_secs() / 60,
                policy.max_crashes
            ),
            remedy_id: Some("remedy.crash.safe_mode".to_string()),
        };
    }
    CheckResult {
        id: "crash.loop".to_string(),
        status: CheckStatus::Pass,
        evidence: format!("no crash loop: {recent} report(s) in the last 5 min"),
        remedy_id: None,
    }
}

/// The daemon-startup seam: builds the configured center, bootstraps the
/// crash loop from the report directory and installs it (T1/T2). Returns
/// the center for the server's safe-mode watcher.
///
/// # Errors
///
/// Returns an error when the report directory cannot be prepared; the
/// daemon degrades to an in-memory center instead of failing.
pub fn install_for_daemon(log_dir: &std::path::Path) -> Arc<CrashCenter> {
    let config = CrashReportConfig {
        report_dir: log_dir.join("crashes"),
        log_dir: log_dir.to_path_buf(),
        component: "braidd".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        max_reports: 20,
    };
    let center = Arc::new(CrashCenter::new(
        CrashLoopPolicy::daemon_default(),
        Some(config),
    ));
    if let Err(err) = center.bootstrap_from_dir(crate::logging::now_ms()) {
        error!("crash-loop bootstrap failed: {err:#}");
    }
    install(Arc::clone(&center));
    install_panic_hook();
    center
}

/// A stable snapshot for the `metrics.get` debug endpoint (M17/M18 seam):
/// safe-mode state plus the marker location for operators.
#[must_use]
pub fn safe_mode_summary() -> bool {
    global().safe_mode()
}

/// One crash report file for the CLI `list` output.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CrashReportEntry {
    pub file: String,
    pub path: String,
}

/// Lists the reports of the (configured or default) report directory.
///
/// # Errors
///
/// Returns an error when the directory exists but cannot be read.
pub fn list_reports_for_cli() -> Result<(PathBuf, Vec<CrashReportEntry>)> {
    let dir = global()
        .report_config()
        .map_or_else(default_report_dir, |config| config.report_dir.clone());
    let entries = report::list_reports(&dir)?
        .into_iter()
        .map(|path| {
            let file = path
                .file_name()
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
            CrashReportEntry {
                file,
                path: path.to_string_lossy().into_owned(),
            }
        })
        .collect();
    Ok((dir, entries))
}

/// The default report directory when no center is installed (`braid crash`
/// before/without the daemon): the documented logs directory + `crashes`.
#[must_use]
pub fn default_report_dir() -> PathBuf {
    crate::logging::default_log_dir().join("crashes")
}

#[cfg(test)]
mod tests {
    use super::{
        CrashCenter, CrashLoopPolicy, SAFE_MODE_MINIMAL_METHODS, doctor_check, safe_mode_gate_for,
    };
    use crate::doctor::{CheckStatus, DoctorContext};
    use braid_platform::FakePlatform;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::OnceLock;

    /// A per-process scratch installation for the doctor-check tests.
    fn scratch(tag: &str) -> PathBuf {
        static DIR: OnceLock<PathBuf> = OnceLock::new();
        DIR.get_or_init(|| {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0_u128, |d| d.as_nanos());
            let root = std::env::temp_dir().join(format!(
                "braid-m18-doctor-{tag}-{}-{nanos}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&root);
            let _ = fs::create_dir_all(root.join("logs"));
            root
        })
        .clone()
    }

    /// M18 T2 (A2): the gate refuses sensing/actions/subscriptions in safe
    /// mode while minimal IPC (protocol-level, status reads, diagnostics)
    /// stays reachable — and is inert outside safe mode.
    #[test]
    fn safe_mode_gate_refuses_sensors_and_keeps_diagnostics() {
        let center = CrashCenter::new(CrashLoopPolicy::daemon_default(), None);
        assert!(!safe_mode_gate_for(&center, "tab.sync"), "healthy daemon");
        // `record_crash` answers "did this crash just trip the detector"
        // (the detector's documented contract): crashes 1-3 count toward the
        // window without tripping; the 4th enters safe mode.
        assert!(!center.record_crash(1));
        assert!(!center.record_crash(2));
        assert!(!center.record_crash(3));
        assert!(center.record_crash(4), "4th trips");
        for blocked in [
            "tab.sync",
            "tab.focus",
            "repo.open",
            "config.set",
            "dashboard.subscribe",
        ] {
            assert!(safe_mode_gate_for(&center, blocked), "{blocked} is refused");
        }
        for allowed in SAFE_MODE_MINIMAL_METHODS {
            assert!(
                !safe_mode_gate_for(&center, allowed),
                "{allowed} stays reachable"
            );
        }
    }

    /// M18 A2: the doctor check reports Fail on the marker and on recent
    /// report floods, Pass on a healthy installation.
    #[test]
    fn doctor_check_surfaces_safe_mode_and_loops() -> anyhow::Result<()> {
        let root = scratch("gate");
        // The check resolves reports under `log_dir/crashes`; the marker must
        // be written there for the Fail branch to be reachable.
        let report_dir = root.join("logs").join("crashes");
        let context = DoctorContext {
            config: braid_model::BraidConfig::default(),
            handles: FakePlatform::new().handles(),
            log_dir: root.join("logs"),
            home_dir: root.join("home"),
            search_path: String::new(),
            now_ms: crate::logging::now_ms(),
            config_path: None,
            secrets_to_scrub: Vec::new(),
            drop_config_path: None,
            secret_store: None,
        };
        assert_eq!(doctor_check(&context).status, CheckStatus::Pass);
        super::report::write_marker(&report_dir)?;
        let check = doctor_check(&context);
        assert_eq!(check.status, CheckStatus::Fail);
        assert_eq!(check.id, "crash.loop");
        assert_eq!(check.remedy_id.as_deref(), Some("remedy.crash.safe_mode"));
        super::report::clear_marker(&report_dir);
        assert_eq!(doctor_check(&context).status, CheckStatus::Pass);
        Ok(())
    }
}
