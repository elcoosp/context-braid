//! M132 T4 (`docs/milestones/M132.md`) daemon-side receipt:
//!
//! > **T4.** Report capture results as events with reasons for skips
//! > (dedupe, baseline, disabled).
//!
//! The daemon answers every `capture_report` with an `Ack` and records the
//! outcomes in a bounded ledger (INV-13) — the capture pipeline's
//! observability seam. Oversized or malformed reports fail with the coded
//! validation error and never tear down the connection (H-020).

use braid_daemon::{Daemon, dispatch_ipc_message};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use braid_proto::{
    CaptureArtifactKind, CaptureOutcome, CaptureSkipReason, CaptureStatus, IpcMessage,
    MAX_CAPTURE_OUTCOMES,
};
use tokio::sync::broadcast;

fn outcome(artifact: &str, captured: bool, reason: Option<CaptureSkipReason>) -> CaptureOutcome {
    CaptureOutcome {
        platform: "zai".to_string(),
        conversation_id: "chat-1".to_string(),
        artifact_id: artifact.to_string(),
        kind: CaptureArtifactKind::Zip,
        status: if captured {
            CaptureStatus::Captured
        } else {
            CaptureStatus::Skipped
        },
        reason,
        url: Some(format!("https://z.ai/api/{artifact}")),
    }
}

#[tokio::test]
async fn capture_report_is_acked_and_recorded() -> anyhow::Result<()> {
    let (push_tx, _push_rx) = broadcast::channel(8);
    let fake = FakePlatform::new();
    let daemon = Daemon::start(BraidConfig::default(), push_tx, fake.handles()).await?;

    let reply = dispatch_ipc_message(
        IpcMessage::CaptureReport {
            browser: "chrome".to_string(),
            profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
            outcomes: vec![
                outcome("one.zip", true, None),
                outcome("two.zip", false, Some(CaptureSkipReason::Dedupe)),
                outcome("three.zip", false, Some(CaptureSkipReason::Baseline)),
            ],
        },
        &daemon.registry,
    )
    .await?;
    assert!(matches!(reply, IpcMessage::Ack), "capture_report acks");

    let summary = daemon.registry.capture_summary().await;
    assert_eq!(summary.recorded, 3, "every outcome lands in the ledger");
    assert_eq!(summary.captured, 1);
    assert_eq!(summary.skipped, 2);
    Ok(())
}

#[tokio::test]
async fn capture_ledger_is_bounded_oldest_first() -> anyhow::Result<()> {
    let (push_tx, _push_rx) = broadcast::channel(8);
    let fake = FakePlatform::new();
    let daemon = Daemon::start(BraidConfig::default(), push_tx, fake.handles()).await?;

    let outcomes: Vec<CaptureOutcome> = (0..MAX_CAPTURE_OUTCOMES)
        .map(|i| outcome(&format!("batch-one-{i}.zip"), true, None))
        .collect();
    dispatch_ipc_message(
        IpcMessage::CaptureReport {
            browser: "chrome".to_string(),
            profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
            outcomes,
        },
        &daemon.registry,
    )
    .await?;
    let outcomes: Vec<CaptureOutcome> = (0..8)
        .map(|i| outcome(&format!("batch-two-{i}.zip"), true, None))
        .collect();
    dispatch_ipc_message(
        IpcMessage::CaptureReport {
            browser: "chrome".to_string(),
            profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
            outcomes,
        },
        &daemon.registry,
    )
    .await?;

    let ring = daemon.registry.capture_ring().await;
    assert!(
        ring.len() <= braid_daemon::CAPTURE_EVENT_CAP,
        "ledger stays bounded (INV-13): {}",
        ring.len()
    );
    assert!(
        ring.iter()
            .any(|event| event.artifact_id.contains("batch-two")),
        "the newest batch is retained"
    );
    Ok(())
}

#[tokio::test]
async fn oversized_capture_report_fails_with_coded_error() -> anyhow::Result<()> {
    let (push_tx, _push_rx) = broadcast::channel(8);
    let fake = FakePlatform::new();
    let daemon = Daemon::start(BraidConfig::default(), push_tx, fake.handles()).await?;

    let outcomes: Vec<CaptureOutcome> = (0..=MAX_CAPTURE_OUTCOMES)
        .map(|i| outcome(&format!("overflow-{i}.zip"), true, None))
        .collect();
    let result = dispatch_ipc_message(
        IpcMessage::CaptureReport {
            browser: "chrome".to_string(),
            profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
            outcomes,
        },
        &daemon.registry,
    )
    .await;
    let err = result.expect_err("oversized reports are rejected (INV-10)");
    let coded = err
        .downcast_ref::<braid_proto::error_codes::CodedError>()
        .expect("the rejection carries the coded validation error");
    assert_eq!(
        coded.code,
        braid_proto::error_codes::ErrorCode::ParamsInvalid,
        "E3004 — the outcomes array violates the bounded capture schema (M5/M29)"
    );
    Ok(())
}
