//! M191 demo (`docs/milestones/M191.md`): drives the anomaly detector —
//! ingests a recorded session trace, classifies a stuck session, a
//! rate-limited session and a needs-login session, shows suppression
//! per session+platform, and false-positive feedback.
//!
//! ```sh
//! cargo run -p braid-daemon --example anomaly_demo
//! ```

use braid_daemon::anomaly::AnomalyDetector;
use braid_model::anomaly::{AnomalySignal, Feedback, PlatformBaseline, Sensitivity};
use braid_model::event_catalogue::{Event, EventKind, EventSubject};

const T0: u64 = 1_760_000_000_000;

fn main() {
    let det = AnomalyDetector::new(Sensitivity::Medium);
    det.register_baseline(PlatformBaseline::new("claude", 60_000));

    println!("M191 anomaly detection — stuck / rate-limited / needs-login\n");

    // 1. A stuck session (repeated errors).
    let start = Event::new(
        EventKind::SessionStarted,
        EventSubject::session("s1@claude"),
        T0,
    );
    let _ = det.ingest(&start, T0);
    for _ in 0..3 {
        det.record_signal("s1@claude", AnomalySignal::RepeatedError, T0);
    }
    let ev = Event::new(
        EventKind::SessionUpdated,
        EventSubject::session("s1@claude"),
        T0,
    );
    match det.ingest(&ev, T0) {
        Some(v) => println!(
            "s1@claude → {:?} (signals: {:?}, suggestions: {:?})",
            v.kind,
            v.signals.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
            v.suggestions.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
        ),
        None => println!("s1@claude → no verdict"),
    }

    // 2. A rate-limited session (429s).
    let start2 = Event::new(
        EventKind::SessionStarted,
        EventSubject::session("s2@chatgpt"),
        T0,
    );
    let _ = det.ingest(&start2, T0);
    for _ in 0..2 {
        det.record_signal("s2@chatgpt", AnomalySignal::Http429, T0);
    }
    let ev2 = Event::new(
        EventKind::SessionUpdated,
        EventSubject::session("s2@chatgpt"),
        T0,
    );
    if let Some(v) = det.ingest(&ev2, T0) {
        println!("s2@chatgpt → {:?}", v.kind);
    }

    // 3. A needs-login session (403).
    let start3 = Event::new(
        EventKind::SessionStarted,
        EventSubject::session("s3@codex"),
        T0,
    );
    let _ = det.ingest(&start3, T0);
    det.record_signal("s3@codex", AnomalySignal::Http403, T0);
    let ev3 = Event::new(
        EventKind::SessionUpdated,
        EventSubject::session("s3@codex"),
        T0,
    );
    if let Some(v) = det.ingest(&ev3, T0) {
        println!("s3@codex → {:?}", v.kind);
    }

    // 4. A2: suppression per session+platform.
    det.suppress("s1@claude", "claude");
    for _ in 0..5 {
        det.record_signal("s1@claude", AnomalySignal::RepeatedError, T0);
    }
    let ev4 = Event::new(
        EventKind::SessionUpdated,
        EventSubject::session("s1@claude"),
        T0,
    );
    println!(
        "s1@claude (suppressed) → {:?}",
        det.ingest(&ev4, T0).is_none()
    );

    // 5. T3: false-positive feedback suppresses the class.
    det.record_feedback(
        "s2@chatgpt",
        braid_model::anomaly::AnomalyKind::RateLimited,
        Feedback::FalsePositive,
    );
    for _ in 0..5 {
        det.record_signal("s2@chatgpt", AnomalySignal::Http429, T0);
    }
    let ev5 = Event::new(
        EventKind::SessionUpdated,
        EventSubject::session("s2@chatgpt"),
        T0,
    );
    println!(
        "s2@chatgpt (false-positive) → {:?}",
        det.ingest(&ev5, T0).is_none()
    );
}
