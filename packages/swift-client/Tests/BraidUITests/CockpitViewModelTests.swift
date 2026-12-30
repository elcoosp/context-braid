// `CockpitViewModelTests.swift` — the M93 T2/T3 live pipeline over the
// M90 T4 fake (`docs/milestones/M93.md`). The view model runs on the main
// actor against the scripted client: a feed delivery becomes the derived
// outline in the same turn, the selection survives reordering updates
// (A3), and every T2 keyboard action rides the client's recorded calls
// with the honest guard (INV-15). The real wire behavior of the actions
// is pinned separately in `BraidClientTests/CockpitWireTests.swift`.

import BraidClient
import XCTest

@testable import BraidUI

@MainActor
final class CockpitViewModelTests: XCTestCase {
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

    /// One live project with a working web tab (a focusable address).
    private func project(_ name: String, status: AgentStatus = .working) -> ProjectWorkspace {
        ProjectWorkspace(
            repo_name: name,
            repo_path: "/repos/\(name)",
            tabs: [
                TabContextPayload(
                    browser: "chrome",
                    window_id: 1,
                    tab_id: 2,
                    url: "https://claude.ai/chat/\(name)",
                    title: "Working on \(name)",
                    context_snippet: "",
                    status: status,
                    updated_at_ms: 1
                )
            ],
            has_alert: false,
            git_branch: "feat/\(name)"
        )
    }

    private func startedModel(
        _ fake: BraidClientFake,
        artifacts: [ArtifactSummary] = []
    ) async -> CockpitViewModel {
        fake.seed(capabilities: capabilities())
        if !artifacts.isEmpty {
            fake.seed(artifacts: artifacts)
        }
        let model = CockpitViewModel(client: fake)
        await model.start(clientVersion: CockpitViewModel.defaultClientVersion, socketPath: "/tmp/unused.sock")
        return model
    }

    func testLiveFeedDerivesTheOutline() async throws {
        let fake = BraidClientFake()
        fake.seed(dashboard: DashboardPayload(projects: [], sessions: nil))
        let model = await startedModel(fake)
        XCTAssertEqual(model.connection, .live)
        XCTAssertEqual(model.state.emptyState, .noRepos, "first run is honest")

        // T3: one folded update re-derives synchronously — no timer, no
        // manual refresh.
        fake.seed(dashboard: DashboardPayload(projects: [project("alpha")], sessions: nil))
        try await Task.sleep(nanoseconds: 50_000_000)
        XCTAssertEqual(model.state.emptyState, .populated)
        XCTAssertEqual(model.state.groups.map(\.repo), ["alpha"])
        XCTAssertTrue(
            fake.requests.contains("artifact.list"),
            "the M132 catalogue read rides the start (T1's ZIP/artifacts filters)"
        )
        XCTAssertEqual(fake.requests, ["session.open", "artifact.list", "dashboard.subscribe"])

        await model.stop()
        XCTAssertEqual(model.state.emptyState, .disconnected(nil), "stopping is honest")
        XCTAssertEqual(model.connection, .idle)
    }

    /// Start is idempotent: the app starts the model at launch (A1's
    /// cached open) and the window's `.task` calls again harmlessly.
    func testStartIsIdempotentForTheCachedOpen() async throws {
        let fake = BraidClientFake()
        fake.seed(dashboard: DashboardPayload(projects: [project("alpha")], sessions: nil))
        let model = await startedModel(fake)
        let requestCount = fake.requests.count

        await model.start(clientVersion: CockpitViewModel.defaultClientVersion, socketPath: "/tmp/unused.sock")
        XCTAssertEqual(fake.requests.count, requestCount, "the second start is a no-op")
        XCTAssertEqual(model.connection, .live)
    }

    /// A3: the selection survives a reordering background update.
    func testSelectionSurvivesReorderingUpdates() async throws {
        let fake = BraidClientFake()
        fake.seed(dashboard: DashboardPayload(projects: [project("alpha")], sessions: nil))
        let model = await startedModel(fake)
        let initial = try XCTUnwrap(model.state.selectionId)
        XCTAssertTrue(initial.contains("alpha"))

        // The reorder: beta lands before alpha in the next payload.
        fake.seed(dashboard: DashboardPayload(
            projects: [project("beta"), project("alpha")], sessions: nil
        ))
        try await Task.sleep(nanoseconds: 50_000_000)
        XCTAssertEqual(
            model.state.selectionId, initial,
            "A3: the id — not the index — is what persists"
        )
        XCTAssertTrue(
            model.state.selectedRow?.id.contains("alpha") ?? false,
            "the kept row is still the alpha session"
        )

        // Arrow navigation still moves the selection from the kept row.
        model.moveSelection(.moveDown)
        XCTAssertNotEqual(model.state.selectionId, initial)
    }

    // MARK: T2 — the keyboard actions ride the real seams

    func testFocusSendsTabFocusForWebSessions() async throws {
        let fake = BraidClientFake()
        fake.seed(dashboard: DashboardPayload(projects: [project("alpha")], sessions: nil))
        let model = await startedModel(fake)

        await model.focusSelection()
        let call = try XCTUnwrap(fake.focusCalls.first)
        XCTAssertEqual(call.browser, "chrome")
        XCTAssertEqual(call.windowId, 1)
        XCTAssertEqual(call.tabId, 2)
        XCTAssertNil(model.lastError)
    }

    func testTerminalActionRaisesTheSessionTerminal() async throws {
        let fake = BraidClientFake()
        var ttyProject = project("alpha")
        ttyProject.tabs[0].tty = "/dev/ttys001"
        fake.seed(dashboard: DashboardPayload(projects: [ttyProject], sessions: nil))
        let model = await startedModel(fake)

        await model.openInTerminal()
        let call = try XCTUnwrap(fake.terminalCalls.first)
        XCTAssertEqual(call.tty, "/dev/ttys001")
        XCTAssertNil(model.lastError)
    }

    /// The M57 honest report: an app-level fallback (no session raise) is
    /// surfaced, never silently swallowed (INV-15). M124 T1: the fallback
    /// note rides a non-blocking notice toast.
    func testTerminalFallbackSurfacesHonestly() async throws {
        let fake = BraidClientFake()
        var remoteProject = project("alpha")
        remoteProject.tabs[0].tty = nil
        // An SSH-forwarded session (M209) addresses by remote host; the
        // fake's scripted FocusReport answers sessionTargeted == false for
        // it — the daemon raised the app, not the session pane.
        remoteProject.tabs[0].remote_host = "build-host"
        fake.seed(dashboard: DashboardPayload(projects: [remoteProject], sessions: nil))
        let model = await startedModel(fake)

        await model.openInTerminal()
        XCTAssertEqual(fake.terminalCalls.first?.remoteHost, "build-host")
        let toast = try XCTUnwrap(model.toasts.toasts.first, "the fallback note toasts")
        XCTAssertEqual(toast.kind, .notice)
        XCTAssertEqual(toast.title, "Raised the terminal app, not the session pane")
    }

    func testEditorActionOpensTheOwningRepo() async throws {
        let fake = BraidClientFake()
        fake.seed(dashboard: DashboardPayload(projects: [project("alpha")], sessions: nil))
        let model = await startedModel(fake)

        await model.openInEditor()
        let call = try XCTUnwrap(fake.openCalls.first)
        XCTAssertEqual(call.path, "/repos/alpha")
        XCTAssertEqual(call.target, .editor)
        XCTAssertNil(model.lastError)
    }

    func testMuteTogglesAndReadsTheDashboardBack() async throws {
        let fake = BraidClientFake()
        fake.seed(dashboard: DashboardPayload(projects: [project("alpha")], sessions: nil))
        let model = await startedModel(fake)

        await model.toggleMuteSelection()
        let now = UInt64(Date().timeIntervalSince1970 * 1000)
        XCTAssertGreaterThanOrEqual(fake.mutes["alpha"] ?? 0, now + 8 * 60 * 60 * 1000 - 5_000)
        XCTAssertLessThanOrEqual(fake.mutes["alpha"] ?? 0, now + 8 * 60 * 60 * 1000 + 5_000)
        XCTAssertTrue(
            fake.requests.contains("dashboard.get"),
            "the honest read-back re-renders the daemon's mute state (INV-15)"
        )
        XCTAssertNil(model.lastError)
        // M124 T2: the read-back reconciled the optimistic flip — no
        // expectation lingers, the row renders the daemon's own state.
        XCTAssertTrue(model.state.rows.contains { $0.muted })
        // M124 T1: the outcome rides a non-blocking toast.
        XCTAssertEqual(model.toasts.toasts.first?.kind, .confirmed)
    }

    /// M124 T2: a refused mute rolls the optimistic flip back — the row
    /// renders unmuted again and the rollback toast carries what
    /// happened (never a silent local guess of the window, INV-15).
    func testRefusedMuteRollsBackOptimistically() async throws {
        let fake = BraidClientFake()
        fake.seed(dashboard: DashboardPayload(projects: [project("alpha")], sessions: nil))
        fake.seed(muteError: BraidClientError.transport("the daemon refused the mute"))
        let model = await startedModel(fake)

        await model.toggleMuteSelection()
        XCTAssertTrue(fake.mutes.isEmpty, "the refused write was never recorded")
        let row = try XCTUnwrap(model.state.rows.first { $0.kind == .session })
        XCTAssertFalse(row.muted, "the rollback undid the optimistic flip")
        let toast = try XCTUnwrap(model.toasts.toasts.first)
        XCTAssertEqual(toast.kind, .rolledBack)
        XCTAssertEqual(toast.detail, "transport failure: the daemon refused the mute")
    }

    func testPinSendsTheLearningCorrection() async throws {
        let fake = BraidClientFake()
        fake.seed(dashboard: DashboardPayload(projects: [project("alpha")], sessions: nil))
        let model = await startedModel(fake)

        await model.pinSelection()
        let call = try XCTUnwrap(fake.pinCalls.first)
        XCTAssertEqual(call.platform, "chrome")
        XCTAssertEqual(call.conversationId, "https://claude.ai/chat/alpha",
                       "the M39 identity with the documented URL fallback")
        XCTAssertEqual(call.repo, "alpha")
        XCTAssertNil(model.lastError)
        XCTAssertEqual(model.toasts.toasts.first?.kind, .confirmed, "M124 T1: the pin toasts")
    }

    /// Repo rows have no conversation to pin — the honest refusal says so
    /// (as a non-blocking toast, M124 T1).
    func testPinOnARepoRowRefusesHonestly() async throws {
        let fake = BraidClientFake()
        fake.seed(dashboard: DashboardPayload(projects: [project("alpha")], sessions: nil))
        let model = await startedModel(fake)
        model.select("repo:alpha")

        await model.pinSelection()
        XCTAssertTrue(fake.pinCalls.isEmpty, "no correction was fabricated")
        let toast = try XCTUnwrap(model.toasts.toasts.first)
        XCTAssertEqual(toast.kind, .failed)
        XCTAssertEqual(toast.title, "Select a session row to pin")
    }

    /// INV-15: nothing dispatches while the session is down; the cockpit
    /// says so instead of guessing — as a toast (M124 T1) and through
    /// `lastError`.
    func testActionsGuardTheHonestConnection() async throws {
        let fake = BraidClientFake()
        let model = CockpitViewModel(client: fake)
        await model.focusSelection()
        XCTAssertEqual(model.lastError, "not connected")
        await model.openInEditor()
        await model.openInTerminal()
        await model.toggleMuteSelection()
        await model.pinSelection()
        XCTAssertTrue(fake.requests.isEmpty, "no wire traffic while disconnected")
        XCTAssertEqual(
            model.toasts.toasts.first?.title, "Not connected",
            "every guarded action re-posts the honest toast"
        )
    }

    /// A failed action surfaces through `lastError`, never through local
    /// state changes (INV-15, the M92 toggle precedent).
    func testFailedActionSurfacesTheError() async throws {
        let fake = BraidClientFake()
        // No capabilities staged: the fake's openSession throws.
        let model = CockpitViewModel(client: fake)
        await model.start(clientVersion: CockpitViewModel.defaultClientVersion, socketPath: "/tmp/unused.sock")
        XCTAssertEqual(model.connection, .failed(BraidClientError.disconnected.description))
        XCTAssertEqual(model.state.emptyState, .disconnected(BraidClientError.disconnected.description))
        XCTAssertNotNil(model.lastError)
    }

    /// T1/T2: the filter chips and type-to-filter re-derive in place.
    func testFiltersAndSearchRederiveInPlace() async throws {
        let fake = BraidClientFake()
        fake.seed(dashboard: DashboardPayload(
            projects: [project("alpha"), project("beta", status: .idle)], sessions: nil
        ))
        let model = await startedModel(fake)
        XCTAssertEqual(model.state.groups.count, 2)

        model.toggleFilter(.working)
        XCTAssertEqual(model.state.groups.map(\.repo), ["alpha"], "the working chip prunes")
        model.toggleFilter(.working)
        XCTAssertEqual(model.state.groups.count, 2, "toggling off restores")

        model.searchText = "beta"
        XCTAssertEqual(model.state.groups.map(\.repo), ["beta"], "type-to-filter")
        model.searchText = ""
        XCTAssertEqual(model.state.groups.count, 2)
    }
}
