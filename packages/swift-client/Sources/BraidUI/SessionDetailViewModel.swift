// `SessionDetailViewModel.swift` — the live pipeline behind the session
// detail view (M95 T1/T2/T3, `docs/milestones/M95.md`).
//
// Drives one [`BraidSessionClient`] exactly like `CockpitViewModel` and
// `PaletteViewModel` do, then projects every folded update through
// `SessionDetailDerivation` synchronously on the main actor (A1: the
// detail renders from the folded subscription + one-shot detail reads —
// never a polling loop).
//
// The T1 detail data rides two one-shot reads per selection (the honest
// "load on open" pattern, no polling): the `session.timeline` page (M95
// T1) and the M132 artifact page. The dashboard feed drives everything
// else (the workspace cards, the session summary).
//
// The T2 actions dispatch through the real daemon seams: `tab.focus` /
// `terminal.focus` (focus), `repo.open` (editor/terminal), `worktree.create`
// (M68), `artifact.apply` (the M140 pipeline, dry-run first — INV-12),
// `repo.mute` (the 8 h window + honest read-back) and `session.archive`
// (M72 T4). `copyPack` renders the M145 pack through `pack.build`; the
// view places the text on the pasteboard (the AppKit edge the core owns
// none of).

import BraidClient
import Foundation
import SwiftUI

/// The routed copy payload: the view places `text` on the pasteboard and
/// clears (the `uiRoute` pattern — never a silent fake, INV-15).
public struct SessionDetailCopyRoute: Equatable, Sendable {
    /// The pack text to copy.
    public let text: String
    /// The provenance hash the confirmation shows.
    public let sha256: String
}

/// Drives one [`BraidSessionClient`] and publishes the detail state.
@MainActor
public final class SessionDetailViewModel: ObservableObject {
    /// The derived state the view renders; starts honestly disconnected.
    @Published public private(set) var state: SessionDetailState
    @Published public private(set) var connection: ConnectionState = .idle
    @Published public private(set) var lastError: String?
    /// The copy route the view performs (the pack text) and clears.
    @Published public private(set) var copyRoute: SessionDetailCopyRoute?
    /// The M140 dry-run plan awaiting confirmation (INV-12: the plan
    /// precedes the write — one explicit confirm applies).
    @Published public private(set) var pendingApplyPlan: [String] = []
    /// The worktree/apply/archive confirmations the view surfaces.
    @Published public private(set) var lastOutcomeNote: String?

    /// The session id the view details; setting it reloads the one-shot
    /// reads (the deep link and the cockpit selection both land here).
    @Published public var sessionId: String = "" {
        didSet {
            guard sessionId != oldValue, !sessionId.isEmpty else { return }
            reloadDetail()
        }
    }

    /// The epoch-ms provider (injected so tests are deterministic).
    private let nowMs: @Sendable () -> UInt64
    private let client: any BraidSessionClient
    private var payload: DashboardPayload?
    private var timeline: SessionTimelineResult?
    private var artifacts: [ArtifactSummary] = []
    private var cockpitReasons: [String] = []
    private var detailTask: Task<Void, Never>?
    private var feedTask: Task<Void, Never>?
    private var started = false

    public init(
        client: any BraidSessionClient,
        sessionId: String = "",
        nowMs: @escaping @Sendable () -> UInt64 = {
            UInt64(Date().timeIntervalSince1970 * 1000)
        }
    ) {
        self.client = client
        self.sessionId = sessionId
        self.nowMs = nowMs
        state = SessionDetailDerivation.derive(
            sessionId: sessionId,
            session: nil,
            workspace: nil,
            artifacts: [],
            timeline: nil,
            bindingReasons: [],
            nowMs: nowMs()
        )
    }

    deinit {
        feedTask?.cancel()
        detailTask?.cancel()
    }

    /// Opens the session, subscribes and keeps deriving until cancelled.
    /// Idempotent (the cached-open precedent, M93 A1). An exhausted
    /// connect leaves the view honestly disconnected (INV-15).
    public func start(clientVersion: String, socketPath: String) async {
        guard !started else { return }
        started = true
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
            await loadDetail()
        } catch {
            connection = .failed(SessionDetailViewModel.describe(error))
            lastError = SessionDetailViewModel.describe(error)
            rederive()
        }
    }

    /// Tears the session down (idempotent).
    public func stop() async {
        feedTask?.cancel()
        feedTask = nil
        detailTask?.cancel()
        detailTask = nil
        await client.unsubscribeDashboard()
        await client.close()
        connection = .idle
        payload = nil
        started = false
        rederive()
    }

    /// The cockpit hands over the selected row's M69 evidence (the binding
    /// explanation rides the row, not a re-derivation).
    public func setCockpitEvidence(matchReasons: [String]) {
        cockpitReasons = matchReasons
        rederive()
    }

    /// The view acknowledges the routed copy.
    public func clearCopyRoute() {
        copyRoute = nil
    }

    /// The view acknowledges the last outcome note.
    public func clearOutcomeNote() {
        lastOutcomeNote = nil
    }

    // MARK: Actions (T2)

    /// Runs one named action on the detailed session (the view's buttons
    /// and menu). Unknown ids are honest errors, never silent no-ops.
    public func run(action: SessionDetailActionId) async {
        guard guardLive() else { return }
        let session = currentSummary()
        guard let session else {
            lastError = "the session is not tracked by the daemon"
            return
        }
        do {
            switch action {
            case .focus:
                try await focusSession(session)
            case .editor:
                try await openBoundRepo(target: .editor)
            case .terminal:
                try await openBoundRepo(target: .terminal)
            case .worktree:
                try await createWorktree(session: session)
            case .applyArtifact:
                try await applyNewestArtifact(session: session)
            case .mute:
                try await muteBoundRepo()
            case .archive:
                try await archiveSession(session)
            case .copyPack:
                try await copyContextPack(session: session)
            }
            lastError = nil
        } catch {
            lastError = SessionDetailViewModel.describe(error)
        }
    }

    /// Confirms the pending M140 plan: the real apply with the same
    /// params, dry-run off (INV-12's explicit confirm).
    public func confirmApply() async {
        let params = stashedApplyParams
        guard let params else {
            lastError = "no apply plan is pending"
            return
        }
        guard guardLive() else { return }
        do {
            let real = ArtifactApplyParams(
                confirm_pipeline_critical: params.confirm_pipeline_critical,
                confirm_sensitive: params.confirm_sensitive,
                dry_run: false,
                id: params.id,
                mode: params.mode,
                repo_path: params.repo_path
            )
            let result = try await client.applyArtifact(real)
            pendingApplyPlan = []
            stashedApplyParams = nil
            if result.applied {
                lastOutcomeNote = "applied onto \(result.branch ?? "?")"
            } else {
                lastOutcomeNote = "the apply produced no branch"
            }
        } catch {
            pendingApplyPlan = []
            stashedApplyParams = nil
            lastError = SessionDetailViewModel.describe(error)
        }
    }

    /// Cancels the pending plan (the INV-12 dismiss).
    public func cancelApply() {
        pendingApplyPlan = []
        stashedApplyParams = nil
    }

    // MARK: Pipeline

    /// One folded update: keep the payload, re-derive synchronously (T3).
    private func apply(update: DashboardUpdate) {
        payload = update.payload
        rederive()
    }

    /// The one-shot detail reads per selection: the timeline page and the
    /// artifact page (A1: load-on-open, no polling; failures stay honest).
    private func reloadDetail() {
        detailTask?.cancel()
        detailTask = Task { [weak self] in
            await self?.loadDetail()
        }
    }

    /// The one-shot detail reads (awaited by `start`, spawned on a
    /// selection change).
    private func loadDetail() async {
        let id = sessionId
        guard !id.isEmpty else {
            timeline = nil
            artifacts = []
            rederive()
            return
        }
        let timelineResult = try? await client.sessionTimeline(id: id, limit: nil)
        let artifactPage = try? await client.listArtifacts(
            limit: UInt32(SessionDetailDerivation.artifactPageLimit)
        )
        if Task.isCancelled { return }
        if let timelineResult {
            timeline = timelineResult
        } else if timeline == nil {
            timeline = SessionTimelineResult(
                open_turn: nil, ring_cap: 0, turns: []
            )
        }
        if let artifactPage {
            // The honest join: the session's bound repository path
            // (the M131 `location.repo` facts). Unbound sessions
            // attribute nothing — the inbox owns those, never a guess.
            let repoPath = currentSummary()?.repo.flatMap { repo in
                payload?.projects.first { $0.repo_name == repo }?.repo_path
            }
            artifacts = SessionDetailDerivation.artifactsFor(
                sessionId: id, repoPath: repoPath, page: artifactPage
            )
        }
        rederive()
    }

    /// The single derivation call every state change funnels through.
    private func rederive() {
        let id = sessionId
        let session = currentSummary()
        let workspace = session?.repo.flatMap { repo in
            payload?.projects.first { $0.repo_name == repo }
        }
        state = SessionDetailDerivation.derive(
            sessionId: id,
            session: session,
            workspace: workspace,
            artifacts: artifacts,
            timeline: timeline,
            bindingReasons: cockpitReasons,
            nowMs: nowMs()
        )
    }

    /// The honest action guard (INV-15): nothing dispatches while the
    /// session is down; the view says so.
    private func guardLive() -> Bool {
        guard case .live = connection else {
            lastError = "not connected"
            return false
        }
        return true
    }

    private func currentSummary() -> SessionSummary? {
        guard !sessionId.isEmpty else { return nil }
        return payload?.sessions?.first { $0.id == sessionId }
    }

    /// The bound repository path for the repo-riding actions.
    private func boundRepo() throws -> ProjectWorkspace {
        guard let session = currentSummary(), let repo = session.repo,
            let workspace = payload?.projects.first(where: { $0.repo_name == repo })
        else {
            throw BraidClientError.transport("the session has no bound repository")
        }
        return workspace
    }

    /// ⏎: focus through the seam the session's facts name — the browser
    /// tab when addressable, else the terminal (the cockpit parity).
    private func focusSession(_ session: SessionSummary) async throws {
        // The summary carries no tab facts; the cockpit's evidence does.
        // The detail view's focus rides the conversation's tab when the
        // dashboard exposes it, else the honest error (no guessing).
        let row = payload?.projects.first { $0.repo_name == session.repo }?.tabs.first { tab in
            tab.conversation_id == session.conversation_id
        }
        guard let tab = row else {
            throw BraidClientError.transport(
                "the session carries no focusable address in the live feed"
            )
        }
        try await client.focusTab(
            browser: tab.browser, profileId: nil,
            windowId: tab.window_id, tabId: tab.tab_id
        )
    }

    private func openBoundRepo(target: RepoOpenTarget) async throws {
        let workspace = try boundRepo()
        try await client.openRepo(path: workspace.repo_path, target: target)
    }

    /// The M68 seam: the isolated worktree for the session's branch (the
    /// branch derives from the workspace; the session-scoped fallback is
    /// the session id's slug — never a fabricated repo).
    private func createWorktree(session: SessionSummary) async throws {
        let workspace = try boundRepo()
        let branch = workspace.worktree_branch
            ?? workspace.git_branch
            ?? String(session.id.suffix(24))
        let entry = try await client.createWorktree(
            repoPath: workspace.repo_path,
            branch: branch,
            parentDir: nil
        )
        lastOutcomeNote = "worktree \(entry.name) ready on \(entry.branch)"
    }

    /// The M140 pipeline, dry-run first (INV-12): the newest artifact of
    /// the session's repository plans; the confirm applies.
    private func applyNewestArtifact(session: SessionSummary) async throws {
        guard let artifact = artifacts.first else {
            throw BraidClientError.transport("the session has no artifact to apply")
        }
        let workspace = try boundRepo()
        let params = ArtifactApplyParams(
            confirm_pipeline_critical: false,
            confirm_sensitive: false,
            dry_run: true,
            id: artifact.id,
            mode: "overlay",
            repo_path: workspace.repo_path
        )
        let result = try await client.applyArtifact(params)
        if result.applied {
            lastOutcomeNote = "applied onto \(result.branch ?? "?")"
            return
        }
        stashedApplyParams = params
        pendingApplyPlan = result.plan?.map { $0.path } ?? []
        lastOutcomeNote = nil
    }

    /// The 8 h mute window with the honest read-back (INV-15).
    private func muteBoundRepo() async throws {
        let workspace = try boundRepo()
        _ = try await client.muteRepo(
            name: workspace.repo_name, durationMs: 8 * 60 * 60 * 1000
        )
        payload = try await client.getDashboard()
        rederive()
        lastOutcomeNote = "muted \(workspace.repo_name) for 8 hours"
    }

    /// The M72 T4 terminal move; the honest verdict rides back.
    private func archiveSession(_ session: SessionSummary) async throws {
        let archived = try await client.archiveSession(id: session.id)
        if !archived {
            throw BraidClientError.transport("the session was not archived (unknown id)")
        }
        payload = try await client.getDashboard()
        rederive()
        lastOutcomeNote = "archived \(session.id)"
    }

    /// The M145 pack through `pack.build`; the copy routes to the view
    /// (the pasteboard is the AppKit edge).
    private func copyContextPack(session: SessionSummary) async throws {
        let workspace = try boundRepo()
        let pack = try await client.buildPack(repoPath: workspace.repo_path, maxTokens: nil)
        copyRoute = SessionDetailCopyRoute(text: pack.content, sha256: pack.sha256)
        lastOutcomeNote = "context pack ready (\(pack.file_count) files)"
    }

    /// The params behind the pending plan (the confirm reuses them).
    private var stashedApplyParams: ArtifactApplyParams?

    /// The version the app hands `start` (mirrors `ContextBraidApp`).
    public static let defaultClientVersion = BraidAppIdentity.version

    /// One-line error description for the honest failure surfaces.
    private static func describe(_ error: Error) -> String {
        if let clientError = error as? BraidClientError {
            if case let .transport(reason) = clientError { return reason }
            return clientError.description
        }
        return "\(error)"
    }
}

/// The derivation inputs the view model fetches (page constants).
public extension SessionDetailDerivation {
    /// The artifact page the detail reads (the INV-13 page bound).
    static let artifactPageLimit = 50

    /// The session's artifacts: those whose M131 `location.repo` equals
    /// the session's bound repository path. `repoPath == nil` (an unbound
    /// session) attributes nothing — the inbox owns unassigned artifacts,
    /// never a guess (INV-15).
    static func artifactsFor(
        sessionId: String, repoPath: String?, page: [ArtifactSummary]
    ) -> [ArtifactSummary] {
        guard let repoPath else { return [] }
        return page.filter { $0.repoPath == repoPath }
    }
}

/// The preview model over a scripted fake (M90 T4's preview rule): the
/// detail renders the exact rows the view model will see.
public extension SessionDetailViewModel {
    /// A preview model with one live session, its timeline and an artifact.
    static func preview() -> SessionDetailViewModel {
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
        let session = SessionSummary(
            agent_id: "claude-code",
            archived: false,
            artifact_count: 1,
            conversation_id: "conv-77",
            id: "cli:claude-code|conv-77",
            kind: .cli,
            last_activity_ms: 3_000,
            profile: "default",
            repo: "context-braid",
            started_at_ms: 1_000,
            status: .live,
            title: "Refactor the discovery engine",
            turn_count: 2
        )
        fake.seed(
            dashboard: DashboardPayload(
                projects: [
                    ProjectWorkspace(
                        repo_name: "context-braid",
                        repo_path: "/Users/braid/context-braid",
                        tabs: [],
                        has_alert: false,
                        git_branch: "m95/session-detail",
                        dirty_files: 4,
                        last_commit_sha: "abc1234d",
                        last_commit_msg: "feat(ui): the session detail core"
                    )
                ],
                sessions: [session]
            )
        )
        fake.seed(
            timeline: SessionTimelineResult(
                open_turn: TimelineTurnDto(
                    at_ms: 5_000, duration_ms: nil, status: "working", turn_id: "t-3"
                ),
                ring_cap: 32,
                turns: [
                    TimelineTurnDto(at_ms: 3_000, duration_ms: 74_000, status: "completed", turn_id: "t-2"),
                    TimelineTurnDto(at_ms: 2_000, duration_ms: 45_000, status: "completed", turn_id: "t-1"),
                ]
            )
        )
        fake.seed(
            applyResult: ArtifactApplyResult(
                applied: false, base_sha: nil, branch: nil, diff_stat: nil,
                head_sha: nil, plan: [ArtifactApplyPlanEntry(path: "src/core.ts")],
                worktree_path: nil
            )
        )
        fake.seed(
            pack: PackBuildResult(
                content: "# context-braid pack\n- src/core.ts",
                excluded_count: 0, file_count: 1, sha256: "deadbeef"
            )
        )
        let model = SessionDetailViewModel(client: fake, sessionId: session.id)
        return model
    }
}
