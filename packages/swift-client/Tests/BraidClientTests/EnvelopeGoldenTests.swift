// `EnvelopeGoldenTests.swift` — the wire-format golden vectors (M90 T2).
//
// The daemon's frames come from
// `crates/braid-daemon/src/protocol_v2/mod.rs` (`serve_v2` framing) and
// ADR 0003; the Swift client must decode them byte-identically to the TS
// client (`packages/client/src/socket.ts`). The handshake request the
// client emits is pinned against `session.open`'s M23 wire shape.

import BraidClient
import Foundation
@testable import BraidTestSupport
import XCTest

/// M90 T2 golden vectors (XCTest keeps the macOS CI leg dependency-free).
final class EnvelopeGoldenTests: XCTestCase {
    /// The canonical `session.open` request frame the TS client sends
    /// (`packages/client/src/socket.ts` `openSession`): v2 envelope, kind
    /// request, M23 identity fields present, `accept: ["v2"]` (REQ-001).
    func testHandshakeRequestMatchesTheProtocolGolden() async throws {
        let transport = FakeDaemonTransport(handlers: [
            "session.open": { _, _ in sampleCapabilitiesJSON() }
        ])
        let client = BraidClient(transport: transport)
        _ = try await client.openSession(role: .app, component: "app", clientVersion: "0.5.0-beta.1", socketPath: "/tmp/braid-golden.sock")

        let frames = transport.framesSent
        XCTAssertEqual(frames.count, 1, "the handshake is exactly one frame")
        let frame = frames[0]
        // REQ-041: the frame is newline-terminated line-delimited JSON.
        XCTAssertEqual(frame.last, UInt8(ascii: "\n"))
        let line = frame.dropLast()
        let object = try JSONSerialization.jsonObject(with: Data(line)) as? [String: Any]
        XCTAssertEqual(object?["v"] as? Int, 2)
        XCTAssertEqual(object?["kind"] as? String, "request")
        XCTAssertEqual(object?["method"] as? String, "session.open")
        let params = object?["params"] as? [String: Any]
        XCTAssertEqual(params?["role"] as? String, "app")
        XCTAssertEqual(params?["component"] as? String, "app")
        XCTAssertEqual(params?["client_version"] as? String, "0.5.0-beta.1")
        XCTAssertEqual(params?["protocol_min"] as? String, "v2")
        XCTAssertEqual(params?["protocol_max"] as? String, "v2")
        XCTAssertEqual(params?["accept"] as? [String], ["v2"])
    }

    /// The daemon's capabilities answer decodes with the M23 verdict
    /// intact (REQ-013) — the same bytes the TS client's
    /// `SessionCapabilities` consumes.
    func testCapabilitiesAnswerDecodes() async throws {
        let transport = FakeDaemonTransport(handlers: [
            "session.open": { _, _ in sampleCapabilitiesJSON() }
        ])
        let client = BraidClient(transport: transport)
        let capabilities = try await client.openSession(
            role: .app, component: "app", clientVersion: "0.5.0-beta.1",
            socketPath: "/tmp/braid-golden.sock"
        )
        XCTAssertEqual(capabilities.protocol, "v2")
        XCTAssertEqual(capabilities.heartbeat_ms, 15_000)
        XCTAssertEqual(capabilities.daemon_version, "0.5.0-beta.1")
        XCTAssertEqual(capabilities.events, ["dashboard.updated", "tab.focus"])
        let verdict = try XCTUnwrap(capabilities.compatibility)
        XCTAssertEqual(verdict.status, .ok)
        XCTAssertEqual(verdict.degraded_features, [])
    }

    /// A coded error envelope (REQ-007/REQ-011) rejects with the registry
    /// code preserved — the UI renders the registry title/remedy from it.
    func testCodedErrorEnvelopeRejects() async throws {
        let transport = FakeDaemonTransport(handlers: [
            "session.open": { _, _ in sampleCapabilitiesJSON() },
            "dashboard.get": { _, _ in
                JSONValue([
                    "code": .int(3002),
                    "message": .string("unknown method"),
                    "title": .string("Unknown method"),
                ])
            }
        ])
        let client = BraidClient(transport: transport)
        _ = try await client.openSession(
            role: .app, component: "app", clientVersion: "0.5.0-beta.1",
            socketPath: "/tmp/braid-golden.sock"
        )
        do {
            _ = try await client.getDashboard()
            XCTFail("a coded error must reject")
        } catch let error as BraidClientError {
            XCTAssertEqual(error.code, 3002)
        }
    }

    /// REQ-008: unknown fields on the wire decode without complaint.
    func testUnknownEnvelopeFieldsAreTolerated() throws {
        let json = """
        {"v":2,"id":"c0","kind":"response","result":{"protocol":"v2"},"brand_new_field":{"nested":true}}
        """
        let envelope = try JSONDecoder().decode(Envelope.self, from: Data(json.utf8))
        XCTAssertEqual(envelope.id, "c0")
        XCTAssertEqual(envelope.kind, .response)
    }

    /// The envelope round-trips: decode → encode → decode is the identity
    /// (the wire contract the drift gate pins on the Rust side).
    func testEnvelopeRoundTrip() throws {
        let json = """
        {"v":2,"id":"e7","kind":"event","event":"dashboard.updated","ts":42,"data":{"seq":1,"recovery":false,"patches":[{"op":"upsert","repo_name":"braid"}]}}
        """
        let decoded = try JSONDecoder().decode(Envelope.self, from: Data(json.utf8))
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        let reencoded = try encoder.encode(decoded)
        let again = try JSONDecoder().decode(Envelope.self, from: reencoded)
        XCTAssertEqual(decoded, again)
        XCTAssertEqual(again.data?.objectValue?["seq"], .int(1))
        XCTAssertEqual(again.ts, 42)
    }
}
