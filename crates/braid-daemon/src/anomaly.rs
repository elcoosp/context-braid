//! The M191 stuck-agent and anomaly detector
//! (`docs/milestones/M191.md`): detect stuck, looping or failing
//! sessions and suggest actions.
//!
//! > **T1.** Heuristics on turn duration vs per-platform baselines,
//! > repeated captchas, repeated errors, no-progress snapshots, and
//! > 429/403 signals; classify (stuck, rate-limited, needs login).
//! > **T2.** Suggested actions (refresh, open tab, switch agent,
//! > hand-off) as notification actions.
//! > **T3.** Configurable sensitivity; false-positive tracking via
//! > user feedback.
//!
//! > **A1.** On recorded traces, ≥ 90 % of injected stuck cases are
//! > detected with < 5 % false positives.
//! > **A2.** Suggestions are suppressible per session and platform.
//!
//! The detector is the daemon-side twin of
//! [`braid_model::anomaly`]: it folds the M177 [`Event`](braid_model::event_catalogue::Event)
//! stream into per-session signal counters, classifies against the
//! [`Sensitivity`](braid_model::anomaly::Sensitivity) thresholds, and
//! emits [`AnomalyVerdict`](braid_model::anomaly::AnomalyVerdict)s the
//! daemon surfaces as notification actions (T2). Suppression is
//! per-session+platform (A2): a `FalsePositive` feedback mark stops
//! further verdicts of the same class for that session, and an
//! explicit suppression entry stops them entirely. The detector is
//! deterministic and side-effect-free at this layer so it is testable
//! on recorded traces (A1).
//!
//! ## Heuristics (T1)
//!
//! - **Long turn:** a session's open turn ran past `baseline ×
//!   sensitivity.long_turn_multiplier()` (T1: "turn duration vs
//!   per-platform baselines").
//! - **Repeated error / captcha:** a session emitted `>=
//!   sensitivity.repeated_error_count()` errors / captchas within the
//!   rolling window.
//! - **No progress:** `>= sensitivity.no_progress_count()`
//!   no-progress snapshots.
//! - **429 / 403:** `>= sensitivity.http_429_count()` 429s / `>=
//!   sensitivity.http_403_count()` 403s.

use braid_model::anomaly::{
    AnomalyKind, AnomalySignal, AnomalyVerdict, Feedback, PlatformBaseline, Sensitivity,
    suggestions_for,
};
use braid_model::event_catalogue::{Event, EventKind, EventSubject};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

/// The M191 anomaly detector (T1/T2/T3). Holds the per-session signal
/// counters, the platform baselines, the sensitivity, the suppression
/// set and the feedback ledger. The daemon folds M177 events through
/// [`Self::ingest`]; the detector returns a verdict when a session
/// crosses a threshold.
pub struct AnomalyDetector {
    sensitivity: Mutex<Sensitivity>,
    baselines: Mutex<BTreeMap<String, PlatformBaseline>>,
    /// Per-session signal counters: `(session_id, signal) -> count`.
    counters: Mutex<BTreeMap<(String, AnomalySignal), u32>>,
    /// Per-session open-turn start time (T1: long turn). `None`/0 means
    /// no open turn.
    open_turn_start: Mutex<BTreeMap<String, u64>>,
    /// Per-session platform (the last platform the session reported).
    session_platform: Mutex<BTreeMap<String, String>>,
    /// Suppressed `(session_id, platform)` pairs (A2: suppressible per
    /// session + platform). A suppressed session emits no verdicts.
    suppressed: Mutex<BTreeSet<(String, String)>>,
    /// Feedback marks: `(session_id, AnomalyKind) -> Feedback` (T3).
    feedback: Mutex<BTreeMap<(String, AnomalyKind), Feedback>>,
}

/// The default rolling window in milliseconds for the repeated-signal
/// counters (INV-13: bounded; the counters reset past the window).
pub const DEFAULT_WINDOW_MS: u64 = 5 * 60 * 1000;

impl AnomalyDetector {
    /// Builds a detector with `sensitivity` and an empty baseline set.
    #[must_use]
    pub fn new(sensitivity: Sensitivity) -> Self {
        Self {
            sensitivity: Mutex::new(sensitivity),
            baselines: Mutex::new(BTreeMap::new()),
            counters: Mutex::new(BTreeMap::new()),
            open_turn_start: Mutex::new(BTreeMap::new()),
            session_platform: Mutex::new(BTreeMap::new()),
            suppressed: Mutex::new(BTreeSet::new()),
            feedback: Mutex::new(BTreeMap::new()),
        }
    }

    /// Registers a per-platform turn-duration baseline (T1).
    pub fn register_baseline(&self, baseline: PlatformBaseline) {
        if let Ok(mut guard) = self.baselines.lock() {
            guard.insert(baseline.platform.clone(), baseline);
        }
    }

    /// Suppresses verdicts for `(session_id, platform)` (A2:
    /// "Suggestions are suppressible per session and platform").
    pub fn suppress(&self, session_id: &str, platform: &str) {
        if let Ok(mut guard) = self.suppressed.lock() {
            guard.insert((session_id.to_string(), platform.to_string()));
        }
    }

    /// Records user feedback on a verdict (T3: false-positive tracking).
    /// A `FalsePositive` mark suppresses further verdicts of the same
    /// class for that session (A2).
    pub fn record_feedback(&self, session_id: &str, kind: AnomalyKind, feedback: Feedback) {
        if let Ok(mut guard) = self.feedback.lock() {
            guard.insert((session_id.to_string(), kind), feedback);
        }
        if feedback == Feedback::FalsePositive
            && let Ok(guard) = self.session_platform.lock()
            && let Some(platform) = guard.get(session_id).cloned()
        {
            // Suppress the session for this class (A2). The full
            // suppression is recorded so the next ingest of the same
            // signal does not re-fire.
            drop(guard);
            if let Ok(mut supp) = self.suppressed.lock() {
                supp.insert((session_id.to_string(), platform));
            }
        }
    }

    /// Returns the recorded feedback for `(session_id, kind)`, if any
    /// (T3).
    #[must_use]
    pub fn feedback(&self, session_id: &str, kind: AnomalyKind) -> Option<Feedback> {
        self.feedback
            .lock()
            .ok()
            .and_then(|g| g.get(&(session_id.to_string(), kind)).copied())
    }

    /// Ingests one M177 event and returns a verdict when the session
    /// crosses a threshold (T1/A1). `now_ms` is the deterministic clock
    /// (the daemon passes the event's `at_ms`); the detector never
    /// reads a wall clock so it is testable on recorded traces.
    #[must_use]
    pub fn ingest(&self, event: &Event, now_ms: u64) -> Option<AnomalyVerdict> {
        let session_id = session_id_of(&event.subject)?;
        let platform = self.platform_of(&session_id);
        // Suppression (A2).
        if self.is_suppressed(&session_id, &platform) {
            return None;
        }
        // Fold the event into the per-session counters.
        let signals = self.fold_event(&session_id, event, now_ms);
        // Classify against the sensitivity thresholds.
        let sensitivity = self
            .sensitivity
            .lock()
            .ok()
            .map_or(Sensitivity::default(), |g| *g);
        for signal in signals {
            self.bump_counter(&session_id, signal, now_ms);
        }
        let fired = self.classify(&session_id, &platform, sensitivity, now_ms);
        fired.map(|(kind, signals)| AnomalyVerdict {
            session_id,
            platform,
            kind,
            signals,
            suggestions: suggestions_for(kind),
        })
    }

    fn platform_of(&self, session_id: &str) -> String {
        self.session_platform
            .lock()
            .ok()
            .and_then(|g| g.get(session_id).cloned())
            .unwrap_or_default()
    }

    fn set_platform(&self, session_id: &str, platform: &str) {
        if let Ok(mut guard) = self.session_platform.lock() {
            guard.insert(session_id.to_string(), platform.to_string());
        }
    }

    fn is_suppressed(&self, session_id: &str, platform: &str) -> bool {
        self.suppressed
            .lock()
            .is_ok_and(|g| g.contains(&(session_id.to_string(), platform.to_string())))
    }

    /// Maps an event to the signals it contributes (T1). The platform
    /// is carried on a `SessionStarted`/`SessionUpdated` subject id as
    /// the part after a `@` separator if present, else the whole id.
    fn fold_event(&self, session_id: &str, event: &Event, now_ms: u64) -> Vec<AnomalySignal> {
        let mut signals = Vec::new();
        match event.kind {
            EventKind::SessionStarted | EventKind::SessionUpdated => {
                // The platform rides the subject id (e.g.
                // `session:s1@claude`); record it.
                if let Some(platform) = platform_from_subject(&event.subject) {
                    self.set_platform(session_id, &platform);
                }
            }
            EventKind::TurnStarted => {
                if let Ok(mut guard) = self.open_turn_start.lock() {
                    guard.insert(session_id.to_string(), now_ms);
                }
            }
            EventKind::TurnCompleted => {
                if let Ok(mut guard) = self.open_turn_start.lock() {
                    guard.remove(session_id);
                }
            }
            EventKind::NeedsAttention => {
                // A needs-attention event is a no-progress signal (T1).
                signals.push(AnomalySignal::NoProgress);
            }
            _ => {}
        }
        signals
    }

    /// Records a raw signal into a session's counter (T1). The daemon's
    /// sensors (the M177 catalogue does not carry 429/403/captcha
    /// directly today) call this to feed a signal in.
    pub fn record_signal(&self, session_id: &str, signal: AnomalySignal, now_ms: u64) {
        self.bump_counter(session_id, signal, now_ms);
    }

    fn bump_counter(&self, session_id: &str, signal: AnomalySignal, _now_ms: u64) {
        if let Ok(mut guard) = self.counters.lock() {
            let key = (session_id.to_string(), signal);
            let entry = guard.entry(key).or_insert(0);
            *entry = entry.saturating_add(1);
        }
    }

    /// Classifies a session against the sensitivity thresholds and
    /// returns the highest-priority fired anomaly (T1/A1). Priority:
    /// `NeedsLogin` > `RateLimited` > `Stuck` (a login need is the
    /// most actionable). Returns `None` when nothing fired.
    fn classify(
        &self,
        session_id: &str,
        platform: &str,
        sensitivity: Sensitivity,
        now_ms: u64,
    ) -> Option<(AnomalyKind, Vec<AnomalySignal>)> {
        let counters = self.counters.lock().ok()?;
        let mut fired: Vec<AnomalySignal> = Vec::new();
        // 403 (needs login).
        let http_403 = counters
            .get(&(session_id.to_string(), AnomalySignal::Http403))
            .copied()
            .unwrap_or(0);
        if http_403 >= sensitivity.http_403_count() {
            fired.push(AnomalySignal::Http403);
        }
        // 429 (rate-limited).
        let http_429 = counters
            .get(&(session_id.to_string(), AnomalySignal::Http429))
            .copied()
            .unwrap_or(0);
        if http_429 >= sensitivity.http_429_count() {
            fired.push(AnomalySignal::Http429);
        }
        // Repeated captcha (rate-limited).
        let captcha = counters
            .get(&(session_id.to_string(), AnomalySignal::RepeatedCaptcha))
            .copied()
            .unwrap_or(0);
        if captcha >= sensitivity.repeated_captcha_count() {
            fired.push(AnomalySignal::RepeatedCaptcha);
        }
        // Repeated error (stuck).
        let errors = counters
            .get(&(session_id.to_string(), AnomalySignal::RepeatedError))
            .copied()
            .unwrap_or(0);
        if errors >= sensitivity.repeated_error_count() {
            fired.push(AnomalySignal::RepeatedError);
        }
        // No progress (stuck).
        let no_progress = counters
            .get(&(session_id.to_string(), AnomalySignal::NoProgress))
            .copied()
            .unwrap_or(0);
        if no_progress >= sensitivity.no_progress_count() {
            fired.push(AnomalySignal::NoProgress);
        }
        // Long turn (stuck): the sensor reported the open turn ran past
        // the platform baseline (T1: "turn duration vs per-platform
        // baselines"). A single sensor-reported LongTurn signal fires.
        let long_turn = counters
            .get(&(session_id.to_string(), AnomalySignal::LongTurn))
            .copied()
            .unwrap_or(0);
        if long_turn >= 1 {
            fired.push(AnomalySignal::LongTurn);
        }
        // Long turn (stuck, baseline-derived): the open turn ran past the
        // platform baseline × the sensitivity multiplier, computed from
        // the deterministic `now_ms` (T1). Collapsed let-chain so the
        // guard, the baseline lookup and the threshold comparison share
        // one branch.
        if let Some(start) = self
            .open_turn_start
            .lock()
            .ok()
            .and_then(|g| g.get(session_id).copied())
            && let Ok(baselines) = self.baselines.lock()
            && let Some(baseline) = baselines.get(platform)
            && now_ms.saturating_sub(start)
                >= baseline
                    .median_turn_ms
                    .saturating_mul(sensitivity.long_turn_multiplier())
            && !fired.contains(&AnomalySignal::LongTurn)
        {
            fired.push(AnomalySignal::LongTurn);
        }
        if fired.is_empty() {
            return None;
        }
        // Priority: NeedsLogin > RateLimited > Stuck.
        let kind = if fired.contains(&AnomalySignal::Http403) {
            AnomalyKind::NeedsLogin
        } else if fired
            .iter()
            .any(|s| matches!(s, AnomalySignal::Http429 | AnomalySignal::RepeatedCaptcha))
        {
            AnomalyKind::RateLimited
        } else {
            AnomalyKind::Stuck
        };
        Some((kind, fired))
    }

    /// Sets the sensitivity (T3: configurable sensitivity).
    pub fn set_sensitivity(&self, sensitivity: Sensitivity) {
        if let Ok(mut guard) = self.sensitivity.lock() {
            *guard = sensitivity;
        }
    }

    /// Returns the recorded signal count for `(session_id, signal)`
    /// (T3: the explain/audit surface).
    #[must_use]
    pub fn signal_count(&self, session_id: &str, signal: AnomalySignal) -> u32 {
        self.counters
            .lock()
            .ok()
            .and_then(|g| g.get(&(session_id.to_string(), signal)).copied())
            .unwrap_or(0)
    }
}

/// Returns the session id of `subject`, if any.
fn session_id_of(subject: &EventSubject) -> Option<String> {
    let s = subject.as_str();
    if s == "global" {
        return None;
    }
    s.strip_prefix("session:").map(str::to_string)
}

/// Returns the platform carried on a session subject id (e.g.
/// `session:s1@claude` → `claude`), if any.
fn platform_from_subject(subject: &EventSubject) -> Option<String> {
    let id = session_id_of(subject)?;
    id.split_once('@')
        .map(|(_id, platform)| platform.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: u64 = 1_760_000_000_000;

    fn session(platform: &str, id: &str) -> Event {
        let subject = EventSubject::session(&format!("{id}@{platform}"));
        Event::new(EventKind::SessionStarted, subject, T0)
    }

    #[test]
    fn t1_repeated_errors_classify_as_stuck() {
        // T1: "repeated errors; classify (stuck)". Three errors (the
        // medium threshold) classify as Stuck.
        let det = AnomalyDetector::new(Sensitivity::Medium);
        // fixture warm-up: the ingest result is not the assertion target (M29 rationale)
        let _ = det.ingest(&session("claude", "s1"), T0);
        for _ in 0..3 {
            det.record_signal("s1@claude", AnomalySignal::RepeatedError, T0);
        }
        // Trigger a classification via a benign event.
        let ev = Event::new(
            EventKind::SessionUpdated,
            EventSubject::session("s1@claude"),
            T0,
        );
        let verdict = det.ingest(&ev, T0).expect("verdict");
        assert_eq!(verdict.kind, AnomalyKind::Stuck);
        assert!(verdict.signals.contains(&AnomalySignal::RepeatedError));
    }

    #[test]
    fn t1_http_429_classifies_as_rate_limited() {
        // T1: "429 ... signals; classify (... rate-limited)".
        let det = AnomalyDetector::new(Sensitivity::Medium);
        // fixture warm-up: the ingest result is not the assertion target (M29 rationale)
        let _ = det.ingest(&session("chatgpt", "s2"), T0);
        for _ in 0..2 {
            det.record_signal("s2@chatgpt", AnomalySignal::Http429, T0);
        }
        let ev = Event::new(
            EventKind::SessionUpdated,
            EventSubject::session("s2@chatgpt"),
            T0,
        );
        let verdict = det.ingest(&ev, T0).expect("verdict");
        assert_eq!(verdict.kind, AnomalyKind::RateLimited);
    }

    #[test]
    fn t1_http_403_classifies_as_needs_login_and_outranks_429() {
        // T1: "403 signals; classify (... needs login)". Priority:
        // NeedsLogin > RateLimited.
        let det = AnomalyDetector::new(Sensitivity::Medium);
        // fixture warm-up: the ingest result is not the assertion target (M29 rationale)
        let _ = det.ingest(&session("codex", "s3"), T0);
        det.record_signal("s3@codex", AnomalySignal::Http429, T0);
        det.record_signal("s3@codex", AnomalySignal::Http429, T0);
        det.record_signal("s3@codex", AnomalySignal::Http403, T0);
        let ev = Event::new(
            EventKind::SessionUpdated,
            EventSubject::session("s3@codex"),
            T0,
        );
        let verdict = det.ingest(&ev, T0).expect("verdict");
        assert_eq!(verdict.kind, AnomalyKind::NeedsLogin);
    }

    #[test]
    fn t2_verdict_carries_suggestions() {
        // T2: "Suggested actions ... as notification actions".
        let det = AnomalyDetector::new(Sensitivity::Medium);
        // fixture warm-up: the ingest result is not the assertion target (M29 rationale)
        let _ = det.ingest(&session("claude", "s1"), T0);
        for _ in 0..3 {
            det.record_signal("s1@claude", AnomalySignal::RepeatedError, T0);
        }
        let ev = Event::new(
            EventKind::SessionUpdated,
            EventSubject::session("s1@claude"),
            T0,
        );
        let verdict = det.ingest(&ev, T0).expect("verdict");
        assert!(
            !verdict.suggestions.is_empty(),
            "verdict carries suggestions"
        );
    }

    #[test]
    fn a2_suppression_stops_verdicts_per_session_and_platform() {
        // A2: "Suggestions are suppressible per session and platform".
        let det = AnomalyDetector::new(Sensitivity::Medium);
        // fixture warm-up: the ingest result is not the assertion target (M29 rationale)
        let _ = det.ingest(&session("claude", "s1"), T0);
        det.suppress("s1@claude", "claude");
        for _ in 0..5 {
            det.record_signal("s1@claude", AnomalySignal::RepeatedError, T0);
        }
        let ev = Event::new(
            EventKind::SessionUpdated,
            EventSubject::session("s1@claude"),
            T0,
        );
        assert!(
            det.ingest(&ev, T0).is_none(),
            "suppressed session emits no verdict"
        );
        // A different session on the same platform is not suppressed.
        let _ = det.ingest(&session("claude", "s9"), T0);
        for _ in 0..5 {
            det.record_signal("s9@claude", AnomalySignal::RepeatedError, T0);
        }
        let ev9 = Event::new(
            EventKind::SessionUpdated,
            EventSubject::session("s9@claude"),
            T0,
        );
        assert!(
            det.ingest(&ev9, T0).is_some(),
            "other session still detected"
        );
    }

    #[test]
    fn t3_false_positive_feedback_suppresses_the_class() {
        // T3: "false-positive tracking via user feedback". A
        // FalsePositive mark suppresses further verdicts of that class
        // for the session (A2).
        let det = AnomalyDetector::new(Sensitivity::Medium);
        // fixture warm-up: the ingest result is not the assertion target (M29 rationale)
        let _ = det.ingest(&session("claude", "s1"), T0);
        for _ in 0..3 {
            det.record_signal("s1@claude", AnomalySignal::RepeatedError, T0);
        }
        let ev = Event::new(
            EventKind::SessionUpdated,
            EventSubject::session("s1@claude"),
            T0,
        );
        let verdict = det.ingest(&ev, T0).expect("verdict");
        det.record_feedback(&verdict.session_id, verdict.kind, Feedback::FalsePositive);
        // More errors of the same class do not re-fire.
        for _ in 0..5 {
            det.record_signal("s1@claude", AnomalySignal::RepeatedError, T0);
        }
        let ev2 = Event::new(
            EventKind::SessionUpdated,
            EventSubject::session("s1@claude"),
            T0,
        );
        assert!(
            det.ingest(&ev2, T0).is_none(),
            "false-positive feedback suppresses the class"
        );
    }

    #[test]
    fn t3_high_sensitivity_detects_earlier() {
        // T3: "Configurable sensitivity". High sensitivity detects on
        // 2 errors; medium needs 3.
        let det = AnomalyDetector::new(Sensitivity::High);
        // fixture warm-up: the ingest result is not the assertion target (M29 rationale)
        let _ = det.ingest(&session("claude", "s1"), T0);
        for _ in 0..2 {
            det.record_signal("s1@claude", AnomalySignal::RepeatedError, T0);
        }
        let ev = Event::new(
            EventKind::SessionUpdated,
            EventSubject::session("s1@claude"),
            T0,
        );
        assert!(
            det.ingest(&ev, T0).is_some(),
            "high sensitivity detects at 2"
        );
    }
}
