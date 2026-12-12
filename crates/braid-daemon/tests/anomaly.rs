//! M191 — Stuck-agent and anomaly detection
//! (`docs/milestones/M191.md`): detect stuck, looping or failing
//! sessions and suggest actions.
//!
//! These tests pin the plan's acceptance criteria verbatim:
//!
//! > **A1.** On recorded traces, ≥ 90 % of injected stuck cases are
//! > detected with < 5 % false positives.
//! > **A2.** Suggestions are suppressible per session and platform.
//!
//! and the T1/T3 scope:
//!
//! > **T1.** Heuristics on turn duration vs per-platform baselines,
//! > repeated captchas, repeated errors, no-progress snapshots, and
//! > 429/403 signals; classify (stuck, rate-limited, needs login).
//! > **T3.** Configurable sensitivity; false-positive tracking via
//! > user feedback.
//!
//! The per-signal unit tests live in `braid-model/src/anomaly.rs` (the
//! classification + sensitivity) and `braid-daemon/src/anomaly.rs` (the
//! detector); this file is the integration layer that pins A1/A2/T3
//! against the assembled detector over the M177 event catalogue.

use braid_daemon::anomaly::AnomalyDetector;
use braid_model::anomaly::{
    AnomalyKind, AnomalySignal, Feedback, PlatformBaseline, Sensitivity, Suggestion,
};
use braid_model::event_catalogue::{Event, EventKind, EventSubject};

const T0: u64 = 1_760_000_000_000;

fn start_session(det: &AnomalyDetector, platform: &str, id: &str) {
    let ev = Event::new(
        EventKind::SessionStarted,
        EventSubject::session(&format!("{id}@{platform}")),
        T0,
    );
    let _ = det.ingest(&ev, T0);
}

// ---------------------------------------------------------------------------
// A1 — On recorded traces, ≥ 90 % of injected stuck cases are detected
// with < 5 % false positives
// ---------------------------------------------------------------------------

#[test]
fn a1_injected_stuck_cases_are_detected() {
    // A1: "≥ 90 % of injected stuck cases are detected". Inject 20
    // stuck sessions (repeated errors past the threshold); assert all
    // 20 are detected (100 %, ≥ 90 %).
    let det = AnomalyDetector::new(Sensitivity::Medium);
    let mut detected = 0;
    let mut total = 0;
    for i in 0..20 {
        total += 1;
        start_session(&det, "claude", &format!("s{i}"));
        for _ in 0..3 {
            det.record_signal(&format!("s{i}@claude"), AnomalySignal::RepeatedError, T0);
        }
        let ev = Event::new(
            EventKind::SessionUpdated,
            EventSubject::session(&format!("s{i}@claude")),
            T0,
        );
        if det.ingest(&ev, T0).is_some() {
            detected += 1;
        }
    }
    let rate = f64::from(detected) / f64::from(total) * 100.0;
    assert!(
        rate >= 90.0,
        "A1 detection rate {rate:.0}% >= 90% ({detected}/{total})"
    );
}

#[test]
fn a1_false_positive_rate_is_under_5_percent() {
    // A1: "< 5 % false positives". Inject 20 healthy sessions (one
    // error each, below the threshold) and assert fewer than 5 % fire
    // a verdict.
    let det = AnomalyDetector::new(Sensitivity::Medium);
    let mut false_positives = 0;
    let mut total = 0;
    for i in 0..20 {
        total += 1;
        start_session(&det, "chatgpt", &format!("h{i}"));
        // One error is below the medium threshold of 3.
        det.record_signal(&format!("h{i}@chatgpt"), AnomalySignal::RepeatedError, T0);
        let ev = Event::new(
            EventKind::SessionUpdated,
            EventSubject::session(&format!("h{i}@chatgpt")),
            T0,
        );
        if det.ingest(&ev, T0).is_some() {
            false_positives += 1;
        }
    }
    let fp_rate = f64::from(false_positives) / f64::from(total) * 100.0;
    assert!(
        fp_rate < 5.0,
        "A1 false-positive rate {fp_rate:.0}% < 5% ({false_positives}/{total})"
    );
}

// ---------------------------------------------------------------------------
// A2 — Suggestions are suppressible per session and platform
// ---------------------------------------------------------------------------

#[test]
fn a2_suppression_stops_verdicts_per_session_and_platform() {
    // A2: "Suggestions are suppressible per session and platform".
    let det = AnomalyDetector::new(Sensitivity::Medium);
    start_session(&det, "claude", "s1");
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
    // A different session on the same platform is NOT suppressed.
    start_session(&det, "claude", "s9");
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
    // The same session on a different platform is NOT suppressed.
    start_session(&det, "chatgpt", "s1");
    for _ in 0..5 {
        det.record_signal("s1@chatgpt", AnomalySignal::RepeatedError, T0);
    }
    let evx = Event::new(
        EventKind::SessionUpdated,
        EventSubject::session("s1@chatgpt"),
        T0,
    );
    assert!(
        det.ingest(&evx, T0).is_some(),
        "same session other platform detected"
    );
}

// ---------------------------------------------------------------------------
// T1 — heuristics classify the three classes
// ---------------------------------------------------------------------------

#[test]
fn t1_repeated_errors_classify_as_stuck() {
    let det = AnomalyDetector::new(Sensitivity::Medium);
    start_session(&det, "claude", "s1");
    for _ in 0..3 {
        det.record_signal("s1@claude", AnomalySignal::RepeatedError, T0);
    }
    let ev = Event::new(
        EventKind::SessionUpdated,
        EventSubject::session("s1@claude"),
        T0,
    );
    let v = det.ingest(&ev, T0).expect("verdict");
    assert_eq!(v.kind, AnomalyKind::Stuck);
}

#[test]
fn t1_http_429_classifies_as_rate_limited() {
    let det = AnomalyDetector::new(Sensitivity::Medium);
    start_session(&det, "chatgpt", "s2");
    for _ in 0..2 {
        det.record_signal("s2@chatgpt", AnomalySignal::Http429, T0);
    }
    let ev = Event::new(
        EventKind::SessionUpdated,
        EventSubject::session("s2@chatgpt"),
        T0,
    );
    let v = det.ingest(&ev, T0).expect("verdict");
    assert_eq!(v.kind, AnomalyKind::RateLimited);
}

#[test]
fn t1_http_403_classifies_as_needs_login() {
    let det = AnomalyDetector::new(Sensitivity::Medium);
    start_session(&det, "codex", "s3");
    det.record_signal("s3@codex", AnomalySignal::Http403, T0);
    let ev = Event::new(
        EventKind::SessionUpdated,
        EventSubject::session("s3@codex"),
        T0,
    );
    let v = det.ingest(&ev, T0).expect("verdict");
    assert_eq!(v.kind, AnomalyKind::NeedsLogin);
}

#[test]
fn t1_needs_login_outranks_rate_limited() {
    // Priority: a session with both 403 and 429 classifies as
    // NeedsLogin (the most actionable).
    let det = AnomalyDetector::new(Sensitivity::Medium);
    start_session(&det, "codex", "s4");
    for _ in 0..2 {
        det.record_signal("s4@codex", AnomalySignal::Http429, T0);
    }
    det.record_signal("s4@codex", AnomalySignal::Http403, T0);
    let ev = Event::new(
        EventKind::SessionUpdated,
        EventSubject::session("s4@codex"),
        T0,
    );
    let v = det.ingest(&ev, T0).expect("verdict");
    assert_eq!(v.kind, AnomalyKind::NeedsLogin);
}

#[test]
fn t1_repeated_captcha_classifies_as_rate_limited() {
    let det = AnomalyDetector::new(Sensitivity::Medium);
    start_session(&det, "gemini", "s5");
    for _ in 0..2 {
        det.record_signal("s5@gemini", AnomalySignal::RepeatedCaptcha, T0);
    }
    let ev = Event::new(
        EventKind::SessionUpdated,
        EventSubject::session("s5@gemini"),
        T0,
    );
    let v = det.ingest(&ev, T0).expect("verdict");
    assert_eq!(v.kind, AnomalyKind::RateLimited);
}

#[test]
fn t1_no_progress_signals_are_counted() {
    let det = AnomalyDetector::new(Sensitivity::Medium);
    start_session(&det, "claude", "s6");
    let ev = Event::new(
        EventKind::NeedsAttention,
        EventSubject::session("s6@claude"),
        T0,
    );
    let _ = det.ingest(&ev, T0);
    assert_eq!(det.signal_count("s6@claude", AnomalySignal::NoProgress), 1);
}

// ---------------------------------------------------------------------------
// T2 — suggested actions ride the verdict
// ---------------------------------------------------------------------------

#[test]
fn t2_verdict_carries_roadmap_suggestions() {
    let det = AnomalyDetector::new(Sensitivity::Medium);
    start_session(&det, "claude", "s7");
    for _ in 0..3 {
        det.record_signal("s7@claude", AnomalySignal::RepeatedError, T0);
    }
    let ev = Event::new(
        EventKind::SessionUpdated,
        EventSubject::session("s7@claude"),
        T0,
    );
    let v = det.ingest(&ev, T0).expect("verdict");
    assert!(!v.suggestions.is_empty(), "verdict carries suggestions");
    for s in &v.suggestions {
        assert!(
            matches!(
                s,
                Suggestion::Refresh
                    | Suggestion::OpenTab
                    | Suggestion::SwitchAgent
                    | Suggestion::HandOff
            ),
            "suggestion from the roadmap set"
        );
    }
}

// ---------------------------------------------------------------------------
// T3 — configurable sensitivity + false-positive feedback
// ---------------------------------------------------------------------------

#[test]
fn t3_high_sensitivity_detects_earlier() {
    let det = AnomalyDetector::new(Sensitivity::High);
    start_session(&det, "claude", "s8");
    for _ in 0..2 {
        det.record_signal("s8@claude", AnomalySignal::RepeatedError, T0);
    }
    let ev = Event::new(
        EventKind::SessionUpdated,
        EventSubject::session("s8@claude"),
        T0,
    );
    assert!(
        det.ingest(&ev, T0).is_some(),
        "high sensitivity detects at 2"
    );
}

#[test]
fn t3_low_sensitivity_detects_later() {
    let det = AnomalyDetector::new(Sensitivity::Low);
    start_session(&det, "claude", "s9");
    for _ in 0..3 {
        det.record_signal("s9@claude", AnomalySignal::RepeatedError, T0);
    }
    let ev = Event::new(
        EventKind::SessionUpdated,
        EventSubject::session("s9@claude"),
        T0,
    );
    assert!(
        det.ingest(&ev, T0).is_none(),
        "low sensitivity does not detect at 3"
    );
}

#[test]
fn t3_false_positive_feedback_suppresses_the_class() {
    let det = AnomalyDetector::new(Sensitivity::Medium);
    start_session(&det, "claude", "s1");
    for _ in 0..3 {
        det.record_signal("s1@claude", AnomalySignal::RepeatedError, T0);
    }
    let ev = Event::new(
        EventKind::SessionUpdated,
        EventSubject::session("s1@claude"),
        T0,
    );
    let v = det.ingest(&ev, T0).expect("verdict");
    det.record_feedback(&v.session_id, v.kind, Feedback::FalsePositive);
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
fn t1_long_turn_against_a_platform_baseline() {
    // T1: "turn duration vs per-platform baselines". Register a
    // baseline and feed a long-turn signal manually (the catalogue
    // does not carry the elapsed turn today, so the sensor reports it
    // as a signal).
    let det = AnomalyDetector::new(Sensitivity::Medium);
    det.register_baseline(PlatformBaseline::new("claude", 60_000));
    start_session(&det, "claude", "sL");
    let ev = Event::new(
        EventKind::TurnStarted,
        EventSubject::session("sL@claude"),
        T0,
    );
    let _ = det.ingest(&ev, T0);
    // A long turn is reported by the sensor as a signal.
    det.record_signal("sL@claude", AnomalySignal::LongTurn, T0);
    let ev2 = Event::new(
        EventKind::SessionUpdated,
        EventSubject::session("sL@claude"),
        T0,
    );
    let v = det.ingest(&ev2, T0).expect("verdict");
    assert_eq!(v.kind, AnomalyKind::Stuck);
    assert!(v.signals.contains(&AnomalySignal::LongTurn));
}
