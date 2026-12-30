// `MenuBarViewModelTests.swift` — the M92 T3 live pipeline over the M90
// T4 fake (`docs/milestones/M92.md`). The view model runs on the main
// actor against the scripted client: a feed delivery becomes the derived
// state in the same turn, the pause toggle rides the client's recorded
// calls and re-reads the daemon's config (INV-15), and a dead session is
// honestly disconnected. The real wire behavior of the toggles is pinned
// separately in `BraidClientTests/ToggleWireTests.swift`.

import BraidClient
import XCTest

@testable import BraidUI

@MainActor
final class MenuBarViewModelTests: XCTestCase {
    /// The capabilities answer the fake stages (M23 handshake, ok verdict).
    private func capabilities() -> SessionCapabilities {
        SessionCapabilities(
            compatibility: nil,
            daemon_version: "0.5.0-beta.1",
            events: ["dashboard.updated"],
            features: [],
            heartbeat_ms: 15_000,
            max_frame: 4_194_304,
            protocol: "v2",
            server_time_ms: 1
        )
    }

    func testLiveFeedDerivesTheIconState() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(dashboard: DashboardPayload(projects: [], sessions: nil))
        let model = MenuBarViewModel(client: fake)
        XCTAssertEqual(model.state.iconState, .disconnected, "before start it is honest")

        await model.start(clientVersion: MenuBarViewModel.defaultClientVersion, socketPath: "/tmp/unused.sock")
        XCTAssertEqual(model.connection, .live)
        XCTAssertEqual(model.state.iconState, .idle, "an empty dashboard is idle")

        // T3: one folded update re-derives synchronously — no timer, no
        // manual refresh.
        fake.seed(
            dashboard: DashboardPayload(
                projects: [
                    ProjectWorkspace(
                        repo_name: "alpha",
                        repo_path: "/repos/alpha",
                        tabs: [
                            TabContextPayload(
                                browser: "chrome",
                                window_id: 1,
                                tab_id: 2,
                                url: "https://example.agent/chat",
                                title: "Refactor the feed",
                                context_snippet: "",
                                status: .working,
                                updated_at_ms: 1
                            )
                        ],
                        has_alert: false
                    )
                ],
                sessions: nil
            )
        )
        try await Task.sleep(nanoseconds: 50_000_000)
        XCTAssertEqual(model.state.iconState, .working, "the feed drives the icon")
        XCTAssertEqual(model.state.workingCount, 1)
        XCTAssertEqual(fake.requests, ["session.open", "config.get", "dashboard.subscribe", "inbox.list", "notify.subscribe"])

        await model.stop()
        XCTAssertEqual(model.state.iconState, .disconnected, "stopping is honest")
        XCTAssertEqual(model.connection, .idle)
    }

    func testFailedStartStaysDisconnected() async throws {
        // No capabilities staged: the fake's openSession throws.
        let fake = BraidClientFake()
        let model = MenuBarViewModel(client: fake)
        await model.start(clientVersion: MenuBarViewModel.defaultClientVersion, socketPath: "/tmp/unused.sock")
        XCTAssertEqual(model.connection, .failed(BraidClientError.disconnected.description))
        XCTAssertEqual(model.state.iconState, .disconnected)
        XCTAssertNotNil(model.lastError)
    }

    /// T2/T3: the pause toggle rides the v1 shim seam and the icon reads
    /// the daemon's flag back — never a local guess.
    func testPauseToggleReReadsTheDaemonFlag() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(dashboard: DashboardPayload(projects: [], sessions: nil))
        let model = MenuBarViewModel(client: fake)
        await model.start(clientVersion: MenuBarViewModel.defaultClientVersion, socketPath: "/tmp/unused.sock")
        XCTAssertEqual(model.state.paused, false)

        await model.togglePause()
        XCTAssertTrue(fake.requests.contains("update_config"), "the toggle line was sent")
        XCTAssertTrue(
            fake.requests.contains("config.get"),
            "the daemon's view is read back after the toggle"
        )
        XCTAssertEqual(model.state.paused, true, "the honest flipped state")
        XCTAssertEqual(model.state.iconState, .paused, "the pause gate wins the icon")

        await model.togglePause()
        XCTAssertEqual(model.state.paused, false)
        XCTAssertEqual(model.state.iconState, .idle)
    }

    /// T2: the per-workspace mute toggle arms an 8 h window over
    /// `repo.mute`.
    func testMuteToggleArmsTheWindow() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(dashboard: DashboardPayload(projects: [], sessions: nil))
        let model = MenuBarViewModel(client: fake)
        await model.start(clientVersion: MenuBarViewModel.defaultClientVersion, socketPath: "/tmp/unused.sock")

        let until = await model.setMuted("alpha", muted: true)
        let staged = try XCTUnwrap(until)
        XCTAssertGreaterThan(staged, 0, "the daemon answers the effective window")
        XCTAssertEqual(fake.mutes["alpha"], staged)

        let cleared = await model.setMuted("alpha", muted: false)
        XCTAssertEqual(try XCTUnwrap(cleared), 0, "duration_ms == 0 clears the window")
    }

    /// T4: flipping the density re-derives without a new session.
    func testDensityFlipRederivesInPlace() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        var idle = ProjectWorkspace(
            repo_name: "idle",
            repo_path: "/repos/idle",
            tabs: [],
            has_alert: false
        )
        idle.last_commit_msg = "chore: tidy"
        idle.last_commit_ts = 42
        fake.seed(dashboard: DashboardPayload(projects: [idle], sessions: nil))
        let model = MenuBarViewModel(client: fake)
        await model.start(clientVersion: MenuBarViewModel.defaultClientVersion, socketPath: "/tmp/unused.sock")

        XCTAssertTrue(model.state.recentRepos.isEmpty, "compact starts lean")
        model.density = .detailed
        XCTAssertEqual(model.state.recentRepos.map(\.repo), ["idle"], "detailed adds the section")
        model.density = .compact
        XCTAssertTrue(model.state.recentRepos.isEmpty, "back to compact")
    }
}
