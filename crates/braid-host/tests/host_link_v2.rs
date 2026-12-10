//! M51 — Extension-to-host protocol v2 adoption, hello and envelope half
//! (`docs/milestones/M51.md`): the host performs the v2 `session.open`
//! hello, wraps allow-listed browser frames into request envelopes and
//! stamps real acks with the caller's message id.
//!
//! Milestone acceptance criterion pinned here (quote for plan-fidelity):
//! - **M51 A2** — "A message > limits is rejected locally with a clear
//!   error instead of killing the port."

mod common;

use braid_host::host_link::{
    FrameRead, HostLink, HostLinkConfig, LinkError, MAX_INBOUND_FRAME_BYTES,
    MAX_OUTBOUND_FRAME_BYTES, hello_envelope, parse_hello_reply, read_frame_lenient, unwrap_reply,
    wrap_request,
};
use braid_proto::v2::CompatibilityStatus;
use common::host_daemon::{FakeDaemon, reply_value, sink, sync_tabs_payload};
use serde_json::Value;
use std::io::Cursor;

// ---------------------------------------------------------------------------
// M51 T1: the host performs the v2 hello before any forwarding.
// ---------------------------------------------------------------------------

#[test]
fn hello_negotiates_session_open_and_reads_the_verdict() {
    let daemon = FakeDaemon::spawn("hello");
    let mut link = HostLink::new(HostLinkConfig::fast());
    let outcome = link.connect(daemon.path_str()).expect("hello succeeds");
    assert_eq!(outcome.daemon_version, "test-daemon");
    let verdict = outcome
        .compatibility
        .expect("a declared identity gets a verdict");
    assert_eq!(verdict.status, CompatibilityStatus::Ok);
    assert_eq!(
        daemon.methods().first().map(String::as_str),
        Some("session.open"),
        "the first v2 line is the hello"
    );
}

#[test]
fn hello_parses_upgrade_daemon_verdicts() {
    let daemon = FakeDaemon::spawn_with_verdict("hello-upgrade", "upgrade_daemon");
    let mut link = HostLink::new(HostLinkConfig::fast());
    let outcome = link.connect(daemon.path_str()).expect("hello succeeds");
    let verdict = outcome
        .compatibility
        .expect("verdict rides the capabilities");
    assert_eq!(verdict.status, CompatibilityStatus::UpgradeDaemon);
}

#[test]
fn a_dead_daemon_fails_the_hello_honestly() {
    let daemon = FakeDaemon::spawn("hello-dead");
    let path = daemon.kill();
    let mut link = HostLink::new(HostLinkConfig::fast());
    match link.connect(common::host_daemon::path_str(&path)) {
        Err(LinkError::Io(detail)) => {
            // Any transport-level hello failure is honest: the socket is
            // gone (E1005), the hello write hits the closed pipe or the
            // read is reset. A dead daemon must never look like a protocol
            // refusal (that would be the DaemonRefused arm).
            assert!(
                detail.contains("E1005")
                    || detail.contains("write failed")
                    || detail.contains("read failed")
                    || detail.contains("closed the connection"),
                "{detail}"
            );
        }
        other => panic!("expected a transport failure, got {other:?}"),
    }
}

#[test]
fn hello_envelope_declares_host_identity() {
    let line = hello_envelope("0.2.0-test");
    let value: serde_json::Value =
        serde_json::from_str(&line).expect("the hello envelope is valid JSON");
    assert_eq!(value.get("v").and_then(Value::as_u64), Some(2));
    assert_eq!(value.get("kind").and_then(Value::as_str), Some("request"));
    assert_eq!(
        value.get("method").and_then(Value::as_str),
        Some("session.open")
    );
    let params = value
        .get("params")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    assert_eq!(
        params.get("component").and_then(|c| c.as_str()),
        Some("host"),
        "M23 T1: the host declares the `host` component"
    );
    assert_eq!(
        params.get("role").and_then(|r| r.as_str()),
        Some("extension")
    );
    let accept = params
        .get("accept")
        .and_then(|a| a.as_array())
        .cloned()
        .unwrap_or_default();
    assert!(
        accept.iter().any(|a| a.as_str() == Some("v2")),
        "the handshake accepts protocol v2"
    );
}

#[test]
fn parse_hello_reply_maps_error_envelopes_to_daemon_refused() {
    let refusal = serde_json::json!({
        "v": 2, "id": "host-hello", "kind": "error",
        "error": {"code": 2004u16, "message": "client requires protocol v3"}
    })
    .to_string();
    match parse_hello_reply(&refusal) {
        Err(LinkError::DaemonRefused { code, .. }) => assert_eq!(code, 2004),
        other => panic!("expected DaemonRefused, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// M51 T2: allow-listed frames wrap into v2 requests; replies are real acks
// stamped with the caller's message id.
// ---------------------------------------------------------------------------

#[test]
fn sync_tabs_wraps_to_tab_sync_and_the_ack_stamps_the_message_id() {
    let daemon = FakeDaemon::spawn("wrap");
    let mut link = HostLink::new(HostLinkConfig::fast());
    link.connect(daemon.path_str()).expect("hello succeeds");
    let mut out = sink();
    let outcome = link
        .handle_frame(
            daemon.path_str(),
            &sync_tabs_payload("m7", "alpha"),
            &mut out,
        )
        .expect("the port survives");
    let reply = reply_value(&outcome);
    assert_eq!(reply.get("type").and_then(|t| t.as_str()), Some("ack"));
    assert_eq!(reply.get("id").and_then(|i| i.as_str()), Some("m7"));
    assert_eq!(daemon.methods(), vec!["session.open", "tab.sync"]);
}

#[test]
fn dashboard_get_maps_to_a_dashboard_response_with_id() {
    let daemon = FakeDaemon::spawn("dashboard");
    let mut link = HostLink::new(HostLinkConfig::fast());
    link.connect(daemon.path_str()).expect("hello succeeds");
    let mut out = sink();
    let payload = serde_json::json!({"type": "get_dashboard", "id": "d1"}).to_string();
    let outcome = link
        .handle_frame(daemon.path_str(), &payload, &mut out)
        .expect("the port survives");
    let reply = reply_value(&outcome);
    assert_eq!(
        reply.get("type").and_then(|t| t.as_str()),
        Some("dashboard_response")
    );
    assert_eq!(reply.get("id").and_then(|i| i.as_str()), Some("d1"));
    assert!(
        reply.get("projects").is_some(),
        "the legacy dashboard shape is preserved"
    );
}

#[test]
fn subscribe_host_on_the_main_connection_is_answered_locally() {
    let daemon = FakeDaemon::spawn("subscribe");
    let mut link = HostLink::new(HostLinkConfig::fast());
    link.connect(daemon.path_str()).expect("hello succeeds");
    let mut out = sink();
    let payload = serde_json::json!({"type": "subscribe_host", "browser": "chromium", "id": "s1"})
        .to_string();
    let outcome = link
        .handle_frame(daemon.path_str(), &payload, &mut out)
        .expect("the port survives");
    let reply = reply_value(&outcome);
    assert_eq!(reply.get("type").and_then(|t| t.as_str()), Some("ack"));
    assert_eq!(reply.get("id").and_then(|i| i.as_str()), Some("s1"));
    assert_eq!(
        daemon.methods(),
        vec!["session.open"],
        "no daemon round-trip: the push connection is the subscription channel"
    );
}

#[test]
fn wrap_request_rejects_subscribe_host_and_oversized_payloads() {
    let subscribe =
        serde_json::json!({"type": "subscribe_host", "browser": "chromium"}).to_string();
    match wrap_request("h1", &subscribe) {
        Err(LinkError::UnsupportedType { kind }) => assert_eq!(kind, "subscribe_host"),
        other => panic!("expected UnsupportedType, got {other:?}"),
    }
    let huge = format!(
        r#"{{"type":"sync_tabs","browser":"chromium","tabs":[{{"context_snippet":"{}"}}]}}"#,
        "x".repeat(2 * 1024 * 1024)
    );
    match wrap_request("h1", &huge) {
        Err(LinkError::TooLarge { limit, .. }) => assert_eq!(limit, MAX_OUTBOUND_FRAME_BYTES),
        other => panic!("expected TooLarge, got {other:?}"),
    }
}

#[test]
fn unwrap_reply_stamps_the_request_id_on_replies() {
    let response = serde_json::json!({
        "v": 2, "id": "h1", "kind": "response", "result": {"accepted": 1u32}
    })
    .to_string();
    let v1 = unwrap_reply("m7", &response).expect("responses unwrap");
    let value: serde_json::Value = serde_json::from_str(&v1).expect("valid v1 reply");
    assert_eq!(value.get("type").and_then(|t| t.as_str()), Some("ack"));
    assert_eq!(value.get("id").and_then(|i| i.as_str()), Some("m7"));
}

// ---------------------------------------------------------------------------
// M51 A2: "A message > limits is rejected locally with a clear error instead
// of killing the port."
// ---------------------------------------------------------------------------

#[test]
fn a2_oversized_inbound_frame_is_discarded_and_the_stream_stays_synced() {
    let oversized = MAX_INBOUND_FRAME_BYTES + 1;
    let good = serde_json::json!({"type": "get_dashboard"}).to_string();
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&u32::try_from(oversized).unwrap_or(u32::MAX).to_le_bytes());
    bytes.extend(vec![b'x'; oversized]);
    bytes.extend_from_slice(&u32::try_from(good.len()).unwrap_or(u32::MAX).to_le_bytes());
    bytes.extend_from_slice(good.as_bytes());
    let mut cursor = Cursor::new(bytes);
    match read_frame_lenient(&mut cursor).expect("reading never fails on oversize") {
        FrameRead::TooLarge { bytes: reported } => assert_eq!(reported, oversized),
        other => panic!("expected TooLarge, got {other:?}"),
    }
    match read_frame_lenient(&mut cursor).expect("the stream stays usable") {
        FrameRead::Frame(payload) => assert_eq!(payload, good),
        other => panic!("expected the next frame, got {other:?}"),
    }
}

#[test]
fn a2_oversized_outbound_message_is_rejected_and_the_port_survives() {
    let daemon = FakeDaemon::spawn("outbound");
    let mut link = HostLink::new(HostLinkConfig::fast());
    link.connect(daemon.path_str()).expect("hello succeeds");
    let huge = format!(
        r#"{{"type":"sync_tabs","browser":"chromium","id":"big","tabs":[{{"context_snippet":"{}"}}]}}"#,
        "x".repeat(2 * 1024 * 1024)
    );
    let mut out = sink();
    let outcome = link
        .handle_frame(daemon.path_str(), &huge, &mut out)
        .expect("the host loop keeps running");
    let reply = reply_value(&outcome);
    assert_eq!(reply.get("type").and_then(|t| t.as_str()), Some("error"));
    let message = reply
        .get("message")
        .and_then(|m| m.as_str())
        .unwrap_or_default()
        .to_string();
    assert!(
        message.contains("outbound limit") && message.contains("1048576"),
        "the error names the limit: {message}"
    );
    // The same port still serves a well-formed message afterwards.
    let payload = sync_tabs_payload("m9", "after-oversize");
    let outcome = link
        .handle_frame(daemon.path_str(), &payload, &mut out)
        .expect("the port survives the oversized neighbour");
    let reply = reply_value(&outcome);
    assert_eq!(reply.get("type").and_then(|t| t.as_str()), Some("ack"));
}

#[test]
fn a_disallowed_type_gets_the_h011_refusal() {
    let daemon = FakeDaemon::spawn("refusal");
    let mut link = HostLink::new(HostLinkConfig::fast());
    link.connect(daemon.path_str()).expect("hello succeeds");
    let payload = serde_json::json!({"type": "jump_next_alert"}).to_string();
    let mut out = sink();
    let outcome = link
        .handle_frame(daemon.path_str(), &payload, &mut out)
        .expect("the port survives");
    let reply = reply_value(&outcome);
    assert!(
        reply.to_string().contains("not allowed"),
        "H-011 refusal: {reply}"
    );
}
