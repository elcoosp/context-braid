//! Codec-level envelope decoding for the v2 wire mode (M7 T1): one inbound
//! line → one typed [`DecodedRequest`], with every envelope violation mapped
//! to its M5 registry code (`docs/protocol/v2.md` §9/§10).

use super::{codes, error_envelope};
use braid_proto::v2::Envelope;
use serde_json::{Value, json};

/// One decoded request: `(protocol version, correlation id, method, params)`.
pub type DecodedRequest = (u16, String, String, Value);

/// Builds the boxed rejection envelope for [`decode_request`] (boxed because
/// `Envelope` exceeds the large-err threshold).
fn decode_error(v: u16, id: &str, code: u16, message: &str) -> Box<Envelope> {
    Box::new(error_envelope(v, id, code, message))
}

/// Decodes one inbound v2 line into a routable request, mapping every
/// envelope violation to its registry code (REQ-003/REQ-005/REQ-010/§9).
/// Returns `Ok(None)` when the line carried nothing routable.
///
/// # Errors
///
/// Returns the coded rejection envelope (`E1002`/`E1004`/`E2004`/`E3002`/
/// `E3005`) for every malformed envelope; the caller answers it and keeps the
/// connection open (M0 H-020, REQ-011).
pub fn decode_request(line: &str) -> Result<Option<DecodedRequest>, Box<Envelope>> {
    let Ok(parsed) = serde_json::from_str::<Value>(line) else {
        return Err(decode_error(
            2,
            "",
            codes::MALFORMED_JSON,
            "malformed JSON request",
        ));
    };
    let Some(obj) = parsed.as_object() else {
        return Err(decode_error(
            2,
            "",
            codes::MALFORMED_JSON,
            "malformed JSON request",
        ));
    };
    // REQ-001: integer protocol version; a v2 server supports major 2.
    let version = match obj.get("v").and_then(Value::as_u64) {
        Some(2) => 2u16,
        Some(too_new) if too_new > 2 => {
            return Err(decode_error(
                2,
                obj.get("id").and_then(Value::as_str).unwrap_or(""),
                codes::VERSION_UNSUPPORTED,
                "protocol version unsupported (server speaks v2)",
            ));
        }
        _ => {
            return Err(decode_error(
                2,
                obj.get("id").and_then(Value::as_str).unwrap_or(""),
                codes::FIELD_MISMATCH,
                "envelope field 'v' must be the integer 2",
            ));
        }
    };
    let id = obj.get("id").and_then(Value::as_str).unwrap_or("");
    if id.is_empty() {
        return Err(decode_error(
            version,
            "",
            codes::FIELD_MISMATCH,
            "envelope field 'id' must be a non-empty correlation id",
        ));
    }
    // REQ-003: only `request` is processable by the daemon; anything else is
    // an unknown/unsupported envelope kind (`E1004`).
    if obj.get("kind").and_then(Value::as_str) != Some("request") {
        return Err(decode_error(
            version,
            id,
            codes::UNKNOWN_KIND,
            "unknown envelope kind (daemon accepts kind \"request\")",
        ));
    }
    // REQ-004/REQ-010: unknown or missing methods are rejected, never acked.
    let method = match obj.get("method").and_then(Value::as_str) {
        Some(m) if !m.is_empty() => m.to_string(),
        _ => {
            return Err(decode_error(
                version,
                id,
                codes::UNKNOWN_METHOD,
                "envelope field 'method' must name a catalogued method",
            ));
        }
    };
    // REQ-005: params default to an empty object when absent.
    let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));
    if !params.is_object() {
        return Err(decode_error(
            version,
            id,
            codes::FIELD_MISMATCH,
            "envelope field 'params' must be an object",
        ));
    }
    Ok(Some((version, id.to_string(), method, params)))
}
