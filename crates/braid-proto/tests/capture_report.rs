//! M132 T4 (`docs/milestones/M132.md`) wire contract:
//!
//! > **T4.** Report capture results as events with reasons for skips
//! > (dedupe, baseline, disabled).
//!
//! The extension reports every capture attempt over the native-messaging
//! path as a `capture_report` IPC message; these tests pin the serde shape
//! (`snake_case` tagging, `profile_id` default per M46) and the bounded-payload
//! helpers the daemon handler enforces (INV-10: every input is size-bounded).

use braid_proto::{
    CaptureArtifactKind, CaptureOutcome, CaptureSkipReason, CaptureStatus, IpcMessage,
    MAX_CAPTURE_OUTCOMES, capture_outcomes_payload_excess,
};

fn sample_outcome(captured: bool) -> CaptureOutcome {
    CaptureOutcome {
        platform: "zai".to_string(),
        conversation_id: "chat-1".to_string(),
        artifact_id: "https://z.ai/api/task.zip".to_string(),
        kind: CaptureArtifactKind::ApiEndpoint,
        status: if captured {
            CaptureStatus::Captured
        } else {
            CaptureStatus::Skipped
        },
        reason: if captured {
            None
        } else {
            Some(CaptureSkipReason::Baseline)
        },
        url: Some("https://z.ai/api/task.zip".to_string()),
    }
}

#[test]
fn capture_report_round_trips_on_the_v1_wire() {
    let msg = IpcMessage::CaptureReport {
        browser: "chrome".to_string(),
        profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
        outcomes: vec![sample_outcome(true), sample_outcome(false)],
    };
    let json = serde_json::to_string(&msg).expect("capture_report serializes");
    assert!(
        json.contains("\"type\":\"capture_report\""),
        "snake_case tagged variant on the v1 wire: {json}"
    );
    let back: IpcMessage = serde_json::from_str(&json).expect("capture_report deserializes");
    match back {
        IpcMessage::CaptureReport {
            browser,
            profile_id,
            outcomes,
        } => {
            assert_eq!(browser, "chrome");
            assert_eq!(profile_id, braid_proto::DEFAULT_PROFILE_ID);
            assert_eq!(outcomes.len(), 2);
            assert_eq!(outcomes[0].status, CaptureStatus::Captured);
            assert_eq!(outcomes[1].reason, Some(CaptureSkipReason::Baseline));
        }
        other => panic!("unexpected round-trip variant: {other:?}"),
    }
}

#[test]
fn skip_reasons_cover_the_plan_vocabulary() {
    for reason in [
        CaptureSkipReason::Dedupe,
        CaptureSkipReason::Baseline,
        CaptureSkipReason::Disabled,
        CaptureSkipReason::TransportUnavailable,
    ] {
        let json = serde_json::to_string(&reason).expect("reason serializes");
        let back: CaptureSkipReason = serde_json::from_str(&json).expect("reason round-trips");
        assert_eq!(back, reason, "reason {json} survives the wire");
    }
}

#[test]
fn payload_bound_rejects_oversized_batches() {
    let within: Vec<CaptureOutcome> = (0..MAX_CAPTURE_OUTCOMES)
        .map(|i| CaptureOutcome {
            artifact_id: format!("artifact-{i}"),
            ..sample_outcome(true)
        })
        .collect();
    assert_eq!(capture_outcomes_payload_excess(&within), 0);

    let over: Vec<CaptureOutcome> = (0..=MAX_CAPTURE_OUTCOMES)
        .map(|i| CaptureOutcome {
            artifact_id: format!("artifact-{i}"),
            ..sample_outcome(true)
        })
        .collect();
    assert_eq!(capture_outcomes_payload_excess(&over), 1);
}
