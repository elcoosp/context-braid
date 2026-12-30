// `SessionDetailStateTests.swift` — the M95 decision core over the wire
// facts (`docs/milestones/M95.md`). The acceptance criteria the plan
// pins, quoted:
//
// > **A1.** All data renders from the existing APIs without extra
// > polling.
// > **A2.** Large histories (500 turns) remain smooth.
//
// plus T1's timeline grammar (durations and statuses, metadata only),
// T3's deep link, and the INV-05/INV-15 rules. The live pipeline rules
// are pinned separately in `SessionDetailViewModelTests.swift`.

import BraidClient
import XCTest

@testable import BraidUI

final class SessionDetailStateTests: XCTestCase {
    /// One live CLI session (the M72 summary shape).
    private func session(
        id: String = "cli:claude-code|conv-77",
        title: String? = "Refactor the discovery engine",
        repo: String? = "context-braid",
        status: SessionStatus = .live
    ) -> SessionSummary {
        SessionSummary(
            agent_id: "claude-code",
            archived: status == .archived,
            artifact_count: 1,
            conversation_id: "conv-77",
            id: id,
            kind: .cli,
            last_activity_ms: 3_000,
            profile: "default",
            repo: repo,
            started_at_ms: 1_000,
            status: status,
            title: title,
            turn_count: 2
        )
    }

    /// One workspace with the git/PR/CI cards the detail renders.
    private func workspace(
        repo: String = "context-braid",
        matchReasons: [String]? = nil
    ) -> ProjectWorkspace {
        ProjectWorkspace(
            repo_name: repo,
            repo_path: "/repos/\(repo)",
            tabs: [],
            has_alert: false,
            git_branch: "m95/session-detail",
            dirty_files: 4,
            last_commit_sha: "abc1234d",
            last_commit_msg: "feat(ui): the session detail core",
            branch_ci: BranchCiPayload(branch: "m95/session-detail", state: "failure"),
            pull_request: PrPayload(
                number: 12, title: "The session detail view",
                url: "https://github.com/elcoosp/context-braid/pull/12",
                state: "open", review_decision: "approved", head_branch: "m95/session-detail"
            ),
            match_details: matchReasons.map { reasons in
                [
                    TabMatchDetail(
                        browser: "chrome", window_id: 1, tab_id: 7,
                        repo: repo, confidence: 0.9, reasons: reasons
                    )
                ]
            }
        )
    }

    private func turn(
        id: String, atMs: UInt64, durationMs: UInt64?, status: String
    ) -> TimelineTurnDto {
        TimelineTurnDto(at_ms: atMs, duration_ms: durationMs, status: status, turn_id: id)
    }

    // MARK: T1 — the timeline renders durations and statuses

    /// The timeline maps the wire facts verbatim: the open turn renders
    /// `working` with no duration, the ring renders `completed` with the
    /// measured one, newest first.
    func testTimelineRendersDurationsAndStatuses() throws {
        let timeline = SessionTimelineResult(
            open_turn: turn(id: "t-3", atMs: 5_000, durationMs: nil, status: "working"),
            ring_cap: 32,
            turns: [
                turn(id: "t-2", atMs: 3_000, durationMs: 74_000, status: "completed"),
                turn(id: "t-1", atMs: 2_000, durationMs: 45_000, status: "completed"),
            ]
        )
        let state = SessionDetailDerivation.derive(
            sessionId: "cli:claude-code|conv-77",
            session: session(),
            workspace: nil,
            artifacts: [],
            timeline: timeline,
            bindingReasons: [],
            nowMs: 5_050_000
        )
        let open = try XCTUnwrap(state.openTurn)
        XCTAssertEqual(open.status, "working")
        XCTAssertNil(open.durationText, "a working turn never invents a duration")
        XCTAssertTrue(open.isLive)
        XCTAssertEqual(state.timeline.map(\.id), ["t-2", "t-1"], "newest first")
        XCTAssertEqual(state.timeline[0].status, "completed")
        XCTAssertEqual(state.timeline[0].durationText, "1m 14s")
        XCTAssertEqual(state.timeline[1].durationText, "45s")
        XCTAssertNil(state.ringNote, "a non-full ring carries no prune note")
    }

    /// A full ring answers the honest INV-13 note (A1: the view explains
    /// the bounded history instead of pretending).
    func testFullRingCarriesThePruneNote() {
        let turns = (0..<32).map { index in
            turn(id: "t-\(index)", atMs: UInt64(index), durationMs: 1_000, status: "completed")
        }
        let timeline = SessionTimelineResult(open_turn: nil, ring_cap: 32, turns: turns)
        let state = SessionDetailDerivation.derive(
            sessionId: "s", session: session(), workspace: nil, artifacts: [],
            timeline: timeline, bindingReasons: [], nowMs: 10_000
        )
        XCTAssertEqual(state.ringNote, "the oldest turns are pruned at the 32-turn ring (INV-13)")
    }

    // MARK: A2 — large histories remain smooth

    /// The derivation at 500 timeline entries stays inside the M94-style
    /// 30 ms budget (the window bounds the work; the wire stays capped by
    /// INV-13 — this pins the view side of the budget).
    func testDerivationStaysWithinBudgetAt500Turns() {
        let turns = (0..<500).map { index in
            turn(
                id: "turn-\(index)", atMs: UInt64(1_000 + index),
                durationMs: UInt64(60_000 + index), status: "completed"
            )
        }
        let timeline = SessionTimelineResult(open_turn: nil, ring_cap: 32, turns: turns)
        let start = Date()
        let state = SessionDetailDerivation.derive(
            sessionId: "s", session: session(), workspace: nil, artifacts: [],
            timeline: timeline, bindingReasons: [], nowMs: 10_000
        )
        let elapsed = Date().timeIntervalSince(start)
        XCTAssertLessThan(
            elapsed, 0.030,
            "A2: the derivation at 500 turns must stay under 30 ms (took \(elapsed)s)"
        )
        XCTAssertEqual(state.timeline.count, SessionDetailState.timelineWindow, "the window bounds the rows")
        XCTAssertEqual(state.olderTurnCount, 500 - SessionDetailState.timelineWindow)
    }

    // MARK: T1 — the cards ride the workspace facts (A1)

    func testCardsRenderFromTheWorkspaceFacts() throws {
        let state = SessionDetailDerivation.derive(
            sessionId: "cli:claude-code|conv-77",
            session: session(),
            workspace: workspace(matchReasons: ["tab URL matched repo", "branch hint"]),
            artifacts: [],
            timeline: nil,
            bindingReasons: ["tab URL matched repo", "branch hint"],
            nowMs: 5_000
        )
        let git = try XCTUnwrap(state.gitCard)
        XCTAssertEqual(git.branch, "m95/session-detail")
        XCTAssertEqual(git.diffSummary, "4 files changed", "the diff summary rides the workspace")
        XCTAssertEqual(git.lastCommitLine, "abc1234d feat(ui): the session detail core")
        let pr = try XCTUnwrap(state.prCard)
        XCTAssertEqual(pr.badge, "#12")
        XCTAssertEqual(pr.reviewLine, "approved")
        let ci = try XCTUnwrap(state.ciCard)
        XCTAssertEqual(ci.line, "CI failure on m95/session-detail")
        XCTAssertTrue(ci.isFailure)
        XCTAssertEqual(
            state.bindingReasons, ["tab URL matched repo", "branch hint"],
            "the binding explanation is the payload's own reasons"
        )
    }

    /// Cards stay honest when the workspace carries none (INV-15).
    func testCardsStayAbsentWithoutFacts() {
        let state = SessionDetailDerivation.derive(
            sessionId: "s", session: session(repo: nil), workspace: nil, artifacts: [],
            timeline: nil, bindingReasons: [], nowMs: 5_000
        )
        XCTAssertNil(state.gitCard)
        XCTAssertNil(state.prCard)
        XCTAssertNil(state.ciCard)
        XCTAssertTrue(state.bindingReasons.isEmpty)
        XCTAssertFalse(
            state.actions.contains(.editor),
            "a repo-less session offers no repo-riding actions"
        )
    }

    // MARK: T2 — the action catalogue exposes only real seams

    func testActionCatalogueRidesTheAvailableSeams() {
        let state = SessionDetailDerivation.derive(
            sessionId: "s", session: session(), workspace: workspace(), artifacts: [
                ArtifactSummary(
                    id: "art-1", name: "build.zip", kind: "archive",
                    repoPath: "/repos/context-braid", state: "received",
                    verdict: "ok", createdAtMs: 1_000
                )
            ],
            timeline: nil, bindingReasons: [], nowMs: 5_000
        )
        XCTAssertEqual(
            state.actions,
            [.focus, .editor, .terminal, .worktree, .mute, .copyPack, .applyArtifact, .archive],
            "the bound repo + one artifact + a live session enable the full catalogue"
        )
    }

    /// An archived session never offers the archive action again (T4's
    /// terminal state, INV-14).
    func testArchivedSessionDropsTheArchiveAction() {
        let state = SessionDetailDerivation.derive(
            sessionId: "s", session: session(status: .archived), workspace: nil, artifacts: [],
            timeline: nil, bindingReasons: [], nowMs: 5_000
        )
        XCTAssertFalse(state.actions.contains(.archive))
        XCTAssertEqual(state.statusText, "archived")
    }

    // MARK: T3 — the deep link grammar

    func testDeepLinkParsesTheSessionRoute() {
        let id = "web:brave|default|conv-77"
        let link = SessionDeepLink.make(id: id)
        XCTAssertTrue(link.hasPrefix("braid://session/"))
        guard case let .session(parsed)? = SessionDeepLink.parse(link) else {
            return XCTFail("the canonical link parses back to the session route")
        }
        XCTAssertEqual(parsed, id, "the round trip preserves the id")
    }

    /// Non-session hosts never route (M99 owns the full scheme surface).
    func testDeepLinkRejectsForeignRoutes() {
        XCTAssertNil(SessionDeepLink.parse("https://session/abc"))
        XCTAssertNil(SessionDeepLink.parse("braid://artifacts/abc"))
        XCTAssertNil(SessionDeepLink.parse("braid://session/"))
    }

    // MARK: INV-05 + the honest states

    func testHeadlineTruncationKeepsTheFullText() {
        let long = String(repeating: "a", count: 60)
        let state = SessionDetailDerivation.derive(
            sessionId: "s", session: session(title: long), workspace: nil, artifacts: [],
            timeline: nil, bindingReasons: [], nowMs: 5_000
        )
        XCTAssertEqual(state.headline, long, "the full text rides the headline")
        XCTAssertEqual(
            state.title.count, 38, "INV-05: the row title truncates at 38"
        )
        XCTAssertTrue(state.title.hasSuffix("…"))
    }

    func testUnknownSessionIsHonestAbsence() {
        let state = SessionDetailDerivation.derive(
            sessionId: "web:brave|default|ghost", session: nil, workspace: nil,
            artifacts: [], timeline: nil, bindingReasons: [], nowMs: 5_000
        )
        XCTAssertEqual(state.emptyState, .unknownSession)
        XCTAssertTrue(state.actions.isEmpty, "absence offers no actions")
        XCTAssertTrue(state.timeline.isEmpty)
        XCTAssertEqual(
            state.notes.placeholder, SessionDetailDerivation.notesPlaceholder,
            "the notes section renders until M152's store lands"
        )
    }

    /// The artifact rows truncate (INV-05) and render the lifecycle facts.
    func testArtifactRowsRenderTruncatedWithLifecycle() throws {
        let state = SessionDetailDerivation.derive(
            sessionId: "s", session: session(), workspace: nil, artifacts: [
                ArtifactSummary(
                    id: "art-1", name: String(repeating: "b", count: 50) + ".zip",
                    kind: "archive", repoPath: nil, state: "inspected",
                    verdict: "warn", createdAtMs: 1_000
                )
            ],
            timeline: nil, bindingReasons: [], nowMs: 5_000
        )
        XCTAssertEqual(state.artifactRows.count, 1)
        let row = try XCTUnwrap(state.artifactRows.first)
        XCTAssertEqual(row.fullTitle.count, 54)
        XCTAssertEqual(row.title.count, 38)
        XCTAssertEqual(row.detail, "archive · inspected")
    }

    /// The duration formatter stays human (the M94 copy precedent).
    func testDurationFormatting() {
        XCTAssertEqual(SessionDetailDerivation.formatDuration(45_000), "45s")
        XCTAssertEqual(SessionDetailDerivation.formatDuration(74_000), "1m 14s")
        XCTAssertEqual(SessionDetailDerivation.formatDuration(3_800_000), "1h 03m")
    }
}
