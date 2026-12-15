//! M51 envelope seam (`docs/milestones/M51.md` T1/T2): the hello handshake,
//! the v1→v2 request wrap and the reply unwrap with stamped message ids.
//! The mappings mirror the daemon's v1 shim tables (`shim.rs`) so both
//! sides agree on the catalogue without a shared wire type.

use crate::MAX_OUTBOUND_FRAME_BYTES;
use braid_proto::v2::{
    ClientRole, CompatibilityVerdict, Envelope, EnvelopeKind, SessionCapabilities,
    SessionOpenParams,
};
use serde_json::{Value, json};

/// The v1 message type that is an idempotent snapshot upload (REQ-023):
/// the only traffic queued for redelivery across a daemon outage.
pub const IDEMPOTENT_TYPE: &str = "sync_tabs";

/// Link-level failures (M51 A2: all of these answer the browser locally).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkError {
    /// The wrapped request exceeds the browser's 1 MiB outbound ceiling.
    TooLarge {
        /// Serialized envelope size.
        bytes: usize,
        /// The ceiling it exceeded.
        limit: usize,
    },
    /// The v1 type has no v2 catalogue method (e.g. `subscribe_host`, which
    /// the host serves itself on the push connection).
    UnsupportedType {
        /// The offending v1 `type`.
        kind: String,
    },
    /// The hello was answered with an error envelope.
    DaemonRefused {
        /// Registry code (`E1xxx`…`E5xxx`).
        code: u16,
        /// Stable English technical message.
        message: String,
    },
    /// The reply is not a decodable v2 envelope.
    MalformedReply {
        /// What failed to decode.
        detail: String,
    },
    /// Transport I/O failure (connect, write or ack-timeout).
    Io(String),
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge { bytes, limit } => {
                write!(f, "E1003: {bytes} bytes exceed the {limit} byte limit")
            }
            Self::UnsupportedType { kind } => {
                write!(f, "E3002: '{kind}' has no v2 catalogue method")
            }
            Self::DaemonRefused { code, message } => {
                write!(f, "E{code}: the daemon refused the handshake: {message}")
            }
            Self::MalformedReply { detail } => {
                write!(f, "E1002: undecodable daemon reply: {detail}")
            }
            Self::Io(detail) => write!(f, "E1005: transport failure: {detail}"),
        }
    }
}

impl std::error::Error for LinkError {}

/// The `session.open` result the host negotiated (M51 T1 + M23 T1).
#[derive(Debug, Clone)]
pub struct HelloOutcome {
    /// Daemon crate version serving the session.
    pub daemon_version: String,
    /// Negotiated heartbeat interval in ms.
    pub heartbeat_ms: u64,
    /// Server frame ceiling.
    pub max_frame: u32,
    /// The M23 compatibility verdict; `None` for identity-free handshakes.
    pub compatibility: Option<CompatibilityVerdict>,
}

/// Builds the v2 `session.open` hello line (M51 T1): the host declares the
/// M23 identity (`component: "host"`, protocol range `v1..v2`) and accepts
/// the v2 envelope plus the v1 shim.
#[must_use]
pub fn hello_envelope(client_version: &str) -> String {
    let params = SessionOpenParams {
        role: ClientRole::Extension,
        client_version: Some(client_version.to_string()),
        accept: vec!["v2".to_string(), "v1-shim".to_string()],
        component: Some("host".to_string()),
        protocol_min: Some("v1".to_string()),
        protocol_max: Some("v2".to_string()),
    };
    let envelope = Envelope {
        v: 2,
        id: "host-hello".to_string(),
        kind: EnvelopeKind::Request,
        method: Some("session.open".to_string()),
        event: None,
        params: serde_json::to_value(&params).ok(),
        result: None,
        error: None,
        data: None,
        ts: None,
    };
    serde_json::to_string(&envelope).unwrap_or_else(|_| {
        json!({"v": 2, "id": "host-hello", "kind": "request", "method": "session.open"}).to_string()
    })
}

/// Parses the hello reply into negotiated capabilities (M51 T1, M23 T1).
///
/// # Errors
///
/// Returns [`LinkError::DaemonRefused`] for error envelopes and
/// [`LinkError::MalformedReply`] when the reply is not a decodable v2
/// response with `SessionCapabilities` result.
pub fn parse_hello_reply(line: &str) -> Result<HelloOutcome, LinkError> {
    let value: Value = serde_json::from_str(line).map_err(|e| LinkError::MalformedReply {
        detail: format!("hello reply is not JSON: {e}"),
    })?;
    if value.get("kind").and_then(Value::as_str) == Some("error") {
        let error = value.get("error").cloned().unwrap_or(Value::Null);
        return Err(LinkError::DaemonRefused {
            code: error
                .get("code")
                .and_then(Value::as_u64)
                .and_then(|c| u16::try_from(c).ok())
                .unwrap_or(2000),
            message: error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("the daemon refused the handshake")
                .to_string(),
        });
    }
    let capabilities: SessionCapabilities = serde_json::from_value(
        value.get("result").cloned().unwrap_or(Value::Null),
    )
    .map_err(|e| LinkError::MalformedReply {
        detail: format!("hello result is not SessionCapabilities: {e}"),
    })?;
    Ok(HelloOutcome {
        daemon_version: capabilities.daemon_version,
        heartbeat_ms: capabilities.heartbeat_ms,
        max_frame: capabilities.max_frame,
        compatibility: capabilities.compatibility,
    })
}

/// Maps one allow-listed v1 payload into a v2 request envelope (M51 T1/T2).
/// The browser's message id and idempotency key ride through into the
/// envelope / params untouched.
///
/// # Errors
///
/// Returns [`LinkError::UnsupportedType`] for types without a v2 catalogue
/// method and [`LinkError::TooLarge`] when the envelope exceeds the browser
/// outbound ceiling.
pub fn wrap_request(msg_id: &str, v1_payload: &str) -> Result<String, LinkError> {
    let value: Value = serde_json::from_str(v1_payload).map_err(|e| LinkError::MalformedReply {
        detail: format!("browser payload is not JSON: {e}"),
    })?;
    let kind = value
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let (method, params) = match kind.as_str() {
        "sync_tabs" => ("tab.sync", Some(value)),
        "get_dashboard" => ("dashboard.get", Some(json!({}))),
        "notify_tab_focused" => ("tab.notify_focused", Some(value)),
        // M52 T1: the popup's repo pin and the auto-download policy toggle
        // map onto the v2 catalogue; only the known fields cross.
        "repo_add" => (
            "repo.add",
            Some(json!({"path": value.get("path").cloned().unwrap_or(Value::Null)})),
        ),
        "update_config" => (
            "config.set",
            Some(json!({
                "auto_download_zip": value.get("auto_download_zip").cloned().unwrap_or(Value::Null)
            })),
        ),
        // M48 T3 (`docs/milestones/M48.md`): the daemon-assisted artifact
        // fetch — the platform/conversation/artifact fields ride through
        // untouched and the daemon re-validates everything peer-side.
        "zip_fetch" => ("artifact.zip_fetch", Some(value)),
        _ => {
            return Err(LinkError::UnsupportedType { kind });
        }
    };
    let mut params = params.unwrap_or(Value::Null);
    if let Some(object) = params.as_object_mut() {
        object.remove("type");
        object.remove("id");
    }
    let envelope = json!({
        "v": 2,
        "id": msg_id,
        "kind": "request",
        "method": method,
        "params": params,
    });
    let line = serde_json::to_string(&envelope).map_err(|e| LinkError::MalformedReply {
        detail: format!("envelope serialization failed: {e}"),
    })?;
    // M51 A2: the envelope is size-checked locally — an oversized request is
    // rejected before it ever reaches the pipe.
    if line.len() > MAX_OUTBOUND_FRAME_BYTES {
        return Err(LinkError::TooLarge {
            bytes: line.len(),
            limit: MAX_OUTBOUND_FRAME_BYTES,
        });
    }
    Ok(line)
}

/// Whether the payload is the idempotent snapshot upload (REQ-023): the
/// only type redelivered across a daemon outage (M51 A1).
#[must_use]
pub fn is_idempotent(v1_payload: &str) -> bool {
    frame_type(v1_payload).is_some_and(|t| t == IDEMPOTENT_TYPE)
}

/// Unwraps one v2 reply envelope into the legacy v1 reply shape, stamped
/// with the request's message id (M51 T2). Event envelopes return `None` —
/// commands ride the push subscription only (INV-14).
#[must_use]
pub fn unwrap_reply(request_id: &str, reply_line: &str) -> Option<String> {
    let value: Value = serde_json::from_str(reply_line).ok()?;
    match value.get("kind").and_then(Value::as_str)? {
        // Events ride no reply: they fall through to the catch-all `None`
        // below (the doc contract of this function).
        "error" => {
            let error = value.get("error").cloned().unwrap_or(Value::Null);
            Some(
                json!({
                    "type": "error",
                    "id": request_id,
                    "code": error
                        .get("code")
                        .and_then(Value::as_u64)
                        .and_then(|c| u16::try_from(c).ok())
                        .unwrap_or(1000),
                    "message": error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("the daemon reported an error"),
                })
                .to_string(),
            )
        }
        "response" => {
            let result = value.get("result").cloned().unwrap_or(Value::Null);
            let mut reply = if result.get("projects").is_some() {
                json!({"type": "dashboard_response", "projects": result.get("projects")})
            } else if result.get("accepted").is_some_and(Value::is_boolean) {
                // M48 T3: the `artifact.zip_fetch` receipt rides the ack so
                // the pending `AckLink` entry resolves with the honest
                // outcome (accepted/declined + the landed receipt fields).
                let mut receipt = json!({"type": "ack", "accepted": result.get("accepted")});
                for field in ["declined", "receipt"] {
                    if let Some(field_value) = result.get(field)
                        && !field_value.is_null()
                    {
                        receipt[field] = field_value.clone();
                    }
                }
                receipt
            } else {
                json!({"type": "ack"})
            };
            if let Some(object) = reply.as_object_mut() {
                object.insert("id".to_string(), json!(request_id));
            }
            Some(reply.to_string())
        }
        _ => None,
    }
}

/// The explicit outage reply: an honest error, never a fabricated ack
/// (extends H-062 to the v2 path, M51 T2/A1).
#[must_use]
pub fn unreachable_reply(id: &str, queued: bool) -> String {
    let detail = if queued {
        "daemon unreachable: the idempotent snapshot is queued for redelivery"
    } else {
        "daemon unreachable: request not delivered"
    };
    json!({
        "type": "error",
        "id": id,
        "code": 1000,
        "message": detail,
    })
    .to_string()
}

/// Whether the line is a v2 event envelope (heartbeat, `tab.focus`, …):
/// those are skipped on the main connection — commands ride the push
/// subscription only (INV-14).
#[must_use]
pub fn is_event_line(line: &str) -> bool {
    serde_json::from_str::<Value>(line)
        .is_ok_and(|v| v.get("kind").and_then(Value::as_str) == Some("event"))
}

/// The v1 `type` tag of a payload, when present.
#[must_use]
pub fn frame_type(payload: &str) -> Option<String> {
    serde_json::from_str::<Value>(payload)
        .ok()
        .and_then(|v| v.get("type").and_then(Value::as_str).map(str::to_string))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_envelope_declares_host_identity() {
        let line = hello_envelope("0.2.0-test");
        let value: Value = serde_json::from_str(&line).expect("valid JSON");
        assert_eq!(value.get("v").and_then(Value::as_u64), Some(2));
        assert_eq!(value.get("kind").and_then(Value::as_str), Some("request"));
        assert_eq!(
            value.get("method").and_then(Value::as_str),
            Some("session.open")
        );
        let params = value.get("params").cloned().unwrap_or(Value::Null);
        assert_eq!(
            params.get("component").and_then(Value::as_str),
            Some("host"),
            "M23 T1: the host declares the `host` component"
        );
        let accept = params
            .get("accept")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert!(accept.iter().any(|a| a.as_str() == Some("v2")));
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

    #[test]
    fn wrap_request_passes_the_idempotency_key_through() {
        let payload = r#"{"type":"sync_tabs","browser":"chromium","id":"m1","idempotency_key":"chromium/alpha","tabs":[]}"#;
        let wrapped = wrap_request("h1", payload).expect("allow-listed frames wrap");
        let value: Value = serde_json::from_str(&wrapped).expect("the envelope is valid JSON");
        assert_eq!(
            value.get("method").and_then(Value::as_str),
            Some("tab.sync")
        );
        let params = value.get("params").cloned().unwrap_or(Value::Null);
        assert_eq!(
            params.get("idempotency_key").and_then(Value::as_str),
            Some("chromium/alpha"),
            "M51 T2: the batch key rides into tab.sync"
        );
        assert!(params.get("type").is_none(), "the v1 tag is stripped");
    }

    #[test]
    fn wrap_request_maps_the_popup_actions_to_the_catalogue() {
        let pin = r#"{"type":"repo_add","path":"/code/parser"}"#;
        let wrapped = wrap_request("h9", pin).expect("the pin wraps");
        let value: Value = serde_json::from_str(&wrapped).expect("valid envelope");
        assert_eq!(
            value.get("method").and_then(Value::as_str),
            Some("repo.add")
        );
        let params = value.get("params").cloned().unwrap_or(Value::Null);
        assert_eq!(
            params.get("path").and_then(Value::as_str),
            Some("/code/parser")
        );

        let toggle = r#"{"type":"update_config","auto_download_zip":false}"#;
        let wrapped = wrap_request("h10", toggle).expect("the toggle wraps");
        let value: Value = serde_json::from_str(&wrapped).expect("valid envelope");
        assert_eq!(
            value.get("method").and_then(Value::as_str),
            Some("config.set")
        );
        let params = value.get("params").cloned().unwrap_or(Value::Null);
        assert_eq!(
            params.get("auto_download_zip").and_then(Value::as_bool),
            Some(false)
        );
    }

    #[test]
    fn unwrap_reply_skips_events_and_stamps_the_request_id() {
        let heartbeat = serde_json::json!({
            "v": 2, "id": "e0", "kind": "event", "event": "session.heartbeat",
            "data": {"uptime_ms": 1u64}
        })
        .to_string();
        assert!(
            unwrap_reply("m1", &heartbeat).is_none(),
            "events are skipped — commands ride the push subscription only"
        );
        let response = serde_json::json!({
            "v": 2, "id": "h1", "kind": "response", "result": {"accepted": 1u32}
        })
        .to_string();
        let v1 = unwrap_reply("m7", &response).expect("responses unwrap");
        let value: Value = serde_json::from_str(&v1).expect("valid v1 reply");
        assert_eq!(value.get("type").and_then(Value::as_str), Some("ack"));
        assert_eq!(value.get("id").and_then(Value::as_str), Some("m7"));
        assert!(is_idempotent(r#"{"type":"sync_tabs","tabs":[]}"#));
        assert!(!is_idempotent(r#"{"type":"get_dashboard"}"#));
    }
    /// M48 T3 (`docs/milestones/M48.md`): the extension's `zip_fetch` wraps
    /// into the `artifact.zip_fetch` catalogue method with the fields riding
    /// through; the daemon's receipt result unwraps into an ack that carries
    /// the honest outcome for the pending `AckLink` entry.
    #[test]
    fn zip_fetch_maps_the_v2_catalogue_round_trip() {
        let wrapped = wrap_request(
            "cb-1-abc",
            r#"{"type":"zip_fetch","url":"https://chat.z.ai/api/v1/files/report.zip","platform_id":"zai","conversation_id":"c7f3b2a9d8e4","artifact_id":"https://chat.z.ai/api/v1/files/report.zip","browser":"safari","profile_id":"default"}"#,
        )
        .expect("the M48 type maps");
        let envelope: Value = serde_json::from_str(&wrapped).expect("valid envelope");
        assert_eq!(
            envelope.get("method").and_then(Value::as_str),
            Some("artifact.zip_fetch")
        );
        let params = envelope.get("params").cloned().unwrap_or(Value::Null);
        assert_eq!(
            params.get("platform_id").and_then(Value::as_str),
            Some("zai"),
            "the allow-list key rides through untouched"
        );
        assert!(params.get("id").is_none(), "the id stays on the envelope");

        let reply = json!({
            "v": 2u32, "id": "daemon-1", "kind": "response",
            "result": {"accepted": true, "receipt": {"path": "/Downloads/zai--1--abc.zip", "sha256": "aa", "bytes": 8u32, "already_present": false}}
        })
        .to_string();
        let unwrapped = unwrap_reply("cb-1-abc", &reply).expect("a response unwraps");
        let reply_value: Value = serde_json::from_str(&unwrapped).expect("valid reply");
        assert_eq!(reply_value.get("type").and_then(Value::as_str), Some("ack"));
        assert_eq!(
            reply_value.get("id").and_then(Value::as_str),
            Some("cb-1-abc")
        );
        assert_eq!(
            reply_value.get("accepted").and_then(Value::as_bool),
            Some(true)
        );
        assert!(
            reply_value.get("receipt").is_some(),
            "the receipt rides the ack for the awaiting capture"
        );

        // A decline unwraps just as honestly (INV-15): reason on the ack.
        let declined = json!({
            "v": 2u32, "id": "daemon-2", "kind": "response",
            "result": {"accepted": false, "declined": "host_not_allowed"}
        })
        .to_string();
        let unwrapped = unwrap_reply("cb-2", &declined).expect("a response unwraps");
        let value: Value = serde_json::from_str(&unwrapped).expect("valid reply");
        assert_eq!(value.get("accepted").and_then(Value::as_bool), Some(false));
        assert_eq!(
            value.get("declined").and_then(Value::as_str),
            Some("host_not_allowed")
        );
    }
}
