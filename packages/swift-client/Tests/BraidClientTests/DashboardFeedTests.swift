// `DashboardFeedTests.swift` — the subscription semantics (M8 T1/T3 ported
// in M90 T2): keyed patches fold, seq gaps resync (REQ-032), recovery
// rides through (INV-15).

import BraidClient
import Foundation
@testable import BraidTestSupport
import XCTest

final class DashboardFeedTests: XCTestCase {
    /// M8 T1: `remove` drops by `repo_name`, `upsert` replaces or appends.
    func testPatchApplication() {
        let alpha = sampleProject(name: "alpha")
        let beta = sampleProject(name: "beta")
        let updated = sampleProject(name: "alpha", alert: true)
        let result = applyDashboardPatches(
            [alpha, beta],
            [
                DashboardPatch(op: .remove, project: nil, repo_name: "beta"),
                DashboardPatch(op: .upsert, project: updated, repo_name: "alpha"),
                DashboardPatch(op: .upsert, project: sampleProject(name: "gamma"), repo_name: "gamma"),
            ]
        )
        XCTAssertEqual(result.map(\.repo_name), ["alpha", "gamma"])
        XCTAssertTrue(result[0].has_alert, "the upsert replaced the project state")
    }

    /// The subscription stream folds `dashboard.updated` events into full
    /// payloads: snapshot seed → patch upsert → remove.
    func testSubscriptionFoldsPatches() async throws {
        let transport = FakeDaemonTransport(handlers: [
            "session.open": { _, _ in sampleCapabilitiesJSON() },
            "dashboard.subscribe": { _, _ in
                JSONValue([
                    "subscription_id": .string("sub-1"),
                    "snapshot": .object(["projects": .array([
                        Self.projectJSON(sampleProject(name: "alpha"))
                    ])]),
                ])
            },
        ])
        let client = BraidClient(transport: transport)
        _ = try await client.openSession(
            role: .app, component: "app", clientVersion: "0.5.0-beta.1",
            socketPath: "/tmp/braid-feed.sock"
        )
        let updates = try await client.subscribeDashboard(includeSnapshot: true)
        var received: [DashboardUpdate] = []
        let collector = Task {
            for await update in updates {
                received.append(update)
            }
        }
        // Give the feed's pump task one scheduling beat to attach (the
        // stream registration is async through the actor).
        try await Task.sleep(nanoseconds: 50_000_000)
        transport.emitEvent(
            event: "dashboard.updated",
            data: Self.updatedEvent(seq: 1, patches: [Self.upsertPatch(sampleProject(name: "beta"))])
        )
        transport.emitEvent(
            event: "dashboard.updated",
            data: Self.updatedEvent(seq: 2, patches: [Self.removePatch("alpha")])
        )
        let deadline = Date().addingTimeInterval(5)
        while received.count < 3 && Date() < deadline {
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        await client.close()
        collector.cancel()

        XCTAssertEqual(received.count, 3, "snapshot + two folded events")
        guard received.count == 3 else { return }
        XCTAssertEqual(received[0].seq, 0, "the inline snapshot seeds seq 0")
        XCTAssertEqual(received[1].payload.projects.map(\.repo_name), ["alpha", "beta"])
        XCTAssertEqual(received[2].payload.projects.map(\.repo_name), ["beta"])
        XCTAssertFalse(received[2].recovery)
    }

    /// M8 A2 / REQ-032: a seq gap resyncs from `dashboard.get` instead of
    /// applying patches onto a hole, and the recovery flag rides through.
    func testSeqGapResyncs() async throws {
        let fresh = DashboardPayload(projects: [sampleProject(name: "fresh")], sessions: nil)
        let transport = FakeDaemonTransport(handlers: [
            "session.open": { _, _ in sampleCapabilitiesJSON() },
            "dashboard.subscribe": { _, _ in
                JSONValue([
                    "subscription_id": .string("sub-1"),
                    "snapshot": .object(["projects": .array([
                        Self.projectJSON(sampleProject(name: "stale"))
                    ])]),
                ])
            },
            "dashboard.get": { _, _ in Self.projectListJSON(fresh) },
        ])
        let client = BraidClient(transport: transport)
        _ = try await client.openSession(
            role: .app, component: "app", clientVersion: "0.5.0-beta.1",
            socketPath: "/tmp/braid-resync.sock"
        )
        let updates = try await client.subscribeDashboard(includeSnapshot: true)
        var received: [DashboardUpdate] = []
        let collector = Task {
            for await update in updates {
                received.append(update)
            }
        }
        try await Task.sleep(nanoseconds: 50_000_000)
        // seq 3 arrives when the feed expects 1 → gap → resync.
        transport.emitEvent(
            event: "dashboard.updated",
            data: Self.updatedEvent(seq: 3, patches: [Self.upsertPatch(sampleProject(name: "lost"))])
        )
        try await Task.sleep(nanoseconds: 50_000_000)
        await client.close()
        collector.cancel()

        let last = try XCTUnwrap(received.last)
        XCTAssertTrue(last.recovery, "the resync is honestly flagged (INV-15)")
        XCTAssertEqual(last.payload.projects.map(\.repo_name), ["fresh"])
    }

    // MARK: JSON builders

    static func projectJSON(_ project: ProjectWorkspace) -> JSONValue {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        let data = (try? encoder.encode(project)) ?? Data()
        return (try? JSONDecoder().decode(JSONValue.self, from: data)) ?? .null
    }

    static func projectListJSON(_ payload: DashboardPayload) -> JSONValue {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        let data = (try? encoder.encode(payload)) ?? Data()
        return (try? JSONDecoder().decode(JSONValue.self, from: data)) ?? .null
    }

    static func updatedEvent(seq: UInt64, patches: [DashboardPatch]) -> JSONValue {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        let event = DashboardUpdatedEvent(
            full: nil,
            patches: patches,
            recovery: false,
            seq: seq
        )
        let data = (try? encoder.encode(event)) ?? Data()
        return (try? JSONDecoder().decode(JSONValue.self, from: data)) ?? .null
    }

    static func upsertPatch(_ project: ProjectWorkspace) -> DashboardPatch {
        DashboardPatch(op: .upsert, project: project, repo_name: project.repo_name)
    }

    static func removePatch(_ name: String) -> DashboardPatch {
        DashboardPatch(op: .remove, project: nil, repo_name: name)
    }
}
