// `NotifyDeliveryWireTests.swift` — the M111 T1 wire contract for the app
// channel (`docs/milestones/M111.md`), driven through the fake daemon
// transport (REQ-020):
//
// - `notify.subscribe` rides the empty params (the subscription binds to
//   the connection, REQ-036) and decodes the subscribed answer;
// - `notify.deliver` events decode into the `NotificationDelivery` twin;
// - a malformed delivery is skipped without ending the stream (REQ-034
//   parity: noise never kills the pump).

import BraidClient
import Foundation
@testable import BraidTestSupport
import XCTest

final class NotifyDeliveryWireTests: XCTestCase {
    private static func sessionOpenHandler() -> FakeDaemonTransport.Handler {
        { _, _ in sampleCapabilitiesJSON() }
    }

    private static func deliveryJSON(repo: String) -> JSONValue {
        JSONValue([
            "repo_name": .string(repo),
            "browser": .string("chrome"),
            "window_id": .int(3),
            "tab_id": .int(9),
            "url": .string("https://chat.example/c/abc"),
            "kind": .string("needs_attention"),
            "raw_title": .string("review ready"),
        ])
    }

    /// The subscription answers `notify.deliver` and the events decode.
    func testSubscribeRoutesDeliveriesIntoTheStream() async throws {
        let transport = FakeDaemonTransport(handlers: [
            "session.open": Self.sessionOpenHandler(),
            "notify.subscribe": { _, _ in
                JSONValue(["subscribed": .bool(true), "event": .string("notify.deliver")])
            },
        ])
        let client = BraidClient(transport: transport)
        _ = try await client.openSession(role: .app, clientVersion: "0.5.0-beta.1")
        let deliveries = try await client.subscribeNotifications()
        var received: [NotificationDelivery] = []
        let collector = Task {
            for await delivery in deliveries {
                received.append(delivery)
            }
        }
        // One scheduling beat so the pump task attaches (the registration
        // is async through the actor — the DashboardFeedTests convention).
        try await Task.sleep(nanoseconds: 50_000_000)
        transport.emitEvent(event: "notify.deliver", data: Self.deliveryJSON(repo: "alpha"))
        transport.emitEvent(event: "config.changed", data: JSONValue(["keys": .array([])]))
        try await Task.sleep(nanoseconds: 50_000_000)
        await client.close()
        collector.cancel()

        XCTAssertEqual(received.count, 1, "only notify.deliver events decode")
        XCTAssertEqual(received[0].repo_name, "alpha")
        XCTAssertEqual(received[0].kind, .needsAttention)
        XCTAssertEqual(received[0].window_id, 3)
        XCTAssertEqual(received[0].tab_id, 9)

        let frame = try XCTUnwrap(
            transport.framesSent.first {
                guard let envelope = try? JSONDecoder().decode(Envelope.self, from: $0) else {
                    return false
                }
                return envelope.method == "notify.subscribe"
            },
            "no notify.subscribe frame was sent"
        )
        let envelope = try JSONDecoder().decode(Envelope.self, from: frame)
        XCTAssertEqual(envelope.params?.objectValue ?? [:], [:], "the params stay empty")
    }

    /// A malformed `notify.deliver` payload is skipped, never fatal (REQ-034
    /// parity) — the following well-formed delivery still lands.
    func testMalformedDeliveryIsSkippedAndTheStreamSurvives() async throws {
        let transport = FakeDaemonTransport(handlers: [
            "session.open": Self.sessionOpenHandler(),
            "notify.subscribe": { _, _ in
                JSONValue(["subscribed": .bool(true), "event": .string("notify.deliver")])
            },
        ])
        let client = BraidClient(transport: transport)
        _ = try await client.openSession(role: .app, clientVersion: "0.5.0-beta.1")
        let deliveries = try await client.subscribeNotifications()
        var received: [NotificationDelivery] = []
        let collector = Task {
            for await delivery in deliveries {
                received.append(delivery)
            }
        }
        try await Task.sleep(nanoseconds: 50_000_000)
        transport.emitEvent(
            event: "notify.deliver",
            data: JSONValue(["repo_name": .string("broken")])
        )
        transport.emitEvent(event: "notify.deliver", data: Self.deliveryJSON(repo: "beta"))
        try await Task.sleep(nanoseconds: 50_000_000)
        await client.close()
        collector.cancel()

        XCTAssertEqual(received.count, 1, "the malformed payload skipped, the next landed")
        XCTAssertEqual(received[0].repo_name, "beta")
    }

    /// The fake mirrors the channel: `deliverNotification` feeds every
    /// active stream (the app-side view of the routing notifier broadcast).
    func testFakeDeliversToEverySubscriber() async throws {
        let fake = BraidClientFake()
        let first = try await fake.subscribeNotifications()
        let second = try await fake.subscribeNotifications()
        var fromFirst: [NotificationDelivery] = []
        var fromSecond: [NotificationDelivery] = []
        let collectorA = Task {
            for await delivery in first { fromFirst.append(delivery) }
        }
        let collectorB = Task {
            for await delivery in second { fromSecond.append(delivery) }
        }
        try await Task.sleep(nanoseconds: 50_000_000)
        fake.deliverNotification(NotificationDelivery(
            repo_name: "alpha", browser: "chrome", window_id: 1, tab_id: 2,
            url: "https://chat.example/c/abc", kind: .zipReady, raw_title: "zip ready"
        ))
        try await Task.sleep(nanoseconds: 50_000_000)
        collectorA.cancel()
        collectorB.cancel()

        XCTAssertEqual(fromFirst.count, 1)
        XCTAssertEqual(fromSecond.count, 1)
        XCTAssertEqual(fromFirst[0].kind, .zipReady)
        let history = fake.requests
        XCTAssertTrue(history.contains("notify.subscribe"), "the subscribe is recorded")
    }
}
