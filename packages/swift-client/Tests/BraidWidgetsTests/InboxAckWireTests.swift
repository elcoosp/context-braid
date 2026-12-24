// `InboxAckWireTests.swift` — the M118 T1 wire contract for the widget's
// ack button (`docs/milestones/M118.md`: "interactive buttons via App
// Intents (focus, ack, mute)"), driven through the fake daemon transport
// (REQ-020: one correlated response per request):
//
// - `inbox.ack` carries the item's stable `id` (the delivered alert's
//   dedup id — `crates/braid-proto` `InboxAckParams`) and decodes the
//   honest `{resolved}` answer (`InboxAckResult`: `false` answers an
//   unknown or already-resolved id — INV-15);
// - the fake mirrors the daemon's ack semantics: a pending item leaves
//   the staged list and the counts follow, an unknown id resolves false
//   and changes nothing.
//
// M116 T2 landed the daemon method; this train closes the client verb
// the widget intent (and any future surface) performs. The file lives in
// BraidWidgetsTests (the M118 target's dependency set: BraidClient only)
// so the widget train's gates run on every platform — the macOS CI leg
// still runs the whole package via `swift test`.

import BraidClient
import Foundation
import XCTest

@testable import BraidTestSupport

final class InboxAckWireTests: XCTestCase {
    /// The session.open handler every test handshakes through.
    private static func sessionOpenHandler() -> FakeDaemonTransport.Handler {
        { _, _ in sampleCapabilitiesJSON() }
    }

    /// Blocks on one async body (the Linux runner's sync-entry form —
    /// the same assertions run under macOS `swift test`).
    private func runBlocking<T>(_ body: @escaping () async throws -> T) throws -> T {
        let box = ResultBox<T>()
        let semaphore = DispatchSemaphore(value: 0)
        Task {
            do {
                box.result = .success(try await body())
            } catch {
                box.result = .failure(error)
            }
            semaphore.signal()
        }
        semaphore.wait()
        return try box.result.get()
    }

    /// The one-shot hand-off the Task writes and the test thread reads.
    private final class ResultBox<T> {
        var result = Result<T, Error>.failure(
            BraidClientError.transport("the async body never completed")
        )
    }

    /// Decodes the one request frame the test selects by method.
    private func requestFrame(
        _ transport: FakeDaemonTransport, method: String
    ) throws -> Envelope {
        let frames = transport.framesSent
        let frame = try XCTUnwrap(
            frames.first { candidate in
                guard let envelope = try? JSONDecoder().decode(Envelope.self, from: candidate) else {
                    return false
                }
                return envelope.method == method
            },
            "no \(method) frame was sent"
        )
        return try XCTUnwrap(try? JSONDecoder().decode(Envelope.self, from: frame))
    }

    private func inboxItem(id: String, state: String) -> InboxItem {
        InboxItem(
            state: state, reason: "needs_attention", repo: "alpha", id: id,
            session: nil, tab_id: 0, since_ms: 1_000
        )
    }

    /// The verb speaks the exact M116 wire shape: method `inbox.ack`,
    /// params `{id}`.
    func testAckCarriesTheStableItemId() throws {
        try runBlocking {
            let transport = FakeDaemonTransport(handlers: [
                "session.open": Self.sessionOpenHandler(),
                "inbox.ack": { _, _ in JSONValue(["resolved": .bool(true)]) },
            ])
            let client = BraidClient(transport: transport)
            _ = try await client.openSession(role: .app, clientVersion: "0.5.0-beta.1")
            let result = try await client.ackInboxItem(id: "alert:alpha:1")

            XCTAssertTrue(result.resolved)
            let envelope = try self.requestFrame(transport, method: "inbox.ack")
            let params = try XCTUnwrap(envelope.params?.objectValue)
            XCTAssertEqual(params["id"], .string("alert:alpha:1"))
            await client.close()
        }
    }

    /// The honest `false`: an unknown (or already-resolved) id answers
    /// `resolved: false` — the dialog says so, never a fabricated
    /// success (INV-15).
    func testUnknownIdAnswersResolvedFalse() throws {
        try runBlocking {
            let transport = FakeDaemonTransport(handlers: [
                "session.open": Self.sessionOpenHandler(),
                "inbox.ack": { _, _ in JSONValue(["resolved": .bool(false)]) },
            ])
            let client = BraidClient(transport: transport)
            _ = try await client.openSession(role: .app, clientVersion: "0.5.0-beta.1")
            let result = try await client.ackInboxItem(id: "gone")
            XCTAssertFalse(result.resolved)
            await client.close()
        }
    }

    /// The fake mirrors the daemon: acking a pending item removes it
    /// from the staged list and decrements the pending count; the next
    /// `inbox.list` reflects it.
    func testFakeAckRemovesTheItemAndFollowsTheCounts() throws {
        let fake = BraidClientFake()
        fake.seed(
            inbox: InboxListResult(
                items: [
                    inboxItem(id: "a1", state: "new"),
                    inboxItem(id: "a2", state: "seen"),
                ],
                counts: InboxCounts(new: 1, seen: 1, snoozed: 0)
            )
        )
        let acked = try runBlocking { try await fake.ackInboxItem(id: "a1") }
        XCTAssertTrue(acked.resolved)

        let list = try runBlocking { try await fake.listInbox() }
        XCTAssertEqual(list.items.map(\.id), ["a2"])
        XCTAssertEqual(list.counts.pending, 1)
    }

    /// The fake's honest no-op: an unknown id resolves `false` and the
    /// staged list is untouched (INV-15).
    func testFakeAckOfUnknownIdChangesNothing() throws {
        let fake = BraidClientFake()
        fake.seed(
            inbox: InboxListResult(
                items: [inboxItem(id: "a1", state: "new")],
                counts: InboxCounts(new: 1, seen: 0, snoozed: 0)
            )
        )
        let acked = try runBlocking { try await fake.ackInboxItem(id: "nope") }
        XCTAssertFalse(acked.resolved)
        let list = try runBlocking { try await fake.listInbox() }
        XCTAssertEqual(list.items.count, 1)
        XCTAssertEqual(list.counts.pending, 1)
    }
}
