//! M146 (`docs/milestones/M146.md`) — the composer-delivery report: the
//! extension half of the `deliver_context` push the M182 confirm fires.
//!
//! The plan line pinned here (quote for plan-fidelity):
//!
//! > **Goal.** Insert a context pack or prompt into the matched agent
//! > tab's composer (text or file upload) with explicit confirmation.
//!
//! The composer-insertion engine (`composer_delivery.ts`, M146 T1/T2/T3)
//! is the tested seam; what this train completes is the loop's honest
//! receipt: the worker consumes the pushed `deliver_context` command,
//! performs the insertion through the same engine and reports the typed
//! outcome back — the daemon records it in a bounded ledger (INV-13) so
//! the push is observable end-to-end (INV-15: delivered, degraded,
//! refused — never a fabricated insertion). Oversized or malformed
//! reports fail with the coded validation error and never tear down the
//! connection (H-020).

use braid_daemon::{Daemon, dispatch_ipc_message};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use braid_proto::{
    DeliverContextOutcome, DeliverOutcomeKind, IpcMessage, MAX_DELIVER_REPORT_FIELD_LEN,
    deliver_context_outcome_fields_bounded,
};
use tokio::sync::broadcast;

fn outcome(tab_id: i64, kind: DeliverOutcomeKind) -> DeliverContextOutcome {
    DeliverContextOutcome {
        session_id: "sess-ci-fix".to_string(),
        tab_id,
        kind,
        reason: None,
    }
}

#[tokio::test]
async fn deliver_context_report_is_acked_and_recorded() -> anyhow::Result<()> {
    let (push_tx, _push_rx) = broadcast::channel(8);
    let fake = FakePlatform::new();
    let daemon = Daemon::start(BraidConfig::default(), push_tx, fake.handles()).await?;

    let reply = dispatch_ipc_message(
        IpcMessage::DeliverContextReport {
            browser: "chrome".to_string(),
            profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
            outcome: outcome(11, DeliverOutcomeKind::Delivered),
        },
        &daemon.registry,
    )
    .await?;
    assert!(matches!(reply, IpcMessage::Ack), "the report acks");

    let summary = daemon.registry.deliver_context_summary().await;
    assert_eq!(summary.recorded, 1, "the outcome lands in the ledger");
    assert_eq!(summary.delivered, 1);
    assert_eq!(summary.degraded, 0);
    Ok(())
}

#[tokio::test]
async fn deliver_context_degradations_are_counted_honestly() -> anyhow::Result<()> {
    let (push_tx, _push_rx) = broadcast::channel(8);
    let fake = FakePlatform::new();
    let daemon = Daemon::start(BraidConfig::default(), push_tx, fake.handles()).await?;

    for kind in [
        DeliverOutcomeKind::ClipboardFallback,
        DeliverOutcomeKind::ComposerNotFound,
        DeliverOutcomeKind::ComposerLocked,
    ] {
        let reply = dispatch_ipc_message(
            IpcMessage::DeliverContextReport {
                browser: "chrome".to_string(),
                profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
                outcome: outcome(12, kind),
            },
            &daemon.registry,
        )
        .await?;
        assert!(matches!(reply, IpcMessage::Ack));
    }
    let summary = daemon.registry.deliver_context_summary().await;
    assert_eq!(summary.recorded, 3);
    assert_eq!(summary.delivered, 0, "a degraded push is not a delivery");
    assert_eq!(summary.degraded, 3);
    Ok(())
}

#[tokio::test]
async fn deliver_context_ledger_is_bounded_oldest_first() -> anyhow::Result<()> {
    let (push_tx, _push_rx) = broadcast::channel(8);
    let fake = FakePlatform::new();
    let daemon = Daemon::start(BraidConfig::default(), push_tx, fake.handles()).await?;

    let batches = 5;
    for batch in 0..batches {
        for tab in 0..64 {
            let reply = dispatch_ipc_message(
                IpcMessage::DeliverContextReport {
                    browser: "chrome".to_string(),
                    profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
                    outcome: outcome(batch * 100 + tab, DeliverOutcomeKind::Delivered),
                },
                &daemon.registry,
            )
            .await?;
            assert!(matches!(reply, IpcMessage::Ack));
        }
    }
    let ring = daemon.registry.deliver_context_ring().await;
    assert!(ring.len() <= 256, "the ledger is bounded (INV-13)");
    // Oldest first: with 320 pushes over the 256 cap the first 64 are
    // evicted, so the first kept tab id is batch 1's first tab (100).
    assert_eq!(
        ring.first().map(|o| o.tab_id),
        Some(100),
        "oldest kept order"
    );
    Ok(())
}

#[tokio::test]
async fn deliver_context_report_is_size_bounded() -> anyhow::Result<()> {
    assert!(deliver_context_outcome_fields_bounded(
        &DeliverContextOutcome {
            session_id: "sess-ok".to_string(),
            tab_id: 1,
            kind: DeliverOutcomeKind::Failed,
            reason: Some("composer vanished".to_string()),
        }
    ));
    let oversized = DeliverContextOutcome {
        session_id: "s".repeat(MAX_DELIVER_REPORT_FIELD_LEN + 1),
        tab_id: 1,
        kind: DeliverOutcomeKind::Delivered,
        reason: None,
    };
    assert!(
        !deliver_context_outcome_fields_bounded(&oversized),
        "an oversized session id is rejected"
    );

    let (push_tx, _push_rx) = broadcast::channel(8);
    let fake = FakePlatform::new();
    let daemon = Daemon::start(BraidConfig::default(), push_tx, fake.handles()).await?;
    let err = dispatch_ipc_message(
        IpcMessage::DeliverContextReport {
            browser: "chrome".to_string(),
            profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
            outcome: oversized,
        },
        &daemon.registry,
    )
    .await
    .expect_err("an oversized report is the coded validation error");
    let coded = err
        .downcast_ref::<braid_proto::error_codes::CodedError>()
        .ok_or_else(|| anyhow::anyhow!("the rejection is the coded E3004 error"))?;
    assert_eq!(
        coded.code.code(),
        braid_proto::error_codes::ErrorCode::ParamsInvalid.code()
    );
    Ok(())
}
