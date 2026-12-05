//! The crash-loop detector and safe-mode state (M18 T2,
//! `docs/milestones/M18.md`):
//!
//! > **T2.** Crash-loop detector: > 3 crashes in 5 min → enter "safe mode"
//! > (no sensors, minimal IPC) and notify the user with a doctor link.
//!
//! The detector is a pure, deterministic structure: a bounded ring of crash
//! timestamps (INV-13), bootstrapped from the crash-report directory so a
//! launchd-restarted daemon inherits its crash loop (T1: reports are the
//! durable artifact). Entering safe mode flips a `tokio::sync::watch`
//! channel (the router/capabilities seam) and leaves the `SAFE_MODE` marker
//! next to the reports (the doctor seam across restarts).

use super::report::{self, CrashReportConfig};
use anyhow::Result;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::watch;
use tracing::error;

/// The crash-loop policy: more than `max_crashes` crashes inside `window`
/// trips safe mode (M18 T2's "> 3 crashes in 5 min").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CrashLoopPolicy {
    pub max_crashes: u32,
    pub window: Duration,
}

impl CrashLoopPolicy {
    /// The daemon default: 3 crashes tolerated, the 4th within 5 minutes
    /// enters safe mode.
    #[must_use]
    pub const fn daemon_default() -> Self {
        Self {
            max_crashes: 3,
            window: Duration::from_secs(300),
        }
    }

    /// The window in milliseconds (timestamp arithmetic; saturating).
    #[must_use]
    pub fn window_ms(self) -> i64 {
        i64::try_from(self.window.as_millis()).unwrap_or(i64::MAX)
    }
}

/// The mutable detector state (behind one small mutex — the cold path; the
/// hot paths never touch it).
struct Inner {
    crashes: VecDeque<i64>,
    entered_at_ms: Option<i64>,
}

/// The crash center: policy + optional report config + the live safe-mode
/// watch. A center **without** a config counts crashes in memory only
/// (tests, or processes that never installed a report directory).
pub struct CrashCenter {
    policy: CrashLoopPolicy,
    config: Option<CrashReportConfig>,
    inner: Mutex<Inner>,
    safe_mode_tx: watch::Sender<bool>,
}

impl CrashCenter {
    /// Creates a center with the given policy and (optional) report config.
    #[must_use]
    pub fn new(policy: CrashLoopPolicy, config: Option<CrashReportConfig>) -> Self {
        let (safe_mode_tx, _) = watch::channel(false);
        Self {
            policy,
            config,
            inner: Mutex::new(Inner {
                crashes: VecDeque::new(),
                entered_at_ms: None,
            }),
            safe_mode_tx,
        }
    }

    /// The current safe-mode state (the router/capabilities seam reads this).
    #[must_use]
    pub fn safe_mode(&self) -> bool {
        *self.safe_mode_tx.borrow()
    }

    /// Subscribes to safe-mode transitions (the server watcher that notifies
    /// the user with the doctor hint).
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<bool> {
        self.safe_mode_tx.subscribe()
    }

    /// The ring under a poison-recovering lock: a panic while recording
    /// must not lose the loop detector (the state survives by design).
    fn lock_inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Records one crash at `now_ms`; returns `true` when this crash just
    /// tripped the loop detector (transitions into safe mode). Older
    /// timestamps outside the window are evicted (INV-13 bound).
    pub fn record_crash(&self, now_ms: i64) -> bool {
        let mut inner = self.lock_inner();
        inner.crashes.push_back(now_ms);
        let cutoff = now_ms.saturating_sub(self.policy.window_ms());
        while inner.crashes.front().is_some_and(|stamp| *stamp < cutoff) {
            inner.crashes.pop_front();
        }
        if *self.safe_mode_tx.borrow() {
            return false;
        }
        if u32::try_from(inner.crashes.len()).unwrap_or(u32::MAX) > self.policy.max_crashes {
            inner.entered_at_ms = Some(now_ms);
            error!(
                crashes = inner.crashes.len(),
                window_ms = self.policy.window_ms(),
                "crash loop detected: entering SAFE MODE (no sensors, minimal IPC) — \
                 run `braid doctor` for diagnosis and `braid crash list` for reports"
            );
            self.safe_mode_tx.send_replace(true);
            if let Some(config) = &self.config
                && let Err(err) = report::write_marker(&config.report_dir)
            {
                error!("safe-mode marker write failed: {err:#}");
            }
            return true;
        }
        false
    }

    /// Bootstraps the ring from the crash-report directory: the reports
    /// stamped inside the window count as crashes, so a daemon restarted by
    /// launchd keeps detecting its crash loop (M18 T1/T2).
    ///
    /// # Errors
    ///
    /// Returns an error only when the report directory cannot be read (the
    /// daemon starts anyway — a missing directory means no prior crashes).
    pub fn bootstrap_from_dir(&self, now_ms: i64) -> Result<usize> {
        let Some(config) = &self.config else {
            return Ok(0);
        };
        let recent =
            report::count_recent_reports(&config.report_dir, self.policy.window_ms(), now_ms)?;
        // Oldest-first so the eviction window behaves like live crashes.
        for offset in (0..recent).rev() {
            let stamp = now_ms
                - i64::try_from(offset + 1)
                    .map_err(|err| anyhow::anyhow!("bootstrap offset: {err}"))?;
            self.record_crash(stamp);
        }
        Ok(recent)
    }

    /// The operator reset: clears the ring and live safe-mode state and
    /// removes the on-disk marker (M18 A2 recovery seam).
    pub fn reset(&self) {
        let mut inner = self.lock_inner();
        inner.crashes.clear();
        inner.entered_at_ms = None;
        drop(inner);
        self.safe_mode_tx.send_replace(false);
        if let Some(config) = &self.config {
            report::clear_marker(&config.report_dir);
        }
    }

    /// The report config, when this center persists reports.
    #[must_use]
    pub fn report_config(&self) -> Option<&CrashReportConfig> {
        self.config.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::{CrashCenter, CrashLoopPolicy};
    use crate::crash::report::CrashReportConfig;
    use std::fs;
    use std::path::PathBuf;

    fn memory_center() -> CrashCenter {
        CrashCenter::new(CrashLoopPolicy::daemon_default(), None)
    }

    /// M18 T2: "> 3 crashes in 5 min" — the 4th crash inside the window
    /// trips, crashes outside the window are evicted, and reset clears.
    #[test]
    fn fourth_crash_inside_window_trips_safe_mode() {
        let center = memory_center();
        assert!(!center.record_crash(1_000), "1st");
        assert!(!center.record_crash(2_000), "2nd");
        assert!(!center.record_crash(3_000), "3rd");
        assert!(center.record_crash(4_000), "4th trips");
        assert!(center.safe_mode());
        assert!(!center.record_crash(5_000), "already in safe mode");
        center.reset();
        assert!(!center.safe_mode());
        assert!(!center.record_crash(6_000), "post-reset counting restarts");
    }

    /// Crashes older than the window are evicted — a loop needs to happen
    /// *within* the 5 minutes.
    #[test]
    fn crashes_outside_the_window_are_evicted() {
        let center = memory_center();
        assert!(!center.record_crash(0));
        assert!(!center.record_crash(1));
        assert!(!center.record_crash(2));
        // Window is 5 min = 300_000 ms; the first three are outside it now.
        assert!(!center.record_crash(300_001));
        assert!(!center.record_crash(300_002));
        assert!(!center.record_crash(300_003));
        assert!(
            center.record_crash(300_004),
            "fresh window trips on its 4th"
        );
    }

    /// Bootstrap counts prior on-disk reports so restarts keep detecting
    /// the loop (M18 T1/T2 across launchd restarts).
    #[test]
    fn bootstrap_counts_prior_reports() -> anyhow::Result<()> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let root: PathBuf = std::env::temp_dir().join(format!(
            "braid-m18-bootstrap-{}-{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)?;
        let config = CrashReportConfig {
            report_dir: root.join("crashes"),
            log_dir: root.join("logs"),
            component: "braidd".to_string(),
            version: "0.2.0".to_string(),
            max_reports: 20,
        };
        fs::create_dir_all(&config.report_dir)?;
        let now = 1_796_371_200_000_i64;
        for index in 0..3 {
            fs::write(
                config
                    .report_dir
                    .join(format!("crash-{}-1-aaaa.log", now - index * 1_000)),
                "synthetic bootstrap report\n",
            )?;
        }
        let center = CrashCenter::new(CrashLoopPolicy::daemon_default(), Some(config));
        let counted = center.bootstrap_from_dir(now)?;
        assert_eq!(counted, 3);
        assert!(!center.safe_mode(), "3 prior crashes stay under the limit");
        assert!(center.record_crash(now), "the next live crash trips");
        Ok(())
    }
}
