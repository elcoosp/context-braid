// `CockpitViewModel.swift` — the live pipeline behind the cockpit window
// (M93 T1–T3, `docs/milestones/M93.md`).
//
// Drives one [`BraidSessionClient`] exactly like `DashboardViewModel` and
// `MenuBarViewModel` do, plus the M132 artifact read the filters need,
// then projects every folded update through `CockpitStateDerivation`
// synchronously on the main actor: a feed delivery becomes the derived
// outline in the same turn — the T3 "diffed updates without flicker"
// answer is the value-stable derivation (INV-04) plus SwiftUI's list
// diffing over stable row ids, and the A1 < 100 ms open budget is the
// derivation cost (budget-pinned by `CockpitStateTests`).
//
// The T2 keyboard actions ride the real daemon seams: `tab.focus` (⏎ on a
// web session), `terminal.focus` (⌘T on a terminal-backed session),
// `repo.open` (⌘O editor), `repo.mute` (⌘M) and `learning.correct` (⌘P
// pin, the M70 correction seam with the M105 pin parity). Every action
// guards the honest connection state and surfaces failures through
// `lastError` instead of flipping local state (INV-15).
//
// A1: the model starts at app launch (the menu-bar precedent) so the
// window opens onto an already-folded dashboard — opening shows data
// without waiting for a fresh subscribe round trip.

import BraidClient
import Foundation
import SwiftUI

/// Drives one [`BraidSessionClient`] and publishes the cockpit state.
@MainActor
public final class CockpitViewModel: ObservableObject {
    /// The derived state the window renders; starts honestly disconnected
    /// with an empty dashboard.
    @Published public private(set) var state: CockpitState
    @Published public private(set) var connection: ConnectionState = .idle
    @Published public private(set) var lastError: String?

    /// M124 T1: the non-blocking toast queue the window renders at its
    /// bottom edge — action feedback never blocks or takes focus.
    public let toasts = ToastCenter()

    /// M124 T3: the interaction-latency recorder (input → applied state,
    /// p95 against the A1 budgets in `motion.latencyBudgets`).
    public let latency = InteractionLatency()

    /// M124 T2: the optimistic mute expectations pending the daemon's
    /// read-back, keyed by repo name (`0` = optimistically unmuted). The
    /// overlay is the Raycast `OptimisticOverlay` pattern (M102 T2) on
    /// the native side: the outline flips immediately, then reconciles
    /// with the fresh dashboard; a failure rolls the row back.
    private var optimisticMutes: [String: UInt64] = [:]

    /// T2 type-to-filter: the search field's text; every edit re-derives.
    @Published public var searchText: String = "" {
        didSet {
            guard searchText != oldValue else { return }
            rederive()
        }
    }

    /// The active T1 filter chips (they intersect; `toggleFilter` flips
    /// one and re-derives — the chips render from `activeFilters`).
    private var filters: Set<CockpitFilter> = []

    /// The epoch-ms provider (injected so tests are deterministic).
    private let nowMs: @Sendable () -> UInt64
    private let client: any BraidSessionClient
    private var feedTask: Task<Void, Never>?
    private var payload: DashboardPayload?
    private var artifacts: [ArtifactSummary] = []
    private var activeSocketPath: String?
    private var started = false

    public init(
        client: any BraidSessionClient,
        nowMs: @escaping @Sendable () -> UInt64 = {
            UInt64(Date().timeIntervalSince1970 * 1000)
        }
    ) {
        self.client = client
        self.nowMs = nowMs
        state = CockpitStateDerivation.derive(
            payload: DashboardPayload(projects: [], sessions: nil),
            connection: .idle,
            nowMs: nowMs(),
            search: "",
            filters: [],
            selection: nil,
            artifacts: []
        )
    }

    deinit {
        feedTask?.cancel()
    }

    /// Opens the session, subscribes and reads the artifact catalogue,
    /// then keeps deriving until cancelled. Idempotent: the app starts the
    /// model at launch (A1's cached open) and the window's `.task` may
    /// call again harmlessly. An exhausted connect leaves the cockpit
    /// honestly disconnected (INV-15).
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
            // T1's ZIP/artifacts filters read the M132 catalogue once per
            // session; a failed read leaves the filters honest (zero
            // counts) instead of fabricating rows.
            artifacts = (try? await client.listArtifacts(limit: UInt32(CockpitStateDerivation.sessionBudget))) ?? []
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
            connection = .failed(CockpitViewModel.describe(error))
            lastError = CockpitViewModel.describe(error)
            rederive()
        }
    }

    /// Tears the session down (idempotent); the cockpit falls back to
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

    // MARK: Filters + selection (T1/T2/T3)

    /// Toggles one filter chip and re-derives (the chips intersect).
    /// M124 T3: a list-shaping input, measured against the A1
    /// list-navigation budget.
    public func toggleFilter(_ filter: CockpitFilter) {
        latency.begin(.listNavigation)
        defer { latency.end(.listNavigation) }
        if filters.contains(filter) {
            filters.remove(filter)
        } else {
            filters.insert(filter)
        }
        rederive()
    }

    /// The current active filters (the chips render from it).
    public var activeFilters: Set<CockpitFilter> { filters }

    /// Selects a row (mouse click or the outline binding); measured as
    /// list navigation (M124 T3/A1).
    public func select(_ rowId: String?) {
        latency.begin(.listNavigation)
        defer { latency.end(.listNavigation) }
        rederive(selection: rowId)
    }

    /// T2: arrow-key navigation over the flat outline (A2: full keyboard
    /// operability). The selection moves by position in the *visible*
    /// rows; A3 keeps it stable across reordering updates because the id
    /// — not the index — is what the state carries. M124 T3: measured
    /// against the A1 list-navigation budget.
    public func moveSelection(_ direction: CockpitBinding) {
        latency.begin(.listNavigation)
        defer { latency.end(.listNavigation) }
        let rows = state.rows
        guard !rows.isEmpty else { return }
        let current = state.selectionId
        let index = current.flatMap { id in rows.firstIndex { $0.id == id } }
        let next: Int
        switch direction {
        case .moveUp:
            next = max((index ?? rows.count) - 1, 0)
        case .moveDown:
            next = min((index ?? -1) + 1, rows.count - 1)
        default:
            return
        }
        rederive(selection: rows[next].id)
    }

    // MARK: Actions (T2)

    /// ⏎: focuses the selected row — a web/editor session through
    /// `tab.focus`, a terminal-backed session through `terminal.focus`, a
    /// repo/worktree row through `repo.open` in the editor. M124 T1/T3:
    /// the outcome rides a non-blocking toast and the span is measured
    /// against the A1 action budget.
    public func focusSelection() async {
        guard guardLive(), let row = state.selectedRow else { return }
        latency.begin(.action)
        do {
            switch row.kind {
            case .repo, .worktree:
                try await client.openRepo(path: owningPath(row), target: .editor)
                toasts.post(kind: .confirmed, title: "Opened the repository")
            case .session:
                try await focusSession(row)
                toasts.post(kind: .confirmed, title: "Focused the session tab")
            }
            lastError = nil
        } catch {
            toasts.post(
                kind: .failed, title: "Could not focus the row",
                detail: CockpitViewModel.describe(error)
            )
        }
        latency.end(.action)
    }

    /// ⌘O: opens the selected row's repository in the favorite editor
    /// through `repo.open` (the daemon validates the path, M66 T3).
    public func openInEditor() async {
        guard guardLive(), let row = state.selectedRow else { return }
        latency.begin(.action)
        do {
            try await client.openRepo(path: owningPath(row), target: .editor)
            lastError = nil
            toasts.post(kind: .confirmed, title: "Opened the repository in the editor")
        } catch {
            toasts.post(
                kind: .failed, title: "Could not open the repository",
                detail: CockpitViewModel.describe(error)
            )
        }
        latency.end(.action)
    }

    /// ⌘T: raises the selected session's terminal through
    /// `terminal.focus` (tty/pid/remote-host address, M57); rows without
    /// a terminal address open the repository in a terminal through
    /// `repo.open` instead. The honest M57 report — an app-level fallback
    /// is not a silent raise (INV-15) — surfaces as a non-blocking
    /// notice toast (M124 T1).
    public func openInTerminal() async {
        guard guardLive(), let row = state.selectedRow else { return }
        latency.begin(.action)
        do {
            if let session = row.session, session.tty != nil || session.pid != nil
                || session.remoteHost != nil {
                let outcome = try await client.focusTerminal(
                    tty: session.tty, pid: session.pid, remoteHost: session.remoteHost
                )
                if outcome.sessionTargeted == false {
                    toasts.post(
                        kind: .notice,
                        title: "Raised the terminal app, not the session pane"
                    )
                    latency.end(.action)
                    return
                }
                toasts.post(kind: .confirmed, title: "Focused the session terminal")
            } else {
                try await client.openRepo(path: owningPath(row), target: .terminal)
                toasts.post(kind: .confirmed, title: "Opened the repository in a terminal")
            }
            lastError = nil
        } catch {
            toasts.post(
                kind: .failed, title: "Could not raise the terminal",
                detail: CockpitViewModel.describe(error)
            )
        }
        latency.end(.action)
    }

    /// ⌘M: toggles the 8 h mute window (or clears it) on the selected
    /// row's repository through `repo.mute`. M124 T2: the flip renders
    /// optimistically (the row's muted badge turns on in the same turn),
    /// then reconciles with the daemon's honest read-back; a refusal
    /// rolls the row back and says so — the rollback toast is the visual,
    /// never a silent local guess of the window (INV-15).
    public func toggleMuteSelection() async {
        guard guardLive(), let row = state.selectedRow else { return }
        let repo = owningRepo(row)
        let muted = !row.muted
        let durationMs: UInt64 = muted ? 8 * 60 * 60 * 1000 : 0
        optimisticMutes[repo] = muted ? nowMs() + durationMs : 0
        rederive()
        latency.begin(.action)
        do {
            _ = try await client.muteRepo(name: repo, durationMs: durationMs)
            payload = try await client.getDashboard()
            optimisticMutes[repo] = nil
            lastError = nil
            rederive()
            toasts.post(
                kind: .confirmed,
                title: muted ? "Muted \(repo) for 8 hours" : "Unmuted \(repo)"
            )
        } catch {
            // T2's rollback visual: the optimistic flip is undone and the
            // toast carries what happened.
            optimisticMutes[repo] = nil
            rederive()
            toasts.post(
                kind: .rolledBack,
                title: muted ? "Mute rolled back — the daemon refused it" : "Unmute rolled back — the daemon refused it",
                detail: CockpitViewModel.describe(error)
            )
        }
        latency.end(.action)
    }

    /// ⌘P: pins the selected session to its repository through
    /// `learning.correct` (the M70 correction seam, M105 pin parity) —
    /// the M39 conversation identity with the URL fallback the pin-tab
    /// command documents. Repo rows have no conversation to pin. M124
    /// T1: the outcome rides a toast; there is no local row state to
    /// flip optimistically (the pin lives in the daemon's learning
    /// store), so the honest sequencing is dispatch → toast.
    public func pinSelection() async {
        guard guardLive(), let row = state.selectedRow else { return }
        guard let session = row.session else {
            toasts.post(kind: .failed, title: "Select a session row to pin")
            return
        }
        latency.begin(.action)
        do {
            let applied = try await client.pinSession(
                platform: session.platform,
                conversationId: session.conversationId,
                repo: owningRepo(row)
            )
            if applied {
                lastError = nil
                toasts.post(kind: .confirmed, title: "Pinned to \(owningRepo(row))")
            } else {
                toasts.post(
                    kind: .failed, title: "The pin correction was not applied"
                )
            }
        } catch {
            toasts.post(
                kind: .failed, title: "Pin failed",
                detail: CockpitViewModel.describe(error)
            )
        }
        latency.end(.action)
    }

    // MARK: Pipeline

    /// One folded update: keep the payload, re-derive synchronously (T3).
    private func apply(update: DashboardUpdate) {
        payload = update.payload
        rederive()
    }

    /// The single derivation call every state change funnels through. The
    /// current selection rides in by id, so background updates reorder
    /// rows without moving the selection (A3).
    private func rederive(selection override: String? = nil) {
        state = CockpitStateDerivation.derive(
            payload: overlaidPayload(),
            connection: connection,
            nowMs: nowMs(),
            search: searchText,
            filters: filters,
            selection: override ?? state.selectionId,
            artifacts: artifacts
        )
    }

    /// The payload with the M124 optimistic mute expectations applied
    /// (T2). With no pending expectation the input rides through
    /// untouched, so the idle derivation stays value-identical (INV-04).
    private func overlaidPayload() -> DashboardPayload {
        guard !optimisticMutes.isEmpty else {
            return payload ?? DashboardPayload(projects: [], sessions: nil)
        }
        var base = payload ?? DashboardPayload(projects: [], sessions: nil)
        base.projects = base.projects.map { project in
            guard let until = optimisticMutes[project.repo_name] else { return project }
            var overlaid = project
            overlaid.muted_until_ms = until
            return overlaid
        }
        return base
    }

    /// The honest action guard (INV-15): nothing dispatches while the
    /// session is down; the cockpit says so — as a toast now (M124 T1),
    /// non-blocking, and through `lastError` for the caption readers.
    private func guardLive() -> Bool {
        guard case .live = connection else {
            lastError = "not connected"
            toasts.post(
                kind: .failed, title: "Not connected",
                detail: "Start the daemon (`braid daemon start`) and reopen the cockpit."
            )
            return false
        }
        return true
    }

    /// Focuses one session row through the seam its evidence names; an
    /// addressless session is an honest error, never a silent ok.
    private func focusSession(_ row: CockpitRow) async throws {
        guard let session = row.session else { return }
        if let browser = session.browser, let windowId = session.windowId,
            let tabId = session.tabId {
            try await client.focusTab(
                browser: browser, profileId: session.profileId,
                windowId: windowId, tabId: tabId
            )
        } else if session.tty != nil || session.pid != nil || session.remoteHost != nil {
            _ = try await client.focusTerminal(
                tty: session.tty, pid: session.pid, remoteHost: session.remoteHost
            )
        } else {
            throw BraidClientError.transport("the session carries no focusable address")
        }
    }

    /// The repository path the row's actions address (the worktree path
    /// for worktree rows, the owning repo path otherwise).
    private func owningPath(_ row: CockpitRow) -> String {
        if row.kind == .worktree, row.id.hasPrefix("worktree:") {
            return String(row.id.dropFirst("worktree:".count))
        }
        return state.groups.first { group in
            group.id == row.id || group.rows.contains { $0.id == row.id }
        }?.path ?? ""
    }

    /// The repository name the row's mute/pin actions address.
    private func owningRepo(_ row: CockpitRow) -> String {
        state.groups.first { group in
            group.id == row.id || group.rows.contains { $0.id == row.id }
        }?.repo ?? ""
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
/// cockpit renders the exact dashboard the view model will see.
public extension CockpitViewModel {
    /// A preview model with one live repo, a worktree and a working tab.
    static func preview() -> CockpitViewModel {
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
                                updated_at_ms: 1
                            )
                        ],
                        has_alert: false,
                        git_branch: "m93/cockpit-popover",
                        dirty_files: 3,
                        favorite_editor: "zed"
                    )
                ],
                sessions: nil
            )
        )
        return CockpitViewModel(client: fake)
    }
}
