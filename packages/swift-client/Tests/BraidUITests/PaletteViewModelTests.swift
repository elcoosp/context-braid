// `PaletteViewModelTests.swift` — the M94 live pipeline over the M90 T4
// fake (`docs/milestones/M94.md`). The view model runs on the main actor
// against the scripted client: every T1 per-result action and the T2/A2
// quick toggle ride the recorded client calls with the honest connection
// guard (INV-15), and the local frecency table survives across models
// through the injected store. The pure-core rules are pinned separately
// in `PaletteStateTests.swift`.

import BraidClient
import XCTest

@testable import BraidUI

@MainActor
final class PaletteViewModelTests: XCTestCase {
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
    private func project(_ name: String, tabId: Int64, lastCommitTs: Int64) -> ProjectWorkspace {
        ProjectWorkspace(
            repo_name: name,
            repo_path: "/repos/\(name)",
            tabs: [
                TabContextPayload(
                    browser: "chrome",
                    window_id: 1,
                    tab_id: tabId,
                    url: "https://claude.ai/chat/\(name)",
                    title: "Working on \(name)",
                    context_snippet: "",
                    status: .working,
                    updated_at_ms: 1_000,
                    conversation_id: "conv-\(name)"
                )
            ],
            has_alert: false,
            git_branch: "feat/\(name)",
            last_commit_ts: lastCommitTs
        )
    }

    private func artifact(id: String, name: String, repoPath: String?) -> ArtifactSummary {
        ArtifactSummary(
            id: id, name: name, kind: "archive", repoPath: repoPath,
            state: "received", verdict: "pending", createdAtMs: 1_000
        )
    }

    private func startedModel(
        _ fake: BraidClientFake,
        dashboard: DashboardPayload,
        artifacts: [ArtifactSummary] = [],
        recents: PaletteRecentsStoring = MemoryRecentsStore(),
        nowMs: @escaping @Sendable () -> UInt64 = { 5_000 }
    ) async -> PaletteViewModel {
        fake.seed(capabilities: capabilities())
        fake.seed(dashboard: dashboard)
        if !artifacts.isEmpty {
            fake.seed(artifacts: artifacts)
        }
        let model = PaletteViewModel(client: fake, recents: recents, nowMs: nowMs)
        await model.start(clientVersion: PaletteViewModel.defaultClientVersion, socketPath: "/tmp/unused.sock")
        return model
    }

    // MARK: The live pipeline

    func testLiveFeedDerivesThePalette() async throws {
        let fake = BraidClientFake()
        let dashboard = DashboardPayload(projects: [project("alpha", tabId: 1, lastCommitTs: 1_000)], sessions: nil)
        let model = await startedModel(fake, dashboard: dashboard)
        XCTAssertEqual(model.connection, .live)
        XCTAssertEqual(model.state.emptyState, .populated)
        XCTAssertTrue(model.state.results.contains { $0.id == "repo:alpha" })

        // The start reads the catalogue and the honest pause flag before
        // subscribing (the derivation needs both facts).
        XCTAssertEqual(
            fake.requests,
            ["session.open", "artifact.list", "config.get", "dashboard.subscribe"]
        )

        await model.stop()
        XCTAssertEqual(model.state.emptyState, .disconnected(nil), "stopping is honest")
        XCTAssertEqual(model.connection, .idle)
    }

    /// Start is idempotent: the app starts the palette at launch (the
    /// cached-open precedent, M93 A1) and the window's `.task` may call
    /// again harmlessly.
    func testStartIsIdempotent() async throws {
        let fake = BraidClientFake()
        let dashboard = DashboardPayload(projects: [project("alpha", tabId: 1, lastCommitTs: 1_000)], sessions: nil)
        let model = await startedModel(fake, dashboard: dashboard)
        let requestCount = fake.requests.count

        await model.start(clientVersion: PaletteViewModel.defaultClientVersion, socketPath: "/tmp/unused.sock")
        XCTAssertEqual(fake.requests.count, requestCount, "the second start is a no-op")
        XCTAssertEqual(model.connection, .live)
    }

    // MARK: T1 — the per-result actions ride the real verbs

    /// ⏎ on a session result focuses the browser tab (`tab.focus`, the
    /// M0 focus semantics), bumps the result's frecency and persists it.
    func testDefaultActionFocusesTheTabSession() async throws {
        let fake = BraidClientFake()
        let store = MemoryRecentsStore()
        let dashboard = DashboardPayload(projects: [project("alpha", tabId: 7, lastCommitTs: 1_000)], sessions: nil)
        let model = await startedModel(fake, dashboard: dashboard, recents: store)

        model.select("session:alpha:1:7")
        await model.runDefaultAction()

        let focus = try XCTUnwrap(fake.focusCalls.first)
        XCTAssertEqual(focus.browser, "chrome")
        XCTAssertEqual(focus.windowId, 1)
        XCTAssertEqual(focus.tabId, 7)
        XCTAssertNil(model.lastError)
        XCTAssertEqual(
            store.table.entries.first?.key, "session:alpha:1:7",
            "the selection lands in the local frecency table"
        )
    }

    /// ⏎ on a repo result opens it in the favorite editor (`repo.open`,
    /// the M66 T3 seam the daemon validates).
    func testDefaultActionOpensTheRepoInEditor() async throws {
        let fake = BraidClientFake()
        let dashboard = DashboardPayload(projects: [project("alpha", tabId: 1, lastCommitTs: 1_000)], sessions: nil)
        let model = await startedModel(fake, dashboard: dashboard)

        model.select("repo:alpha")
        await model.runDefaultAction()

        let open = try XCTUnwrap(fake.openCalls.first)
        XCTAssertEqual(open.path, "/repos/alpha")
        XCTAssertEqual(open.target, .editor)
        XCTAssertNil(model.lastError)
    }

    /// The non-default actions: terminal (⌘T parity), editor from a
    /// session row, mute (the 8 h window + the honest re-read, INV-15)
    /// and pin (the M70 correction seam).
    func testSecondaryActionsRideTheirVerbs() async throws {
        let fake = BraidClientFake()
        let dashboard = DashboardPayload(projects: [project("alpha", tabId: 1, lastCommitTs: 1_000)], sessions: nil)
        let model = await startedModel(fake, dashboard: dashboard)

        model.select("repo:alpha")
        await model.runAction(id: "terminal")
        let terminal = try XCTUnwrap(fake.openCalls.last)
        XCTAssertEqual(terminal.target, .terminal)
        XCTAssertEqual(terminal.path, "/repos/alpha")

        model.select("session:alpha:1:1")
        await model.runAction(id: "editor")
        let editor = try XCTUnwrap(fake.openCalls.last)
        XCTAssertEqual(editor.target, .editor)
        XCTAssertEqual(editor.path, "/repos/alpha", "the session opens its owning repository")

        model.select("repo:alpha")
        await model.runAction(id: "mute")
        let now = UInt64(Date().timeIntervalSince1970 * 1000)
        XCTAssertGreaterThanOrEqual(fake.mutes["alpha"] ?? 0, now + 8 * 60 * 60 * 1000 - 5_000)
        XCTAssertLessThanOrEqual(fake.mutes["alpha"] ?? 0, now + 8 * 60 * 60 * 1000 + 5_000)
        XCTAssertTrue(fake.requests.contains("repo.mute"))
        XCTAssertTrue(fake.requests.contains("dashboard.get"), "the mute re-reads the daemon state")

        model.select("session:alpha:1:1")
        await model.runAction(id: "pin")
        let pin = try XCTUnwrap(fake.pinCalls.first)
        XCTAssertEqual(pin.platform, "chrome")
        XCTAssertEqual(pin.conversationId, "conv-alpha")
        XCTAssertEqual(pin.repo, "alpha")
    }

    /// An artifact without an owning repository has nothing to open —
    /// the honest error instead of a silent ok (INV-15).
    func testUnassignedArtifactReportsHonestly() async throws {
        let fake = BraidClientFake()
        let dashboard = DashboardPayload(projects: [project("alpha", tabId: 1, lastCommitTs: 1_000)], sessions: nil)
        let model = await startedModel(
            fake, dashboard: dashboard,
            artifacts: [artifact(id: "art-loose", name: "scratch.zip", repoPath: nil)]
        )

        model.select("artifact:art-loose")
        await model.runDefaultAction()
        XCTAssertNotNil(model.lastError, "no repository — the palette says so")
        XCTAssertTrue(fake.openCalls.isEmpty)
    }

    // MARK: The built-in commands

    /// The UI commands route through `uiRoute` (the view performs the
    /// window open); the pause command rides the v1 shim + the honest
    /// read-back (the M92 T3 seam).
    func testCommandsRouteAndPauseHonestly() async throws {
        let fake = BraidClientFake()
        let dashboard = DashboardPayload(projects: [project("alpha", tabId: 1, lastCommitTs: 1_000)], sessions: nil)
        let model = await startedModel(fake, dashboard: dashboard)

        model.select("action:openCockpit")
        await model.runDefaultAction()
        XCTAssertEqual(model.uiRoute, .openCockpit)
        model.clearUIRoute()
        XCTAssertNil(model.uiRoute)

        model.select("action:togglePause")
        await model.runDefaultAction()
        XCTAssertTrue(fake.requests.contains("update_config"))
        let pause = try XCTUnwrap(model.state.results.first { $0.id == "action:togglePause" })
        XCTAssertEqual(pause.title, "Resume ContextBraid", "the honest read-back flips the copy")
    }

    // MARK: The honest connection guard (INV-15)

    func testActionsRequireTheLiveSession() async throws {
        let fake = BraidClientFake()
        let model = PaletteViewModel(client: fake)

        // Disconnected, the palette has no results to act on.
        await model.runDefaultAction()
        XCTAssertNil(model.lastError, "no results — nothing to act on")
        XCTAssertTrue(fake.requests.isEmpty, "nothing dispatches while disconnected")

        // The toggle guards the live session explicitly (INV-15).
        await model.quickToggleLastTwo()
        XCTAssertEqual(model.lastError, "not connected")
        XCTAssertTrue(fake.requests.isEmpty)
    }

    // MARK: T2 — the quick toggle composes the context switch (A2)

    func testQuickToggleSwitchesEditorBrowserAndTerminal() async throws {
        let fake = BraidClientFake()
        let focused = ProjectWorkspace(
            repo_name: "alpha",
            repo_path: "/repos/alpha",
            tabs: [
                TabContextPayload(
                    browser: "chrome", window_id: 1, tab_id: 1,
                    url: "https://claude.ai/chat/alpha", title: "alpha agent",
                    context_snippet: "", status: .working, updated_at_ms: 1_000,
                    is_focused: true
                )
            ],
            has_alert: false,
            last_commit_ts: 9_000
        )
        let previous = ProjectWorkspace(
            repo_name: "beta",
            repo_path: "/repos/beta",
            tabs: [
                TabContextPayload(
                    browser: "chrome", window_id: 2, tab_id: 2,
                    url: "https://claude.ai/chat/beta", title: "beta agent",
                    context_snippet: "", status: .working, updated_at_ms: 2_000,
                    tty: "/dev/ttys004"
                )
            ],
            has_alert: false,
            last_commit_ts: 8_000
        )
        let model = await startedModel(
            fake, dashboard: DashboardPayload(projects: [focused, previous], sessions: nil)
        )

        await model.quickToggleLastTwo()

        let editor = try XCTUnwrap(fake.openCalls.first)
        XCTAssertEqual(editor.path, "/repos/beta")
        XCTAssertEqual(editor.target, .editor, "A2: the editor context switches")
        let browser = try XCTUnwrap(fake.focusCalls.first)
        XCTAssertEqual(browser.tabId, 2, "A2: the browser context switches")
        let terminal = try XCTUnwrap(fake.terminalCalls.first)
        XCTAssertEqual(terminal.tty, "/dev/ttys004", "A2: the terminal context switches")
        XCTAssertNil(model.lastError)
    }

    /// A2 "(configurable)": the terminal raise is the injected option —
    /// off, the toggle switches editor + browser only.
    func testQuickToggleTerminalRaiseIsConfigurable() async throws {
        let fake = BraidClientFake()
        let focused = ProjectWorkspace(
            repo_name: "alpha",
            repo_path: "/repos/alpha",
            tabs: [
                TabContextPayload(
                    browser: "chrome", window_id: 1, tab_id: 1,
                    url: "https://claude.ai/chat/alpha", title: "alpha agent",
                    context_snippet: "", status: .working, updated_at_ms: 1_000,
                    is_focused: true
                )
            ],
            has_alert: false,
            last_commit_ts: 9_000
        )
        let previous = ProjectWorkspace(
            repo_name: "beta",
            repo_path: "/repos/beta",
            tabs: [
                TabContextPayload(
                    browser: "chrome", window_id: 2, tab_id: 2,
                    url: "https://claude.ai/chat/beta", title: "beta agent",
                    context_snippet: "", status: .working, updated_at_ms: 2_000,
                    tty: "/dev/ttys004"
                )
            ],
            has_alert: false,
            last_commit_ts: 8_000
        )
        let model = PaletteViewModel(
            client: fake, recents: MemoryRecentsStore(), quickToggleRaisesTerminal: false
        )
        fake.seed(capabilities: capabilities())
        fake.seed(dashboard: DashboardPayload(projects: [focused, previous], sessions: nil))
        await model.start(clientVersion: PaletteViewModel.defaultClientVersion, socketPath: "/tmp/unused.sock")

        await model.quickToggleLastTwo()

        XCTAssertEqual(fake.openCalls.count, 1, "only the editor opens")
        XCTAssertEqual(fake.openCalls.first?.target, .editor)
        XCTAssertEqual(fake.focusCalls.count, 1, "the browser still switches")
        XCTAssertTrue(fake.terminalCalls.isEmpty, "the configurable terminal raise is off")
    }

    /// With no live terminal session on the target repo, the toggle
    /// opens the repository terminal through `repo.open` instead (the
    /// cockpit ⌘T fallback).
    func testQuickToggleOpensTheRepoTerminalWithoutATerminalSession() async throws {
        let fake = BraidClientFake()
        let focused = ProjectWorkspace(
            repo_name: "alpha",
            repo_path: "/repos/alpha",
            tabs: [
                TabContextPayload(
                    browser: "chrome", window_id: 1, tab_id: 1,
                    url: "https://claude.ai/chat/alpha", title: "alpha agent",
                    context_snippet: "", status: .working, updated_at_ms: 1_000,
                    is_focused: true
                )
            ],
            has_alert: false,
            last_commit_ts: 9_000
        )
        let previous = ProjectWorkspace(
            repo_name: "beta",
            repo_path: "/repos/beta",
            tabs: [
                TabContextPayload(
                    browser: "chrome", window_id: 2, tab_id: 2,
                    url: "https://claude.ai/chat/beta", title: "beta agent",
                    context_snippet: "", status: .working, updated_at_ms: 2_000
                )
            ],
            has_alert: false,
            last_commit_ts: 8_000
        )
        let model = await startedModel(
            fake, dashboard: DashboardPayload(projects: [focused, previous], sessions: nil)
        )

        await model.quickToggleLastTwo()

        let targets = fake.openCalls.map(\.target)
        XCTAssertEqual(targets, [.editor, .terminal], "the repo terminal is the fallback context")
        XCTAssertTrue(fake.terminalCalls.isEmpty)
    }

    /// Fewer than two workspaces → the honest error, never a no-op that
    /// looks like a toggle (INV-15).
    func testQuickToggleWithoutASecondWorkspaceReportsHonestly() async throws {
        let fake = BraidClientFake()
        let model = await startedModel(
            fake, dashboard: DashboardPayload(projects: [project("alpha", tabId: 1, lastCommitTs: 1_000)], sessions: nil)
        )

        await model.quickToggleLastTwo()
        XCTAssertEqual(model.lastError, "no second workspace to toggle to")
        XCTAssertTrue(fake.openCalls.isEmpty)
    }

    // MARK: T1 — the local recency store

    /// The frecency table persists: one model's selections rank first in
    /// a fresh model over the same store (the "local" of T1).
    func testFrecencyPersistsAcrossModels() async throws {
        let url = FileManager.default.temporaryDirectory
            .appendingPathComponent("palette-recents-\(UUID().uuidString).json")
        defer { try? FileManager.default.removeItem(at: url) }
        let store = FileRecentsStore(url: url)

        let fake = BraidClientFake()
        let dashboard = DashboardPayload(projects: [project("alpha", tabId: 1, lastCommitTs: 1_000)], sessions: nil)
        let first = await startedModel(fake, dashboard: dashboard, recents: store)
        first.select("repo:alpha")
        await first.runDefaultAction()
        await first.stop()

        let secondFake = BraidClientFake()
        let second = await startedModel(secondFake, dashboard: dashboard, recents: store)
        XCTAssertEqual(
            second.state.results.first?.id, "repo:alpha",
            "the persisted selection leads the fresh palette's recents"
        )
    }
}

/// The in-memory store the view-model tests inject (deterministic, no
/// I/O — the fake-clock rule's persistence twin).
final class MemoryRecentsStore: PaletteRecentsStoring, @unchecked Sendable {
    private(set) var table = FrecencyTable()

    func load() -> FrecencyTable {
        table
    }

    func save(_ table: FrecencyTable) {
        self.table = table
    }
}
