//! Criterion capture-report bench (M132 T4, `docs/milestones/M132.md`): the
//! wire + ledger cost of the capture pipeline's reporting seam — one
//! full `capture_report` batch (the bounded `MAX_CAPTURE_OUTCOMES`
//! payload) serialized and re-parsed end to end. Runs with
//! `cargo bench -p braid-proto --bench capture_report_criterion`.

use braid_proto::{
    CaptureArtifactKind, CaptureOutcome, CaptureSkipReason, CaptureStatus, IpcMessage,
    MAX_CAPTURE_OUTCOMES,
};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

fn outcome(index: usize, captured: bool) -> CaptureOutcome {
    let reason = if captured {
        None
    } else {
        Some(CaptureSkipReason::Dedupe)
    };
    CaptureOutcome {
        platform: "zai".into(),
        conversation_id: format!("chat-{index}"),
        artifact_id: format!("https://chat.z.ai/api/v1/files/task-{index}.zip?sig=abcdef"),
        kind: CaptureArtifactKind::ApiEndpoint,
        status: if captured {
            CaptureStatus::Captured
        } else {
            CaptureStatus::Skipped
        },
        reason,
        url: Some(format!(
            "https://chat.z.ai/api/v1/files/task-{index}.zip?sig=abcdef"
        )),
    }
}

fn full_report() -> IpcMessage {
    let outcomes: Vec<CaptureOutcome> = (0..MAX_CAPTURE_OUTCOMES)
        .map(|i| outcome(i, i % 4 != 0))
        .collect();
    IpcMessage::CaptureReport {
        browser: "chrome".into(),
        profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
        outcomes,
    }
}

fn bench_capture_report_round_trip(c: &mut Criterion) {
    let msg = full_report();
    c.bench_function("capture_report/v1_round_trip_full_batch", |b| {
        b.iter(|| {
            let json = serde_json::to_string(black_box(&msg)).unwrap_or_default();
            let back: Result<IpcMessage, _> = serde_json::from_str(black_box(&json));
            black_box(back.is_ok());
        });
    });
    c.bench_function("capture_report/v1_serialize_full_batch", |b| {
        b.iter(|| {
            let json = serde_json::to_string(black_box(&msg)).unwrap_or_default();
            black_box(json.len());
        });
    });
}

criterion_group!(benches, bench_capture_report_round_trip);
criterion_main!(benches);
