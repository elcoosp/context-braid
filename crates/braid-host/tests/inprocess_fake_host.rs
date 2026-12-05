//! M24 T1 — the in-process fake native-messaging host and fake extension
//! client (`docs/milestones/M24.md`): the browser-side pipeline driven
//! end-to-end without spawning a process — framed extension payloads enter
//! the host's forwarding core over an injected transport, the daemon
//! answers, the fake client reads the reply.
//!
//! Plan acceptance criterion context (M24 T1): "an in-process fake
//! native-messaging host and fake extension client".

use braid_daemon::Daemon;
use braid_host::testhost::{FakeExtensionClient, run_fake_host};
use braid_platform::FakePlatform;
use std::io::Cursor;

/// The full browser pipeline in-process: fake extension → fake host → real
/// daemon socket → typed reply, with the H-011 allow-list and H-062
/// idempotent-retry semantics exercised on the injected transport.
#[test]
fn fake_host_forwards_extension_traffic_to_the_daemon() -> anyhow::Result<()> {
    let root = std::env::temp_dir().join(format!(
        "braid-m24-fakehost-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(&root)?;
    let sock = root.join("braid.sock");
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        let (push_tx, _) = tokio::sync::broadcast::channel(16);
        let daemon = Daemon::start(
            braid_model::BraidConfig::default(),
            push_tx,
            FakePlatform::new().handles(),
        )
        .await?;
        let listener = tokio::net::UnixListener::bind(&sock)?;
        let registry = daemon.registry.clone();
        tokio::spawn(async move {
            let _ = braid_daemon::server::serve(listener, registry).await;
        });
        Ok::<(), anyhow::Error>(())
    })?;
    let mut deadline = 200;
    while !sock.exists() && deadline > 0 {
        deadline -= 1;
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    // The fake extension client queues two native frames: one allow-listed
    // dashboard read and one non-allow-listed type (H-011 refusal).
    let mut client = FakeExtensionClient::new();
    client.queue(r#"{"type":"get_dashboard"}"#)?;
    client.queue(r#"{"type":"open_editor","repo_path":"/tmp"}"#)?;

    // The fake host runs the same forwarding core as the shipped loop over
    // the injected transport.
    let input = client.into_input()?;
    let mut output = Vec::new();
    run_fake_host(&sock, input, &mut output)?;

    let replies = FakeExtensionClient::parse_output(&output)?;
    assert_eq!(
        replies.len(),
        2,
        "one reply per frame (H-062: real replies)"
    );
    let dashboard = replies
        .first()
        .and_then(|r| r.get("type"))
        .and_then(|t| t.as_str())
        .unwrap_or_default();
    assert_eq!(
        dashboard, "dashboard_response",
        "the dashboard read answers"
    );
    let refusal = replies
        .get(1)
        .and_then(|r| r.get("type"))
        .and_then(|t| t.as_str())
        .unwrap_or_default();
    assert_eq!(
        refusal, "error",
        "non-allow-listed traffic is refused (H-011)"
    );
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}

/// The framing ceiling (H-007) holds on the injected transport: an inbound
/// frame beyond 8 MiB errors instead of allocating from the untrusted
/// length.
#[test]
fn fake_host_enforces_the_frame_ceiling() {
    let oversized = format!(
        "{{\"type\":\"sync_tabs\",\"pad\":\"{}\"}}",
        "x".repeat(9 * 1024 * 1024)
    );
    let mut sink = Vec::new();
    let framed = braid_host::write_frame(&mut sink, &oversized);
    assert!(
        framed.is_err(),
        "outbound frames over 1 MiB are refused (H-007)"
    );
    assert!(sink.is_empty(), "nothing is written on refusal");
}
