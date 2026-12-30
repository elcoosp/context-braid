// `SessionDetailViewModelTests.swift` — the M95 live pipeline over the
// M90 T4 fake (`docs/milestones/M95.md`). The view model runs on the
// main actor against the scripted client: A1's no-polling rule (the
// detail reads ride selection changes, never a loop), the honest
// connection guard (INV-15) and every T2 action riding the recorded
// client calls. The pure-core rules are pinned separately in
// `SessionDetailStateTests.swift`.

import BraidClient
import XCTest

@testable import BraidUI

@MainActor
final class SessionDetailViewModelTests: XCTestCase {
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

    private func session(id: String = "cli:claude-code|conv-77") -> SessionSummary {
        SessionSummary(
            agent_id: "claude-code",
            archived: false,
            artifact_count: 1,
            conversation_id: "conv-77",
            id: id,
            kind: .cli,
            last_activity_ms: 3_000,
            profile: "default",
            repo: "context-braid",
            started_at_ms: 1_000,
            status: .live,
            title: "Refactor the discovery engine",
            turn_count: 2
        )
    }

    private func project() -> ProjectWorkspace {
        ProjectWorkspace(
            repo_name: "context-braid",
            repo_path: "/repos/context-braid",
            tabs: [
                TabContextPayload(
                    browser: "chrome",
                    window_id: 1,
                    tab_id: 7,
                    url: "https://claude.ai/chat/conv-77",
                    title: "Working",
                    context_snippet: "",
                    status: .working,
                    updated_at_ms: 1_000,
                    conversation_id: "conv-77"
                )
            ],
            has_alert: false,
            git_branch: "m95/session-detail",
            dirty_files: 4
        )
    }

    private func timeline() -> SessionTimelineResult {
        SessionTimelineResult(
            open_turn: nil,
            ring_cap: 32,
            turns: [
                TimelineTurnDto(
                    at_ms: 3_000, duration_ms: 74_000, status: "completed", turn_id: "t-2"
                )
            ]
        )
    }

    private func artifact() -> ArtifactSummary {
        ArtifactSummary(
            id: "art-1", name: "build.zip", kind: "archive",
            repoPath: "/repos/context-braid", state: "received",
            verdict: "ok", createdAtMs: 1_000
        )
    }

    private func startedModel(
        _ fake: BraidClientFake,
        dashboard: DashboardPayload? = nil,
        sessionId: String = "cli:claude-code|conv-77",
        nowMs: @escaping @Sendable () -> UInt64 = { 5_000 }
    ) async -> SessionDetailViewModel {
        fake.seed(capabilities: capabilities())
        fake.seed(dashboard: dashboard ?? DashboardPayload(
            projects: [project()], sessions: [session()]
        ))
        fake.seed(timeline: timeline())
        fake.seed(artifacts: [artifact()])
        let model = SessionDetailViewModel(client: fake, sessionId: sessionId, nowMs: nowMs)
        await model.start(
            clientVersion: SessionDetailViewModel.defaultClientVersion,
            socketPath: "/tmp/unused.sock"
        )
        return model
    }

    // MARK: A1 — the detail renders from the APIs without polling

    /// The start performs exactly one handshake, one subscription and the
    /// two one-shot detail reads for the selected session; a background
    /// feed update triggers no further detail reads (no polling loop).
    func testDetailReadsRideSelectionNotPolling() async throws {
        let fake = BraidClientFake()
        let model = await startedModel(fake)
        XCTAssertEqual(model.connection, .live)
        let baseline = fake.requests.filter { $0 == "session.timeline" }.count
        XCTAssertEqual(baseline, 1, "one timeline read per selection")
        XCTAssertEqual(fake.requests.filter { $0 == "artifact.list" }.count, 1)

        // The background feed re-derives the state without extra reads.
        fake.seed(dashboard: DashboardPayload(
            projects: [project()], sessions: [session()]
        ))
        try await Task.sleep(nanoseconds: 50_000_000)
        XCTAssertEqual(
            fake.requests.filter { $0 == "session.timeline" }.count, baseline,
            "A1: feed updates never re-read the detail"
        )
        XCTAssertEqual(model.state.emptyState, .populated)
        XCTAssertEqual(model.state.timeline.count, 1)

        await model.stop()
        XCTAssertEqual(model.connection, .idle)
    }

    /// A selection change reloads the detail (the one honest re-read).
    func testSelectionChangeReloadsTheDetail() async throws {
        let fake = BraidClientFake()
        let model = await startedModel(fake)
        let before = fake.requests.filter { $0 == "session.timeline" }.count
        model.sessionId = "cli:claude-code|conv-88"
        try await Task.sleep(nanoseconds: 50_000_000)
        XCTAssertEqual(
            fake.requests.filter { $0 == "session.timeline" }.count, before + 1,
            "each selection change performs exactly one detail read"
        )
    }

    // MARK: The honest states (INV-15)

    func testUnknownSessionRendersHonestAbsence() async throws {
        let fake = BraidClientFake()
        let model = await startedModel(fake, sessionId: "web:brave|default|ghost")
        XCTAssertEqual(model.state.emptyState, .unknownSession)
        XCTAssertTrue(model.state.actions.isEmpty)
        await model.stop()
    }

    /// The connection guard: actions refuse while disconnected (INV-15).
    func testActionsRefuseWhileDisconnected() async throws {
        let fake = BraidClientFake()
        let model = SessionDetailViewModel(client: fake, sessionId: "s")
        await model.run(action: .focus)
        XCTAssertEqual(model.lastError, "not connected")
        XCTAssertTrue(fake.requests.isEmpty, "nothing dispatched without a session")
    }

    // MARK: T2 — the actions ride the real verbs

    /// Focus rides `tab.focus` with the conversation's tab facts (the
    /// dashboard's own address, never a guess).
    func testFocusRidesTheConversationTab() async throws {
        let fake = BraidClientFake()
        let model = await startedModel(fake)
        await model.run(action: .focus)
        let focus = try XCTUnwrap(fake.focusCalls.first)
        XCTAssertEqual(focus.browser, "chrome")
        XCTAssertEqual(focus.windowId, 1)
        XCTAssertEqual(focus.tabId, 7)
    }

    /// Editor/terminal ride `repo.open` on the bound repository path.
    func testEditorAndTerminalOpenTheBoundRepo() async throws {
        let fake = BraidClientFake()
        let model = await startedModel(fake)
        await model.run(action: .editor)
        await model.run(action: .terminal)
        XCTAssertEqual(fake.openCalls.count, 2)
        XCTAssertEqual(fake.openCalls.first?.path, "/repos/context-braid")
        XCTAssertEqual(fake.openCalls.first?.target, .editor)
        XCTAssertEqual(fake.openCalls.last?.target, .terminal)
    }

    /// The worktree action rides `worktree.create` on the bound repo.
    func testWorktreeActionCreatesTheIsolatedWorktree() async throws {
        let fake = BraidClientFake()
        fake.seed(
            worktree: WorktreeEntry(
                branch: "m95/session-detail", detached: false, head_sha: "abc1234",
                is_main: false, name: "context-braid-m95", path: "/repos/context-braid-m95",
                prunable: false
            )
        )
        let model = await startedModel(fake)
        await model.run(action: .worktree)
        let call = try XCTUnwrap(fake.worktreeCalls.first)
        XCTAssertEqual(call.repoPath, "/repos/context-braid")
        XCTAssertEqual(call.branch, "m95/session-detail")
        XCTAssertEqual(model.lastOutcomeNote, "worktree context-braid-m95 ready on m95/session-detail")
    }

    /// Mute rides `repo.mute` (the 8 h window) with the honest read-back.
    func testMuteRidesTheRepoMuteSeam() async throws {
        let fake = BraidClientFake()
        let model = await startedModel(fake)
        await model.run(action: .mute)
        let now = UInt64(Date().timeIntervalSince1970 * 1000)
        XCTAssertGreaterThanOrEqual(fake.mutes["context-braid"] ?? 0, now + 8 * 60 * 60 * 1000 - 5_000)
        XCTAssertLessThanOrEqual(fake.mutes["context-braid"] ?? 0, now + 8 * 60 * 60 * 1000 + 5_000)
        XCTAssertEqual(model.lastOutcomeNote, "muted context-braid for 8 hours")
    }

    /// Archive rides `session.archive`; the honest refusal surfaces.
    func testArchiveRidesTheSessionArchiveSeam() async throws {
        let fake = BraidClientFake()
        let model = await startedModel(fake)
        await model.run(action: .archive)
        XCTAssertEqual(fake.archiveCalls, ["cli:claude-code|conv-77"])
        XCTAssertEqual(model.lastOutcomeNote, "archived cli:claude-code|conv-77")

        // The scripted refusal is honest (INV-15), never a silent ok.
        fake.seed(archiveApplied: false)
        await model.run(action: .archive)
        XCTAssertEqual(model.lastError, "the session was not archived (unknown id)")
    }

    /// Apply artifact: the dry run plans first (INV-12); the explicit
    /// confirm applies with the same params, dry-run off.
    func testApplyArtifactPlansThenAppliesOnConfirm() async throws {
        let fake = BraidClientFake()
        fake.seed(
            applyResult: ArtifactApplyResult(
                applied: false, base_sha: nil, branch: nil, diff_stat: nil,
                head_sha: nil, plan: [ArtifactApplyPlanEntry(path: "src/core.ts")],
                worktree_path: nil
            )
        )
        let model = await startedModel(fake)
        await model.run(action: .applyArtifact)
        let plan = try XCTUnwrap(fake.applyCalls.first)
        XCTAssertEqual(plan.dry_run, true, "INV-12: the first pass is the dry run")
        XCTAssertEqual(plan.id, "art-1")
        XCTAssertEqual(model.pendingApplyPlan, ["src/core.ts"])

        await model.confirmApply()
        let confirm = try XCTUnwrap(fake.applyCalls.last)
        XCTAssertEqual(confirm.dry_run, false, "the confirm applies for real")
        XCTAssertEqual(confirm.id, "art-1")
        XCTAssertTrue(model.pendingApplyPlan.isEmpty)
    }

    /// The apply failure surfaces honestly and clears the pending plan.
    func testApplyFailureSurfaces() async throws {
        let fake = BraidClientFake()
        fake.seed(
            applyResult: ArtifactApplyResult(
                applied: false, base_sha: nil, branch: nil, diff_stat: nil,
                head_sha: nil, plan: [ArtifactApplyPlanEntry(path: "src/core.ts")],
                worktree_path: nil
            )
        )
        let model = await startedModel(fake)
        await model.run(action: .applyArtifact)
        fake.seed(applyError: BraidClientError.transport("E4002 state conflict"))
        await model.confirmApply()
        XCTAssertEqual(model.lastError, "E4002 state conflict")
        XCTAssertTrue(model.pendingApplyPlan.isEmpty, "the failed plan dismisses")
    }

    /// Copy pack rides `pack.build` and routes the text to the view (the
    /// pasteboard is the AppKit edge the core owns none of).
    func testCopyPackRoutesTheRenderedText() async throws {
        let fake = BraidClientFake()
        fake.seed(
            pack: PackBuildResult(
                content: "# pack", excluded_count: 0, file_count: 3, sha256: "deadbeef"
            )
        )
        let model = await startedModel(fake)
        await model.run(action: .copyPack)
        let call = try XCTUnwrap(fake.packCalls.first)
        XCTAssertEqual(call.repoPath, "/repos/context-braid")
        let route = try XCTUnwrap(model.copyRoute)
        XCTAssertEqual(route.text, "# pack")
        XCTAssertEqual(route.sha256, "deadbeef")
        model.clearCopyRoute()
        XCTAssertNil(model.copyRoute)
    }

    /// The binding explanation rides the cockpit evidence the caller
    /// hands over (never a re-derived guess).
    func testCockpitEvidenceRidesTheDerivation() async throws {
        let fake = BraidClientFake()
        let model = await startedModel(fake)
        model.setCockpitEvidence(matchReasons: ["tab URL matched repo"])
        XCTAssertEqual(model.state.bindingReasons, ["tab URL matched repo"])
    }

    /// A repo-less session refuses the repo-riding actions honestly.
    func testRepolessSessionRefusesRepoActions() async throws {
        let fake = BraidClientFake()
        let model = await startedModel(
            fake,
            dashboard: DashboardPayload(
                projects: [],
                sessions: [
                    SessionSummary(
                        agent_id: "claude-code", archived: false, artifact_count: 0,
                        conversation_id: "conv-1", id: "cli:x|conv-1", kind: .cli,
                        last_activity_ms: 1_000, profile: "default", repo: nil,
                        started_at_ms: 1_000, status: .live, title: nil, turn_count: 0
                    )
                ]
            ),
            sessionId: "cli:x|conv-1"
        )
        await model.run(action: .editor)
        XCTAssertEqual(model.lastError, "the session has no bound repository")
        XCTAssertTrue(fake.openCalls.isEmpty)
    }
}
