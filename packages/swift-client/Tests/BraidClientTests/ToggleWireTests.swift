// `ToggleWireTests.swift` — the M92 T2/T3 wire contract for the menu-bar
// toggles (`docs/milestones/M92.md`), driven through the fake daemon
// transport (REQ-020: one correlated response per request):
//
// - `config.get` decodes the additive `paused` flag (the honest read side,
//   INV-15);
// - `repo.mute` carries `repo_name`/`duration_ms` and returns the
//   effective `muted_until_ms`;
// - the pause toggle sends the raw v1 `update_config` shim line on its
//   own connection (§8: the first line decides) and accepts only the
//   shim's ack/error vocabulary.

import BraidClient
import Foundation
@testable import BraidTestSupport
import XCTest

/// A transport that records the raw frames the v1 sidecar sends and
/// answers the scripted reply line — the §8 shim's stand-in.
final class ScriptedLineTransport: BraidTransport, @unchecked Sendable {
    private let lock = NSLock()
    private var sent: [Data] = []
    private var paths: [String] = []
    private var closeCount = 0
    private var stream: AsyncStream<Data>?
    private var continuation: AsyncStream<Data>.Continuation?
    private let reply: Data

    init(reply: Data) {
        self.reply = reply
    }

    var framesSent: [Data] {
        lock.lock()
        defer { lock.unlock() }
        return sent
    }

    var connectPaths: [String] {
        lock.lock()
        defer { lock.unlock() }
        return paths
    }

    var closeCalls: Int {
        lock.lock()
        defer { lock.unlock() }
        return closeCount
    }

    func connect(path: String) async throws {
        lock.lock()
        paths.append(path)
        let pair = AsyncStream.makeStream(of: Data.self, bufferingPolicy: .unbounded)
        stream = pair.stream
        continuation = pair.continuation
        lock.unlock()
    }

    func send(_ data: Data) async throws {
        lock.lock()
        sent.append(data)
        let continuation = self.continuation
        lock.unlock()
        var framed = reply
        framed.append(UInt8(ascii: "\n"))
        continuation?.yield(framed)
    }

    func lines() -> AsyncStream<Data> {
        lock.lock()
        defer { lock.unlock() }
        if let stream {
            return stream
        }
        let pair = AsyncStream.makeStream(of: Data.self, bufferingPolicy: .unbounded)
        stream = pair.stream
        continuation = pair.continuation
        return pair.stream
    }

    func close() async {
        lock.lock()
        closeCount += 1
        let continuation = self.continuation
        self.continuation = nil
        stream = nil
        lock.unlock()
        continuation?.finish()
    }
}

final class ToggleWireTests: XCTestCase {
    /// The session.open handler every test handshakes through.
    private static func sessionOpenHandler() -> FakeDaemonTransport.Handler {
        { _, _ in sampleCapabilitiesJSON() }
    }

    /// M92 T3: `config.get` decodes the additive `paused` flag — the menu
    /// bar renders the daemon's gate, never a local default (INV-15).
    func testConfigGetDecodesThePausedFlag() async throws {
        let transport = FakeDaemonTransport(handlers: [
            "session.open": Self.sessionOpenHandler(),
            "config.get": { _, _ in
                JSONValue([
                    "auto_download_zip": .bool(false),
                    "editors": .array([]),
                    "favorite_editor": .string("zed"),
                    "min_working_ms": .int(1200),
                    "notify_when_focused": .bool(false),
                    "paused": .bool(true),
                    "sound_default": .null,
                    "sound_per_kind": .null,
                    "sound_rate_limit_ms": .null,
                    "spotlight_indexing": .null,
                ])
            },
        ])
        let client = BraidClient(transport: transport)
        _ = try await client.openSession(role: .app, component: "app", clientVersion: "0.5.0-beta.1")
        let config = try await client.getConfiguration()
        XCTAssertEqual(config.paused, true, "the honest paused flag rides the wire")
        XCTAssertEqual(config.favorite_editor, "zed")
        await client.close()
    }

    /// M92 T2: `repo.mute` carries the repo and the duration, and returns
    /// the effective window the dashboard rows then evaluate against.
    func testRepoMuteCarriesParamsAndReturnsTheWindow() async throws {
        let transport = FakeDaemonTransport(handlers: [
            "session.open": Self.sessionOpenHandler(),
            "repo.mute": { _, _ in
                JSONValue(["muted_until_ms": .int(1_766_000_123_000)])
            },
        ])
        let client = BraidClient(transport: transport)
        _ = try await client.openSession(role: .app, component: "app", clientVersion: "0.5.0-beta.1")
        let until = try await client.muteRepo(name: "alpha", durationMs: 8 * 60 * 60 * 1000)
        XCTAssertEqual(until, 1_766_000_123_000)

        // The request shape the daemon's handler decodes, asserted on the
        // actual recorded frame.
        let frames = transport.framesSent
        let muteFrame = try XCTUnwrap(
            frames.first { frame in
                guard let envelope = try? JSONDecoder().decode(Envelope.self, from: frame) else {
                    return false
                }
                return envelope.method == "repo.mute"
            }
        )
        let envelope = try XCTUnwrap(try? JSONDecoder().decode(Envelope.self, from: muteFrame))
        XCTAssertEqual(envelope.params?.objectValue?["repo_name"], JSONValue.string("alpha"))
        XCTAssertEqual(
            envelope.params?.objectValue?["duration_ms"], JSONValue.int(8 * 60 * 60 * 1000)
        )
        await client.close()
    }

    /// M92 T2: the pause toggle sends exactly one v1 `update_config` line
    /// on a fresh sidecar connection and accepts the shim's ack.
    func testPauseToggleSendsTheV1ShimLineAndReadsTheAck() async throws {
        let ack = Data("{\"type\":\"ack\"}".utf8)
        let sidecar = ScriptedLineTransport(reply: ack)
        let transport = FakeDaemonTransport(handlers: [
            "session.open": Self.sessionOpenHandler(),
        ])
        let client = BraidClient(
            transport: transport,
            v1TransportFactory: { sidecar }
        )
        _ = try await client.openSession(role: .app, component: "app", clientVersion: "0.5.0-beta.1")
        try await client.setNotificationsPaused(true, socketPath: "/tmp/braid-sidecar.sock")

        XCTAssertEqual(sidecar.connectPaths, ["/tmp/braid-sidecar.sock"], "one fresh connection")
        XCTAssertEqual(sidecar.closeCalls, 1, "the sidecar connection closes after one line")
        let frames = sidecar.framesSent
        XCTAssertEqual(frames.count, 1)
        let object = try XCTUnwrap(
            (try? JSONSerialization.jsonObject(with: frames[0])) as? [String: Any]
        )
        XCTAssertEqual(object["type"] as? String, "update_config", "the catalogued v1 type")
        XCTAssertEqual(object["paused"] as? Bool, true, "the flip rides the documented field")
        await client.close()
    }

    /// REQ-010: a shim refusal is an explicit error, never a silent ok.
    func testPauseToggleSurfacesTheShimRefusal() async throws {
        let refusal = Data(
            "{\"type\":\"error\",\"code\":3002,\"message\":\"update_config rejected\"}".utf8
        )
        let sidecar = ScriptedLineTransport(reply: refusal)
        let transport = FakeDaemonTransport(handlers: [
            "session.open": Self.sessionOpenHandler(),
        ])
        let client = BraidClient(
            transport: transport,
            v1TransportFactory: { sidecar }
        )
        _ = try await client.openSession(role: .app, component: "app", clientVersion: "0.5.0-beta.1")
        do {
            try await client.setNotificationsPaused(false, socketPath: "/tmp/braid-sidecar.sock")
            XCTFail("the refusal must surface")
        } catch {
            XCTAssertTrue(
                "\(error)".contains("update_config rejected"),
                "the error carries the shim's message: \(error)"
            )
        }
        await client.close()
    }
}
