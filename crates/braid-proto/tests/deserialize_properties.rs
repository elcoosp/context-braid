//! M25 property suite — protocol deserialization
//! (`docs/milestones/M25.md`).
//!
//! Pins the plan line (M25 **T1**, fuzz targets): "… protocol deserialization …"
//! and **T2** totality. Client traffic is untrusted (INV-10: every input is
//! size-bounded and peer-scoped): deserialization of arbitrary text must be
//! total — a typed failure, never a panic — and well-formed v1 messages must
//! survive a JSON round-trip unchanged.

use braid_model::domain::TabContextPayload;
use braid_proto::IpcMessage;
use braid_proto::v2::Envelope;
use proptest::prelude::*;

/// Any valid UTF-8 text up to 256 chars.
fn arbitrary_text() -> impl Strategy<Value = String> {
    match proptest::string::string_regex("(?s).{0,256}") {
        Ok(strategy) => strategy.boxed(),
        Err(_) => Just(String::new()).boxed(),
    }
}

/// A v1 `SyncTabs` message with fully arbitrary string evidence.
fn arbitrary_sync_tabs(browser: String, url: String, title: String, snippet: String) -> IpcMessage {
    IpcMessage::SyncTabs {
        browser,
        profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
        tabs: vec![TabContextPayload {
            browser: "brave".into(),
            window_id: 1,
            tab_id: 2,
            opener_tab_id: None,
            incognito: false,
            url,
            title,
            context_snippet: snippet,
            status: braid_model::domain::AgentStatus::Working,
            is_focused: false,
            window_bounds: None,
            updated_at_ms: 1_760_000_000_000,
            adapter_health: None,
            task: None,
            tty: None,
            branch: None,
            conversation_id: None,
            remote_host: None,
        }],
    }
}

proptest! {
    // M25 T1/T2: deserializing arbitrary text as a v1 message, a v2
    // envelope, or a plain JSON value is total — typed errors only.
    #[test]
    fn deserialization_is_total(text in arbitrary_text()) {
        let _v1: Result<IpcMessage, _> = serde_json::from_str::<IpcMessage>(&text);
        let _v2: Result<Envelope, _> = serde_json::from_str::<Envelope>(&text);
        let _value: Result<serde_json::Value, _> = serde_json::from_str::<serde_json::Value>(&text);
        // Totality is the assertion: reaching this point without a panic is the pass.
    }

    // M25 T2: arbitrary-string evidence survives a v1 JSON round-trip
    // unchanged (the wire is UTF-8 JSON end to end).
    #[test]
    fn v1_messages_round_trip(
        browser in arbitrary_text(),
        url in arbitrary_text(),
        title in arbitrary_text(),
        snippet in arbitrary_text(),
    ) {
        let message = arbitrary_sync_tabs(browser, url, title, snippet);
        let wire = serde_json::to_string(&message)
            .map_err(|_| TestCaseError::Fail("v1 message must serialize".into()))?;
        let back: IpcMessage = serde_json::from_str(&wire)
            .map_err(|_| TestCaseError::Fail("v1 wire must deserialize".into()))?;
        let wire_back = serde_json::to_string(&back)
            .map_err(|_| TestCaseError::Fail("deserialized message must serialize".into()))?;
        prop_assert_eq!(wire, wire_back, "v1 round-trip must be exact");
    }

    // M25 T2: a well-formed v2 envelope with arbitrary-string correlation
    // id and error message round-trips unchanged.
    #[test]
    fn v2_error_envelopes_round_trip(id in arbitrary_text(), message in arbitrary_text()) {
        let wire = serde_json::json!({
            "v": 2,
            "id": id,
            "kind": "error",
            "error": {"code": 1002, "message": message}
        });
        let envelope: Envelope = serde_json::from_value(wire)
            .map_err(|_| TestCaseError::Fail("error envelope must deserialize".into()))?;
        let text = serde_json::to_string(&envelope)
            .map_err(|_| TestCaseError::Fail("error envelope must serialize".into()))?;
        let back: Envelope = serde_json::from_str(&text)
            .map_err(|_| TestCaseError::Fail("serialized envelope must deserialize".into()))?;
        let text_back = serde_json::to_string(&back)
            .map_err(|_| TestCaseError::Fail("deserialized envelope must serialize".into()))?;
        prop_assert_eq!(text, text_back, "v2 envelope round-trip must be exact");
        prop_assert_eq!(envelope.id, id, "correlation ids survive verbatim");
    }
}
