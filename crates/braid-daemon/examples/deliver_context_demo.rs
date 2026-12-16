//! M146 demo (`docs/milestones/M146.md`): the deliver-context-to-agent-tab
//! seam end to end, in process — the §7 `deliver_context` push the M182
//! confirm fires, the worker's honest receipt (the composer-delivery
//! outcome vocabulary) and the daemon's bounded deliver ledger, with every
//! step printed.
//!
//! ```sh
//! cargo run -p braid-daemon --example deliver_context_demo
//! ```

use braid_daemon::{Daemon, dispatch_ipc_message};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use braid_proto::{DeliverContextOutcome, DeliverOutcomeKind, IpcMessage};
use tokio::sync::broadcast;

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async_main())
}

async fn async_main() -> anyhow::Result<()> {
    let (push_tx, _push_rx) = broadcast::channel(16);
    let fake = FakePlatform::new();
    let daemon = Daemon::start(BraidConfig::default(), push_tx, fake.handles()).await?;

    // The push: what the M182 confirm's registry arm sends to the bound
    // target (the §7 browser_command with the deliver_context action — the
    // worker half performs the composer insertion, never a submit, M146 A2).
    let push = serde_json::json!({
        "type": "browser_command",
        "browser": "chrome",
        "profile_id": braid_proto::DEFAULT_PROFILE_ID,
        "commands": [{
            "action": "deliver_context",
            "profile_id": braid_proto::DEFAULT_PROFILE_ID,
            "window_id": 1,
            "tab_id": 11,
            "session_id": "sess-ci-fix",
            "text": "## failing CI\n- build: test_connect timed out\n…",
        }]
    });
    println!("push  -> {push}");

    // The receipt: the worker reports the typed outcome (here the honest
    // delivery; the ledger also records the clipboard/locked/not-found
    // degradations and bounded failures — INV-15).
    let receipt = DeliverContextOutcome {
        session_id: "sess-ci-fix".to_string(),
        tab_id: 11,
        kind: DeliverOutcomeKind::Delivered,
        reason: None,
    };
    let reply = dispatch_ipc_message(
        IpcMessage::DeliverContextReport {
            browser: "chrome".to_string(),
            profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
            outcome: receipt,
        },
        &daemon.registry,
    )
    .await?;
    println!("reply -> {reply:?}");

    // A degraded push (A3: unsupported platforms degrade to the clipboard).
    let degraded = DeliverContextOutcome {
        session_id: "sess-ci-fix".to_string(),
        tab_id: 12,
        kind: DeliverOutcomeKind::ClipboardFallback,
        reason: None,
    };
    dispatch_ipc_message(
        IpcMessage::DeliverContextReport {
            browser: "chrome".to_string(),
            profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
            outcome: degraded,
        },
        &daemon.registry,
    )
    .await?;

    // The operator seam: the bounded ledger's summary and ring.
    let summary = daemon.registry.deliver_context_summary().await;
    println!(
        "ledger -> recorded={} delivered={} degraded={}",
        summary.recorded, summary.delivered, summary.degraded
    );
    for event in daemon.registry.deliver_context_ring().await {
        println!(
            "  tab={} session={} kind={:?}",
            event.tab_id, event.session_id, event.kind
        );
    }
    Ok(())
}
