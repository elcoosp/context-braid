// `FakeClientTests.swift` — the M90 T4 fake: deterministic scripted state
// the previews and view models consume.

import BraidClient
@testable import BraidTestSupport
import BraidUI
import Foundation
import XCTest

/// The view-model tests run on the main actor against the M90 T4 fake.
@MainActor
final class FakeClientViewModelTests: XCTestCase {
    func testViewModelRendersScriptedState() async throws {
        let fake = BraidClientFake()
        fake.seed(
            capabilities: SessionCapabilities(
                compatibility: nil,
                daemon_version: "0.5.0-beta.1",
                events: ["dashboard.updated"],
                features: [],
                heartbeat_ms: 15_000,
                max_frame: 4_194_304,
                protocol: "v2",
                server_time_ms: 1
            )
        )
        fake.seed(
            dashboard: DashboardPayload(projects: [sampleProject(name: "alpha")], sessions: nil)
        )
        let model = DashboardViewModel(client: fake)
        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/unused.sock")
        XCTAssertEqual(model.state, .live)
        XCTAssertEqual(model.payload?.projects.map(\.repo_name), ["alpha"])

        fake.pushPatch(DashboardPatch(op: .upsert, project: sampleProject(name: "beta"), repo_name: "beta"))
        // The fake's patch lands on the open subscription stream.
        try await Task.sleep(nanoseconds: 50_000_000)
        XCTAssertEqual(model.payload?.projects.map(\.repo_name), ["alpha", "beta"])
        XCTAssertEqual(fake.requests, ["session.open", "dashboard.subscribe"])
        await model.stop()
        XCTAssertEqual(model.state, .idle)
    }

    func testViewModelSurfacesDegradedVerdicts() async throws {
        let fake = BraidClientFake()
        fake.seed(
            capabilities: SessionCapabilities(
                compatibility: CompatibilityVerdict(
                    degraded_features: ["repo.open"],
                    reason: "app 0.1.0 speaks only v1",
                    status: .degraded
                ),
                daemon_version: "0.5.0-beta.1",
                events: [],
                features: [],
                heartbeat_ms: 15_000,
                max_frame: 4_194_304,
                protocol: "v2",
                server_time_ms: 1
            )
        )
        let model = DashboardViewModel(client: fake)
        await model.start(clientVersion: "0.1.0", socketPath: "/tmp/unused.sock")
        XCTAssertEqual(model.state, .degraded(reason: "app 0.1.0 speaks only v1"))
        await model.stop()
    }

    /// The M90 A1 debug JSON: the view model exposes the payload as
    /// pretty-printed JSON once connected.
    func testDebugJSONRendersThePayload() async throws {
        let fake = BraidClientFake()
        fake.seed(
            capabilities: SessionCapabilities(
                compatibility: nil,
                daemon_version: "0.5.0-beta.1",
                events: ["dashboard.updated"],
                features: [],
                heartbeat_ms: 15_000,
                max_frame: 4_194_304,
                protocol: "v2",
                server_time_ms: 1
            )
        )
        fake.seed(
            dashboard: DashboardPayload(projects: [sampleProject(name: "alpha")], sessions: nil)
        )
        let model = DashboardViewModel(client: fake)
        XCTAssertTrue(model.dashboardJSON.contains("// not connected"))
        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/unused.sock")
        let json = model.dashboardJSON
        XCTAssertTrue(json.contains("alpha"), "json: \(json)")
        XCTAssertTrue(json.contains("repo_name"), "json: \(json)")
    }
}
