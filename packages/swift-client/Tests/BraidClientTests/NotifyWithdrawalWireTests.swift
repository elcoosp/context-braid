// `NotifyWithdrawalWireTests.swift` — the M115 T1 wire contract for the
// withdrawal channel (`docs/milestones/M115.md`), driven through the fake
// daemon transport (REQ-020):
//
// - `notify.subscribe` answers `withdraw_event` (M115 daemons) and the
//   `notify.withdraw` events decode into the `NotificationWithdrawal` twin;
// - the M115 additive delivery fields (`identifier`, `summary_argument`)
//   decode as `nil` for pre-M115 payloads.

import BraidClient
import Foundation
@testable import BraidTestSupport
import XCTest

final class NotifyWithdrawalWireTests: XCTestCase {
    private static func withdrawalJSON() -> JSONValue {
        JSONValue([
            "identifiers": .array([.string("session|web:chrome|default|conv-1|2|needs_attention")]),
            "reason": .string("focus"),
        ])
    }

    func testWithdrawalEventsDecodeIntoTheTwin() async throws {
        let transport = FakeDaemonTransport(handlers: [
            "session.open": { _, _ in sampleCapabilitiesJSON() },
            "notify.subscribe": { _, _ in
                JSONValue([
                    "subscribed": .bool(true),
                    "event": .string("notify.deliver"),
                    "withdraw_event": .string("notify.withdraw"),
                ])
            },
        ])
        let client = BraidClient(transport: transport)
        _ = try await client.connect(
            component: "notifications", clientVersion: "test", socketPath: "/tmp/braid.sock"
        )
        let stream = try await client.subscribeWithdrawals()
        transport.emitEvent(event: "notify.withdraw", data: Self.withdrawalJSON())
        var seen: [NotificationWithdrawal] = []
        for await withdrawal in stream {
            seen.append(withdrawal)
            break
        }
        XCTAssertEqual(seen.count, 1)
        XCTAssertEqual(seen.first?.reason, "focus")
        XCTAssertEqual(
            seen.first?.identifiers, ["session|web:chrome|default|conv-1|2|needs_attention"]
        )
    }

    func testDeliveryDecodesM115AdditiveFields() throws {
        let json = JSONValue([
            "repo_name": .string("demo"),
            "browser": .string("chrome"),
            "window_id": .int(3),
            "tab_id": .int(9),
            "url": .string("https://chat.example/c/abc"),
            "kind": .string("needs_attention"),
            "raw_title": .string("review ready"),
            "identifier": .string("session|web:chrome|default|conv-1|2|needs_attention"),
            "summary_argument": .string("Action required"),
        ])
        let data = try JSONEncoder().encode(json)
        let delivery = try JSONDecoder().decode(NotificationDelivery.self, from: data)
        XCTAssertEqual(delivery.identifier, "session|web:chrome|default|conv-1|2|needs_attention")
        XCTAssertEqual(delivery.summary_argument, "Action required")
        // A pre-M115 payload carries neither field.
        var legacy = json
        if case let .object(map) = legacy {
            var updated = map
            updated.removeValue(forKey: "identifier")
            updated.removeValue(forKey: "summary_argument")
            legacy = .object(updated)
        }
        let legacyDelivery = try JSONDecoder().decode(
            NotificationDelivery.self, from: try JSONEncoder().encode(legacy)
        )
        XCTAssertNil(legacyDelivery.identifier)
        XCTAssertNil(legacyDelivery.summary_argument)
    }
}
