//! M132 demo (`docs/milestones/M132.md` T1/T4): drives the capture
//! pipeline's daemon seam end to end on the `FakePlatform` — two
//! `capture_report` batches (new artifacts, then the skip vocabulary:
//! dedupe, baseline, disabled) go through the IPC dispatch into the bounded
//! ledger, and the summary + ring are printed.
//!
//! ```sh
//! cargo run -p braid-daemon --example capture_pipeline_demo
//! ```

use braid_daemon::{CAPTURE_EVENT_CAP, Daemon, dispatch_ipc_message};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use braid_proto::{
    CaptureArtifactKind, CaptureOutcome, CaptureSkipReason, CaptureStatus, IpcMessage,
};
use tokio::sync::broadcast;

fn outcome(artifact: &str, captured: bool, reason: Option<CaptureSkipReason>) -> CaptureOutcome {
    CaptureOutcome {
        platform: "zai".into(),
        conversation_id: "c7f3b2a9d8e4".into(),
        artifact_id: format!("https://chat.z.ai/api/v1/files/{artifact}"),
        kind: CaptureArtifactKind::ApiEndpoint,
        status: if captured {
            CaptureStatus::Captured
        } else {
            CaptureStatus::Skipped
        },
        reason,
        url: Some(format!("https://chat.z.ai/api/v1/files/{artifact}")),
    }
}

fn report(outcomes: Vec<CaptureOutcome>) -> IpcMessage {
    IpcMessage::CaptureReport {
        browser: "chrome".into(),
        profile_id: braid_proto::DEFAULT_PROFILE_ID.into(),
        outcomes,
    }
}

fn main() {
    // The dispatch path awaits actor replies: everything runs on one
    // current-thread runtime.
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| format!("demo runtime: {err}"))
        .and_then(|rt| {
            rt.block_on(async {
                let fake = FakePlatform::new();
                let (push_tx, _push_rx) = broadcast::channel(64);
                let daemon = Daemon::start(BraidConfig::default(), push_tx, fake.handles())
                    .await
                    .map_err(|err| format!("demo daemon: {err}"))?;
                println!("M132 capture pipeline — two capture_report batches through dispatch\n");

                // Batch 1: two fresh artifacts arrive 10 s apart (A1) and
                // both are captured exactly once.
                let batch1 = vec![
                    outcome("task-one.zip", true, None),
                    outcome("task-two.zip", true, None),
                ];
                let reply1 = dispatch_ipc_message(report(batch1), &daemon.registry)
                    .await
                    .map_err(|err| format!("batch 1 dispatch: {err}"))?;
                println!("batch 1 (two new artifacts)   -> {reply1:?}");

                // Batch 2: the skip vocabulary — a re-sight (dedupe), a
                // historical artifact (baseline), a switched-off platform
                // (disabled) and an unavailable transport (retryable).
                let batch2 = vec![
                    outcome("task-one.zip", false, Some(CaptureSkipReason::Dedupe)),
                    outcome("task-three.zip", false, Some(CaptureSkipReason::Baseline)),
                    outcome("task-four.zip", false, Some(CaptureSkipReason::Disabled)),
                    outcome(
                        "task-five.zip",
                        false,
                        Some(CaptureSkipReason::TransportUnavailable),
                    ),
                ];
                let reply2 = dispatch_ipc_message(report(batch2), &daemon.registry)
                    .await
                    .map_err(|err| format!("batch 2 dispatch: {err}"))?;
                println!("batch 2 (the skip vocabulary) -> {reply2:?}");

                let summary = daemon.registry.capture_summary().await;
                let ring = daemon.registry.capture_ring().await;
                println!(
                    "\nledger summary: recorded={} captured={} skipped={}",
                    summary.recorded, summary.captured, summary.skipped
                );
                println!(
                    "ledger ring:    {} events (cap {CAPTURE_EVENT_CAP}, INV-13)",
                    ring.len()
                );
                for event in ring.iter().rev().take(6).rev() {
                    let status = match event.status {
                        CaptureStatus::Captured => "captured",
                        CaptureStatus::Skipped => "skipped",
                    };
                    let file = event.artifact_id.rsplit('/').next().unwrap_or("?");
                    println!(
                        "  {:>8} {status:<8} reason={:?} {file}",
                        event.platform, event.reason
                    );
                }
                Ok(())
            })
        });
    if let Err(err) = result {
        eprintln!("capture_pipeline_demo: {err}");
    }
}
