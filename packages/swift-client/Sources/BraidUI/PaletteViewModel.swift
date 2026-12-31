// `PaletteViewModel.swift` — the live pipeline behind the palette window
// (M94 T1/T2, `docs/milestones/M94.md`).
//
// Drives one [`BraidSessionClient`] exactly like `CockpitViewModel` and
// `MenuBarViewModel` do (plus the M132 artifact read and the honest
// config read the `togglePause` copy needs), then projects every folded
// update through `PaletteStateDerivation` synchronously on the main
// actor — a feed delivery becomes the ranked results in the same turn,
// and the T4 < 30 ms first-result budget is the derivation cost
// (budget-pinned by `PaletteStateTests`).
//
// The T1 per-result actions ride the real daemon seams: `tab.focus` /
// `terminal.focus` (⏎ on a session), `repo.open` (editor/terminal),
// `repo.mute` (the 8 h window + the honest re-read) and
// `learning.correct` (pin, the M70 correction seam). The `>` commands
// split honestly: `togglePause` rides the v1 shim (M91) + read-back,
// `openCockpit`/`openSettings` route through `uiRoute` for the window to
// perform — never a silent fake (INV-15). Every executed action bumps
// the local frecency table (T1) and persists it through the injected
// store.
//
// T2/A2: `quickToggleLastTwo` composes the previous project's context
// switch — `repo.open` (editor) + `tab.focus` (browser) + the terminal
// raise (`terminal.focus`, or `repo.open(.terminal)` when no terminal
// session lives on the target) — with `quickToggleRaisesTerminal` the
// configurable knob.

import BraidClient
import Foundation
import SwiftUI

/// Drives one [`BraidSessionClient`] and publishes the palette state.
@MainActor
public final class PaletteViewModel: ObservableObject {
    /// The derived state the window renders; starts honestly disconnected
    /// with an empty result list.
    @Published public private(set) var state: PaletteState
    @Published public private(set) var connection: ConnectionState = .idle
    @Published public private(set) var lastError: String?
    /// The built-in command the window routes (`openCockpit`/
    /// `openSettings`); the view performs it and clears.
    @Published public private(set) var uiRoute: PaletteCommand?

    /// T1 type-to-search: the field's text; every edit re-derives.
    @Published public var searchText: String = "" {
        didSet {
            guard searchText != oldValue else { return }
            rederive()
        }
    }

    /// A2: whether the quick toggle also raises the terminal context
    /// (the configurable knob; the default matches the acceptance
    /// criterion — all three contexts switch together).
    public var quickToggleRaisesTerminal: Bool

    /// The epoch-ms provider (injected so tests are deterministic).
    private let nowMs: @Sendable () -> UInt64
    private let client: any BraidSessionClient
    private let recents: any PaletteRecentsStoring
    private var frecency: FrecencyTable
    private var paused = false
    private var feedTask: Task<Void, Never>?
    private var payload: DashboardPayload?
    private var artifacts: [ArtifactSummary] = []
    private var activeSocketPath: String?
    private var started = false

    public init(
        client: any BraidSessionClient,
        recents: any PaletteRecentsStoring = FileRecentsStore(),
        quickToggleRaisesTerminal: Bool = true,
        nowMs: @escaping @Sendable () -> UInt64 = {
            UInt64(Date().timeIntervalSince1970 * 1000)
        }
    ) {
        self.client = client
        self.recents = recents
        self.quickToggleRaisesTerminal = quickToggleRaisesTerminal
        self.nowMs = nowMs
        frecency = recents.load()
        state = PaletteStateDerivation.derive(
            payload: DashboardPayload(projects: [], sessions: nil),
            connection: .idle,
            nowMs: nowMs(),
            query: "",
            frecency: frecency,
            artifacts: [],
            paused: false
        )
    }

    deinit {
        feedTask?.cancel()
    }

    /// Opens the session, reads the catalogue and the honest pause flag,
    /// then keeps deriving until cancelled. Idempotent: the app starts
    /// the model at launch (the cached-open precedent, M93 A1) and the
    /// window's `.task` may call again harmlessly. An exhausted connect
    /// leaves the palette honestly disconnected (INV-15).
    public func start(clientVersion: String, socketPath: String) async {
        guard !started else { return }
        started = true
        activeSocketPath = socketPath
        connection = .connecting
        rederive()
        do {
            let capabilities = try await client.openSession(
                role: .app, component: "app", clientVersion: clientVersion
            )
            if let verdict = capabilities.compatibility, verdict.status != .ok {
                connection = .degraded(reason: verdict.reason)
            } else {
                connection = .live
            }
            rederive()
            // T1's artifact results read the M132 catalogue once per
            // session; a failed read leaves the palette honest (no
            // fabricated rows) instead of guessing.
            artifacts = (try? await client.listArtifacts(limit: UInt32(PaletteStateDerivation.sessionBudget))) ?? []
            let config = try? await client.getConfiguration()
            paused = config?.paused ?? false
            let updates = try await client.subscribeDashboard(includeSnapshot: true)
            var iterator = updates.makeAsyncIterator()
            if let first = await iterator.next() {
                apply(update: first)
            }
            feedTask = Task { [weak self] in
                while let update = await iterator.next() {
                    self?.apply(update: update)
                }
            }
            rederive()
        } catch {
            connection = .failed(PaletteViewModel.describe(error))
            lastError = PaletteViewModel.describe(error)
            rederive()
        }
    }

    /// Tears the session down (idempotent); the palette falls back to
    /// `.disconnected` honestly.
    public func stop() async {
        feedTask?.cancel()
        feedTask = nil
        await client.unsubscribeDashboard()
        await client.close()
        connection = .idle
        payload = nil
        started = false
        rederive()
    }

    // MARK: Selection (T1)

    /// Selects a result (mouse click or the list binding).
    public func select(_ id: String?) {
        rederive(selection: id)
    }

    /// Arrow-key navigation over the visible results (A2: full keyboard
    /// operability). The selection moves by position and rides the id —
    /// background updates reorder rows without moving it.
    public func moveUp() {
        moveSelection(offset: -1)
    }

    public func moveDown() {
        moveSelection(offset: 1)
    }

    private func moveSelection(offset: Int) {
        let results = state.results
        guard !results.isEmpty else { return }
        let current = state.selectionId
        let index = current.flatMap { id in results.firstIndex { $0.id == id } }
        let next = min(max((index ?? results.count) + offset, 0), results.count - 1)
        rederive(selection: results[next].id)
    }

    /// The view acknowledges a routed command.
    public func clearUIRoute() {
        uiRoute = nil
    }

    // MARK: Actions (T1)

    /// ⏎: runs the selected result's default action (or the honest
    /// "no action" note when the row has nothing to run — INV-15).
    public func runDefaultAction() async {
        guard let result = state.selectedResult else { return }
        guard let action = result.defaultAction else {
            lastError = "the selected result has no action"
            return
        }
        await run(result: result, actionId: action.id)
    }

    /// Runs one named action on the selected result (the view's
    /// per-action buttons).
    public func runAction(id: String) async {
        guard let result = state.selectedResult else { return }
        await run(result: result, actionId: id)
    }

    /// T2: the ⌥⇥-style quick toggle — switches the previous project's
    /// editor + browser + terminal context together (A2), bumps the
    /// target's frecency, and reports honestly when there is nothing to
    /// toggle to.
    public func quickToggleLastTwo() async {
        guard guardLive() else { return }
        guard let plan = state.quickToggle else {
            lastError = "no second workspace to toggle to"
            return
        }
        do {
            try await client.openRepo(path: plan.repoPath, target: .editor)
            if let tab = plan.browserTab, let browser = tab.browser,
                let windowId = tab.windowId, let tabId = tab.tabId {
                try await client.focusTab(
                    browser: browser, profileId: tab.profileId,
                    windowId: windowId, tabId: tabId
                )
            }
            if quickToggleRaisesTerminal {
                if let terminal = plan.terminal,
                    terminal.tty != nil || terminal.pid != nil || terminal.remoteHost != nil {
                    let outcome = try await client.focusTerminal(
                        tty: terminal.tty, pid: terminal.pid, remoteHost: terminal.remoteHost
                    )
                    // The honest M57 report: an app-level fallback is not
                    // a silent raise (INV-15).
                    if outcome.sessionTargeted == false {
                        lastError = "the terminal app was raised, not the session pane"
                        return
                    }
                } else {
                    try await client.openRepo(path: plan.repoPath, target: .terminal)
                }
            }
            bumpFrecency("repo:\(plan.repoName)")
            lastError = nil
        } catch {
            lastError = PaletteViewModel.describe(error)
        }
    }

    // MARK: Pipeline

    /// One folded update: keep the payload, re-derive synchronously.
    private func apply(update: DashboardUpdate) {
        payload = update.payload
        rederive()
    }

    /// The single derivation call every state change funnels through.
    /// The selection rides in by id, so background updates reorder
    /// results without moving the selection.
    private func rederive(selection override: String? = nil) {
        state = PaletteStateDerivation.derive(
            payload: payload ?? DashboardPayload(projects: [], sessions: nil),
            connection: connection,
            nowMs: nowMs(),
            query: searchText,
            frecency: frecency,
            artifacts: artifacts,
            paused: paused,
            selection: override ?? state.selectionId
        )
    }

    /// The honest action guard (INV-15): nothing dispatches while the
    /// session is down; the palette says so.
    private func guardLive() -> Bool {
        guard case .live = connection else {
            lastError = "not connected"
            return false
        }
        return true
    }

    /// One dispatched action: the built-in commands route locally, the
    /// data results ride the daemon seams. Success bumps the local
    /// frecency table (T1) and persists it.
    private func run(result: PaletteResult, actionId: String) async {
        if case let .command(command) = result.evidence, actionId == "run" {
            if command == .togglePause {
                await togglePause()
                if lastError == nil {
                    bumpFrecency(result.id)
                }
            } else {
                uiRoute = command
                bumpFrecency(result.id)
            }
            return
        }
        guard guardLive() else { return }
        do {
            switch result.evidence {
            case let .session(session, repoPath, repoName):
                try await dispatchSessionAction(
                    actionId, session: session, repoPath: repoPath, repoName: repoName
                )
            case let .repo(path, name):
                try await dispatchRepoAction(actionId, path: path, name: name)
            case let .artifact(_, artifactRepoPath):
                guard actionId == "editor" else {
                    throw BraidClientError.transport("no such action")
                }
                guard let repoPath = artifactRepoPath, !repoPath.isEmpty else {
                    lastError = "the artifact has no repository to open"
                    return
                }
                try await client.openRepo(path: repoPath, target: .editor)
            case .command:
                throw BraidClientError.transport("no such action")
            }
            bumpFrecency(result.id)
            lastError = nil
        } catch {
            lastError = PaletteViewModel.describe(error)
        }
    }

    /// Focuses one session through the seam its evidence names; an
    /// addressless session is an honest error, never a silent ok.
    private func dispatchSessionAction(
        _ actionId: String, session: CockpitSessionEvidence,
        repoPath: String, repoName: String
    ) async throws {
        switch actionId {
        case "focus":
            if let browser = session.browser, let windowId = session.windowId,
                let tabId = session.tabId {
                try await client.focusTab(
                    browser: browser, profileId: session.profileId,
                    windowId: windowId, tabId: tabId
                )
            } else if session.tty != nil || session.pid != nil || session.remoteHost != nil {
                let outcome = try await client.focusTerminal(
                    tty: session.tty, pid: session.pid, remoteHost: session.remoteHost
                )
                if outcome.sessionTargeted == false {
                    lastError = "the terminal app was raised, not the session pane"
                    return
                }
            } else {
                throw BraidClientError.transport("the session carries no focusable address")
            }
        case "editor":
            try await openRepoOrThrow(path: repoPath, target: .editor)
        case "terminal":
            try await openRepoOrThrow(path: repoPath, target: .terminal)
        case "mute":
            _ = try await client.muteRepo(name: repoName, durationMs: 8 * 60 * 60 * 1000)
            payload = try await client.getDashboard()
            rederive()
        case "pin":
            let applied = try await client.pinSession(
                platform: session.platform,
                conversationId: session.conversationId,
                repo: repoName
            )
            if !applied {
                lastError = "the pin correction was not applied"
                return
            }
        default:
            throw BraidClientError.transport("no such action")
        }
    }

    /// The repository actions: editor (⌘O parity), terminal (⌘T parity)
    /// and the 8 h mute window with the honest re-read (INV-15).
    private func dispatchRepoAction(_ actionId: String, path: String, name: String) async throws {
        switch actionId {
        case "editor":
            try await client.openRepo(path: path, target: .editor)
        case "terminal":
            try await client.openRepo(path: path, target: .terminal)
        case "mute":
            _ = try await client.muteRepo(name: name, durationMs: 8 * 60 * 60 * 1000)
            payload = try await client.getDashboard()
            rederive()
        default:
            throw BraidClientError.transport("no such action")
        }
    }

    private func openRepoOrThrow(path: String, target: RepoOpenTarget) async throws {
        guard !path.isEmpty else {
            throw BraidClientError.transport("the session has no repository to open")
        }
        try await client.openRepo(path: path, target: target)
    }

    /// The M92 T3 seam: the v1 shim line + the honest read-back — the
    /// palette's copy never trusts a local flip (INV-15).
    private func togglePause() async {
        do {
            guard case .live = connection else {
                lastError = "not connected"
                return
            }
            guard let socketPath = activeSocketPath else {
                lastError = "no socket path"
                return
            }
            try await client.setNotificationsPaused(!paused, socketPath: socketPath)
            let config = try await client.getConfiguration()
            paused = config.paused ?? false
            lastError = nil
            rederive()
        } catch {
            lastError = PaletteViewModel.describe(error)
        }
    }

    /// T1: the local selection log — bump the result key, persist, and
    /// re-rank so the recents reflect it immediately.
    private func bumpFrecency(_ key: String) {
        frecency.bump(key, atMs: nowMs())
        recents.save(frecency)
        rederive()
    }

    /// The version the app hands `start` (mirrors `ContextBraidApp`).
    public static let defaultClientVersion = BraidAppIdentity.version

    /// One-line error description for the honest failure surfaces.
    private static func describe(_ error: Error) -> String {
        if let clientError = error as? BraidClientError {
            return clientError.description
        }
        return "\(error)"
    }
}

/// The preview model over a scripted fake (M90 T4's preview rule): the
/// palette renders the exact results the view model will see.
public extension PaletteViewModel {
    /// A preview model with two live repos, a working tab and a command.
    static func preview() -> PaletteViewModel {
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
            dashboard: DashboardPayload(
                projects: [
                    ProjectWorkspace(
                        repo_name: "context-braid",
                        repo_path: "/Users/braid/context-braid",
                        tabs: [
                            TabContextPayload(
                                browser: "chrome",
                                window_id: 1,
                                tab_id: 2,
                                url: "https://claude.ai/chat/preview",
                                title: "Refactor the discovery engine",
                                context_snippet: "",
                                status: .working,
                                updated_at_ms: 1,
                                is_focused: true
                            )
                        ],
                        has_alert: false,
                        git_branch: "m94/palette"
                    ),
                    ProjectWorkspace(
                        repo_name: "dotfiles",
                        repo_path: "/Users/braid/dotfiles",
                        tabs: [],
                        has_alert: false,
                        git_branch: "main"
                    ),
                ],
                sessions: nil
            )
        )
        return PaletteViewModel(client: fake)
    }
}
