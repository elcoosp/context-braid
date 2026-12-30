// `ReconnectAndPathTests.swift` — the reconnect/backoff contract (M90 T2)
// and the socket-path resolution (M0 H-003 run dir override).

import BraidClient
import Foundation
@testable import BraidTestSupport
import XCTest

final class ReconnectAndPathTests: XCTestCase {
    /// The backoff ladder: 500 → 1000 → 2000 … capped at 10 s.
    func testBackoffLadder() {
        let policy = ReconnectPolicy()
        XCTAssertEqual(policy.delayMs(afterAttempt: 0), 500)
        XCTAssertEqual(policy.delayMs(afterAttempt: 1), 1_000)
        XCTAssertEqual(policy.delayMs(afterAttempt: 2), 2_000)
        XCTAssertEqual(policy.delayMs(afterAttempt: 3), 4_000)
        XCTAssertEqual(policy.delayMs(afterAttempt: 5), 10_000, "capped at the ceiling")
        XCTAssertEqual(policy.delayMs(afterAttempt: 9), 10_000, "stays capped")
    }

    /// `connect` retries through transport failures and the recorded sleeps
    /// follow the policy — deterministic (no wall clock, M24).
    func testConnectRetriesThroughFailures() async throws {
        let transport = FakeDaemonTransport(handlers: [
            "session.open": { _, _ in sampleCapabilitiesJSON() }
        ])
        transport.connectFailure = BraidClientError.transport("daemon not up yet")
        var recordedDelays: [UInt64] = []
        let client = BraidClient(transport: transport, sleep: { ms in
            recordedDelays.append(ms)
        })
        let capabilities = try await client.connect(
            role: .app, component: "app", clientVersion: "0.5.0-beta.1",
            socketPath: "/tmp/braid-retry.sock"
        )
        XCTAssertEqual(capabilities.protocol, "v2")
        XCTAssertEqual(transport.connectAttempts, 2, "one failure, then success")
        XCTAssertEqual(recordedDelays, [500], "the first backoff delay")
        await client.close()
    }

    /// Exhausted attempts surface the last transport error honestly.
    func testConnectGivesUpAfterMaxAttempts() async {
        let transport = FakeDaemonTransport(handlers: [:])
        transport.persistentConnectFailure = BraidClientError.transport("still down")
        let client = BraidClient(transport: transport, sleep: { _ in })
        do {
            _ = try await client.connect(
                role: .app, component: "app", clientVersion: "0.5.0-beta.1",
                socketPath: "/tmp/braid-give-up.sock", maxAttempts: 3
            )
            XCTFail("exhausted attempts must throw")
        } catch {
            XCTAssertEqual(transport.connectAttempts, 3)
        }
        await client.close()
    }

    /// The run-dir override wins over the default run directory (M0 H-003,
    /// mirroring `packages/client` `defaultSocketPath`).
    func testSocketPathRespectsTheRunDirOverride() {
        XCTAssertEqual(
            BraidClient.defaultSocketPath(environment: ["CONTEXT_BRAID_RUN_DIR": "/run/braid"]),
            "/run/braid/braid.sock"
        )
        XCTAssertEqual(
            BraidClient.defaultSocketPath(environment: ["CONTEXT_BRAID_RUN_DIR": "  "]),
            BraidClient.defaultSocketPath(environment: [:]),
            "a whitespace-only override falls back to the default run dir"
        )
        let fallback = BraidClient.defaultSocketPath(environment: [:])
        XCTAssertTrue(fallback.hasSuffix("/Library/Application Support/ContextBraid/run/braid.sock"))
    }
}
