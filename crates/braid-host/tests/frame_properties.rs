//! M25 property suite — native-messaging frame reader
//! (`docs/milestones/M25.md`).
//!
//! Pins the plan line (M25 **T1**, fuzz targets): "Fuzz targets: native-messaging
//! frame reader, …" and **T2** totality. H-007: the 32-bit length prefix comes
//! from the browser process — untrusted — so the reader must never allocate
//! from it, never panic, and round-trip exactly the frames it accepts.

use braid_host::{
    MAX_INBOUND_FRAME_BYTES, MAX_OUTBOUND_FRAME_BYTES, forward_allowed, identity_from_args,
    read_frame, stamp_subscribe_identity, write_frame,
};
use proptest::prelude::*;
use std::io::Cursor;

/// Any valid UTF-8 payload up to 2 KiB.
fn arbitrary_payload() -> impl Strategy<Value = String> {
    match proptest::string::string_regex("(?s).{0,2048}") {
        Ok(strategy) => strategy.boxed(),
        Err(_) => Just(String::new()).boxed(),
    }
}

/// Any raw byte string up to 2 KiB (invalid UTF-8 included).
fn arbitrary_bytes() -> impl Strategy<Value = Vec<u8>> {
    proptest::collection::vec(proptest::num::u8::ANY, 0..2048)
}

proptest! {
    // M25 T2: accepted frames round-trip byte-exactly through the writer.
    #[test]
    fn frames_round_trip_exactly(payload in arbitrary_payload()) {
        let mut wire = Vec::new();
        prop_assert!(write_frame(&mut wire, &payload).is_ok(), "2 KiB payloads are far below the 1 MiB ceiling");
        let mut cursor = Cursor::new(wire);
        let back = read_frame(&mut cursor);
        let text = back.ok().flatten();
        prop_assert_eq!(text.as_deref(), Some(payload.as_str()));
    }

    // M25 T1 (frame reader fuzzing): arbitrary byte streams never panic and
    // any `Some` answer is exactly the declared payload — never a peek past
    // the frame boundary. Streams that error (truncated, invalid UTF-8,
    // over-cap) simply end the case early.
    #[test]
    fn frame_reader_is_total_and_exact(raw in arbitrary_bytes()) {
        let Ok(frame) = read_frame(&mut Cursor::new(raw.clone())) else {
            return Ok(());
        };
        if let Some(text) = frame {
            let expected_len = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
            prop_assert!(expected_len <= MAX_INBOUND_FRAME_BYTES, "over-cap frames are refused");
            prop_assert_eq!(text.len(), expected_len, "the answer is the declared payload");
            prop_assert!(std::str::from_utf8(&raw[4..4 + expected_len]).is_ok());
        }
    }

    // M25 T2: the allow-list gate is total and never opens the gate for a
    // type outside it, whatever the payload.
    #[test]
    fn allow_list_gate_is_total(raw in arbitrary_payload()) {
        let allowed = forward_allowed(&raw);
        if allowed {
            let parsed: serde_json::Value = serde_json::from_str(&raw)
                .map_err(|_| TestCaseError::Fail("allow-listed payload must be JSON".into()))?;
            let kind = parsed.get("type").and_then(|t| t.as_str()).unwrap_or_default();
            let passed = format!("{kind:?}");
            prop_assert!(
                matches!(kind, "sync_tabs" | "notify_tab_focused" | "subscribe_host" | "get_dashboard"),
                "{}", format!("only allow-listed types pass: {passed}")
            );
        }
    }

    // M25 T2: identity stamping is total and only touches `subscribe_host`;
    // the stamped payload keeps its other fields.
    #[test]
    fn identity_stamp_is_total_and_scoped(
        raw in arbitrary_payload(),
        browser in arbitrary_payload(),
        profile in arbitrary_payload(),
    ) {
        // M46 T2: the stamp covers both identity dimensions; the profile
        // lands verbatim so the daemon can scope pushed commands (A1).
        let stamped_profile = if profile.trim().is_empty() {
            braid_proto::DEFAULT_PROFILE_ID
        } else {
            profile.as_str()
        };
        if let Some(stamped) = stamp_subscribe_identity(&raw, &browser, stamped_profile) {
            let parsed: serde_json::Value = serde_json::from_str(&stamped)
                .map_err(|_| TestCaseError::Fail("stamped payload must be JSON".into()))?;
            prop_assert_eq!(parsed.get("type").and_then(|t| t.as_str()), Some("subscribe_host"));
            prop_assert_eq!(parsed.get("browser").and_then(|b| b.as_str()), Some(browser.as_str()));
            prop_assert_eq!(
                parsed.get("profile_id").and_then(|p| p.as_str()),
                Some(stamped_profile)
            );
        }
    }

    // M25 T2: identity resolution defaults to `chromium` and lowercases the
    // declared `--browser=` id.
    #[test]
    fn identity_resolution_is_total(args in proptest::collection::vec(arbitrary_payload(), 0..8)) {
        let identity = identity_from_args(&args);
        prop_assert!(!identity.is_empty(), "an identity is always declared");
        let lower = identity.to_lowercase();
        prop_assert_eq!(identity.clone(), lower, "identities are lowercase");
        let declared = args.iter().find_map(|a| a.strip_prefix("--browser="));
        match declared {
            Some(b) if !b.trim().is_empty() => prop_assert_eq!(identity, b.trim().to_lowercase()),
            _ => prop_assert_eq!(identity, "chromium"),
        }
    }

    // H-007: every length above the inbound cap is refused without reading
    // the payload.
    #[test]
    fn over_cap_lengths_are_refused(extra in 1u32..1024) {
        let len = u32::try_from(MAX_INBOUND_FRAME_BYTES)
            .map_err(|_| TestCaseError::Fail("cap fits u32".into()))?
            .saturating_add(extra);
        let mut raw = len.to_le_bytes().to_vec();
        raw.extend(std::iter::repeat_n(b'x', 64));
        let mut cursor = Cursor::new(raw);
        prop_assert!(read_frame(&mut cursor).is_err(), "over-cap frames must be refused");
    }
}

/// The outbound ceiling stays enforced under the property suite too (H-007).
#[test]
fn outbound_ceiling_is_enforced() {
    let over = MAX_OUTBOUND_FRAME_BYTES + 1;
    let big = "x".repeat(over);
    let mut sink = Vec::new();
    assert!(
        write_frame(&mut sink, &big).is_err(),
        "over-ceiling payloads are refused"
    );
    assert!(sink.is_empty(), "nothing is written on refusal");
}
