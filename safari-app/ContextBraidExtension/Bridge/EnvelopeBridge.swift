//
//  EnvelopeBridge.swift
//  ContextBraid Extension
//
//  M48 T1 (`docs/milestones/M48.md`) — the Safari app container's half of
//  the extension-to-host protocol v2 adoption (M51): the v1↔v2 envelope
//  mappings, mirrored from `crates/braid-host/src/host_link/envelope.rs`
//  so both sides agree on the catalogue without a shared wire type.
//
//  Plan line pinned here (quote for plan-fidelity):
//  - **M48 T1** — "…implement native messaging to the app/daemon through
//    App Group + XPC/UDS bridge."
//
//  The framing on the socket is unchanged (docs/safari.md): newline-
//  delimited JSON envelopes (ADR 0003), the braid-host identity on the
//  hello, and the M51 error-code mapping the worker already renders.
//

import Foundation

/// Link-level failures — the exact `LinkError` catalogue of
/// `crates/braid-host/src/host_link/envelope.rs`. Every variant answers
/// the browser locally with the same `E`-coded `{type: "error"}` shape
/// (INV-15: honest state, never a fabricated ack).
enum LinkError: Error, CustomStringConvertible {
    /// The wrapped request exceeds the browser's 1 MiB outbound ceiling.
    case tooLarge(bytes: Int, limit: Int)
    /// The v1 type has no v2 catalogue method.
    case unsupportedType(kind: String)
    /// The hello was answered with an error envelope.
    case daemonRefused(code: Int, message: String)
    /// The reply is not a decodable v2 envelope.
    case malformedReply(detail: String)
    /// Transport I/O failure (connect, write or timeout).
    case io(String)

    /// The stable `E`-code the error carries onto the wire.
    var code: Int {
        switch self {
        case .tooLarge: return 1003
        case .unsupportedType: return 3002
        case .daemonRefused(let code, _): return code
        case .malformedReply: return 1002
        case .io: return 1005
        }
    }

    /// The stable English technical message (M29: catalogue wording).
    var message: String {
        switch self {
        case .tooLarge(let bytes, let limit):
            return "E1003: \(bytes) bytes exceed the \(limit) byte limit"
        case .unsupportedType(let kind):
            return "E3002: '\(kind)' has no v2 catalogue method"
        case .daemonRefused(let code, let message):
            return "E\(code): the daemon refused the handshake: \(message)"
        case .malformedReply(let detail):
            return "E1002: undecodable daemon reply: \(detail)"
        case .io(let detail):
            return "E1005: transport failure: \(detail)"
        }
    }

    var description: String { message }
}

/// The `session.open` result the daemon negotiated (M51 T1 + M23 T1).
struct HelloOutcome: Equatable {
    let daemonVersion: String
    let heartbeatMs: Int
    let maxFrame: Int
}

/// The v1↔v2 envelope seam. One static namespace per mapping table in
/// `envelope.rs`; the golden vectors are pinned twice on purpose — the
/// Rust tests (`envelope.rs` `#[cfg(test)]`) and the Swift tests
/// (`ContextBraidExtensionTests`) must stay in lockstep.
enum EnvelopeBridge {

    /// `crates/braid-host/src/lib.rs` `MAX_OUTBOUND_FRAME_BYTES` — the
    /// browser's outbound ceiling the wrap path size-checks against.
    static let maxOutboundFrameBytes = 1_048_576

    /// The v1 message type that is an idempotent snapshot upload
    /// (REQ-023): the only traffic redelivered across a daemon outage.
    static let idempotentType = "sync_tabs"

    // MARK: Hello (M51 T1)

    /// Builds the v2 `session.open` hello line: the container declares the
    /// M23 identity (`component: "host"` — it *is* the host shim in the
    /// app), accepts the v2 envelope plus the v1 shim, protocol range
    /// v1..v2.
    static func hello(clientVersion: String) -> String {
        let hello: [String: Any] = [
            "v": 2,
            "id": "host-hello",
            "kind": "request",
            "method": "session.open",
            "params": [
                "role": "extension",
                "client_version": clientVersion,
                "accept": ["v2", "v1-shim"],
                "component": "host",
                "protocol_min": "v1",
                "protocol_max": "v2",
            ],
        ]
        return serialize(hello)
    }

    /// Parses the hello reply into negotiated capabilities.
    static func parseHelloReply(_ line: String) -> Result<HelloOutcome, LinkError> {
        guard let value = deserialize(line) else {
            return .failure(.malformedReply(detail: "hello reply is not JSON"))
        }
        if (value["kind"] as? String) == "error" {
            let error = value["error"] as? [String: Any] ?? [:]
            let code = (error["code"] as? NSNumber)?.intValue ?? 2000
            let message = error["message"] as? String ?? "the daemon refused the handshake"
            return .failure(.daemonRefused(code: code, message: message))
        }
        guard let result = value["result"] as? [String: Any] else {
            return .failure(.malformedReply(detail: "hello result is not SessionCapabilities"))
        }
        guard
            let daemonVersion = result["daemon_version"] as? String,
            let heartbeatMs = (result["heartbeat_ms"] as? NSNumber)?.intValue,
            let maxFrame = (result["max_frame"] as? NSNumber)?.intValue
        else {
            return .failure(.malformedReply(detail: "hello result is not SessionCapabilities"))
        }
        return .success(HelloOutcome(daemonVersion: daemonVersion, heartbeatMs: heartbeatMs, maxFrame: maxFrame))
    }

    // MARK: Wrap (M51 T1/T2)

    /// Maps one allow-listed v1 payload into a v2 request envelope. The
    /// browser's message id and idempotency key ride through untouched.
    static func wrap(requestId: String, payload: [String: Any]) -> Result<String, LinkError> {
        let kind = payload["type"] as? String ?? ""
        var params: [String: Any]
        let method: String
        switch kind {
        case "sync_tabs":
            method = "tab.sync"
            params = payload
        case "get_dashboard":
            method = "dashboard.get"
            params = [:]
        case "notify_tab_focused":
            method = "tab.notify_focused"
            params = payload
        case "repo_add":
            method = "repo.add"
            params = ["path": payload["path"] as Any? ?? NSNull()]
        case "update_config":
            method = "config.set"
            params = ["auto_download_zip": payload["auto_download_zip"] as Any? ?? NSNull()]
        case "zip_fetch":
            // M48 T3: the daemon-assisted artifact fetch — the fields ride
            // through untouched, the daemon re-validates everything
            // peer-side (INV-08/10/14).
            method = "artifact.zip_fetch"
            params = payload
        default:
            return .failure(.unsupportedType(kind: kind))
        }
        params.removeValue(forKey: "type")
        params.removeValue(forKey: "id")
        let envelope: [String: Any] = [
            "v": 2,
            "id": requestId,
            "kind": "request",
            "method": method,
            "params": params,
        ]
        let line = serialize(envelope)
        // M51 A2: the envelope is size-checked locally — an oversized
        // request is rejected before it ever reaches the socket.
        if line.utf8.count > maxOutboundFrameBytes {
            return .failure(.tooLarge(bytes: line.utf8.count, limit: maxOutboundFrameBytes))
        }
        return .success(line)
    }

    /// Whether the payload is the idempotent snapshot upload (REQ-023).
    static func isIdempotent(_ payload: [String: Any]) -> Bool {
        payload["type"] as? String == idempotentType
    }

    // MARK: Unwrap (M51 T2)

    /// Unwraps one v2 reply envelope into the legacy v1 reply shape,
    /// stamped with the request's message id. Returns `nil` for event
    /// envelopes — commands ride the push subscription only (INV-14).
    static func unwrap(requestId: String, replyLine: String) -> [String: Any]? {
        guard let value = deserialize(replyLine) else { return nil }
        switch value["kind"] as? String {
        case "error":
            let error = value["error"] as? [String: Any] ?? [:]
            let reply: [String: Any] = [
                "type": "error",
                "id": requestId,
                "code": (error["code"] as? NSNumber)?.intValue ?? 1000,
                "message": error["message"] as? String ?? "the daemon reported an error",
            ]
            return reply
        case "response":
            let result = value["result"] as? [String: Any] ?? [:]
            var reply: [String: Any]
            if result["projects"] != nil {
                reply = ["type": "dashboard_response", "projects": result["projects"] as Any]
            } else if let accepted = result["accepted"] as? NSNumber, accepted.isBoolean() {
                // M48 T3: the `artifact.zip_fetch` receipt rides the ack so
                // the pending ack entry resolves with the honest outcome.
                reply = ["type": "ack", "accepted": accepted]
                for field in ["declined", "receipt"] where result[field] != nil {
                    reply[field] = result[field] as Any
                }
            } else {
                reply = ["type": "ack"]
            }
            reply["id"] = requestId
            return reply
        default:
            return nil
        }
    }

    /// The explicit outage reply: an honest error, never a fabricated ack
    /// (extends H-062 to the v2 path).
    static func unreachableReply(requestId: String?, queued: Bool) -> [String: Any] {
        let detail = queued
            ? "daemon unreachable: the idempotent snapshot is queued for redelivery"
            : "daemon unreachable: request not delivered"
        var reply: [String: Any] = [
            "type": "error",
            "code": 1000,
            "message": detail,
        ]
        if let requestId { reply["id"] = requestId }
        return reply
    }

    /// Whether the line is a v2 event envelope (heartbeat, `tab.focus`,
    /// …): those are skipped on the request connection — commands ride the
    /// push subscription only (INV-14).
    static func isEventLine(_ line: String) -> Bool {
        guard let value = deserialize(line) else { return false }
        return value["kind"] as? String == "event"
    }

    // MARK: JSON plumbing

    private static func serialize(_ value: [String: Any]) -> String {
        guard
            let data = try? JSONSerialization.data(withJSONObject: value, options: [.sortedKeys]),
            let string = String(data: data, encoding: .utf8)
        else {
            // A payload JSONSerialization refuses (should be impossible for
            // browser-supplied JSON round trips) degrades to the minimal
            // hello shape rather than fabricating a request.
            return "{\"v\":2,\"id\":\"host-hello\",\"kind\":\"request\",\"method\":\"session.open\"}"
        }
        return string
    }

    private static func deserialize(_ line: String) -> [String: Any]? {
        guard
            let data = line.data(using: .utf8),
            let value = try? JSONSerialization.jsonObject(with: data),
            let object = value as? [String: Any]
        else { return nil }
        return object
    }
}

/// `NSNumber.isBoolean` shim: JSONSerialization boxes JSON booleans as
/// NSNumber; the Rust side checks `Value::is_boolean` the same way.
extension NSNumber {
    fileprivate func isBoolean() -> Bool {
        CFGetTypeID(self) == CFBooleanGetTypeID()
    }
}
