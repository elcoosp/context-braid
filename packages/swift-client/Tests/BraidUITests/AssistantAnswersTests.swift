// `AssistantAnswersTests.swift` — the M200 T2 App Intents tuning core
// (`docs/milestones/M200.md` T2: "App Intents entities/queries tuned for
// Siri/Shortcuts/Spotlight intelligence; privacy filters", A1: "Natural-
// language questions in supported hosts return correct status from
// fixtures").
//
// The suites pin both halves of `AssistantAnswers.swift`: the
// per-repository derivation answers from fixture dashboards with the M99
// attention semantics (alert-only-when-not-muted, INV-15), and the
// privacy filter keeps every assistant-facing string metadata-only — the
// daemon-owned `privacy.spotlight_indexing` gate decides whether a
// session title may ride the entity surfaces, and an absent gate value
// (an older daemon) reads as off.

import BraidClient
import XCTest

@testable import BraidUI

final class AssistantAnswersTests: XCTestCase {
    /// One workspace with the fields the derivation reads.
    private func workspace(
        name: String,
        branch: String? = "main",
        dirtyFiles: Int? = 0,
        hasAlert: Bool = false,
        mutedUntilMs: UInt64? = nil,
        tabs: [TabContextPayload] = []
    ) -> ProjectWorkspace {
        ProjectWorkspace(
            repo_name: name,
            repo_path: "/Users/dev/Repos/\(name)",
            git_branch: branch,
            dirty_files: dirtyFiles,
            tabs: tabs,
            has_alert: hasAlert,
            muted_until_ms: mutedUntilMs
        )
    }

    /// One working or attention-seeking tab (the required core; the
    /// additive fields default so tests build payloads tersely, M90 T4).
    private func tab(status: AgentStatus) -> TabContextPayload {
        TabContextPayload(
            browser: "chrome",
            window_id: 7,
            tab_id: 1,
            url: "https://chat.example.test/c/fixture",
            title: "Fixture conversation title (never surfaces)",
            context_snippet: "fixture snippet",
            status: status,
            updated_at_ms: 0
        )
    }

    private func session(
        id: String,
        repo: String? = nil,
        status: SessionStatus
    ) -> SessionSummary {
        SessionSummary(
            agent_id: "brave",
            archived: status == .archived,
            artifact_count: 0,
            conversation_id: id,
            id: id,
            kind: .web,
            last_activity_ms: 0,
            profile: nil,
            repo: repo,
            started_at_ms: 0,
            status: status,
            title: nil,
            turn_count: 0
        )
    }

    // MARK: - RepoStatusAnswer derivation (A1: correct status from fixtures)

    func testRepoAnswerReflectsTheFixtureCounts() {
        let payload = DashboardPayload(
            projects: [
                workspace(
                    name: "braid-core",
                    branch: "main",
                    dirtyFiles: 2,
                    hasAlert: true,
                    tabs: [tab(status: .working), tab(status: .needsAttention)]
                )
            ],
            sessions: [session(id: "s1", repo: "braid-core", status: .live)]
        )

        let answer = AssistantAnswers.repoAnswer(
            name: "braid-core",
            payload: payload,
            nowMs: 1_000
        )

        XCTAssertEqual(answer?.repoName, "braid-core")
        XCTAssertEqual(answer?.branch, "main")
        XCTAssertEqual(answer?.liveSessions, 1)
        XCTAssertEqual(answer?.workingAgents, 1)
        XCTAssertEqual(answer?.attentionAgents, 1)
        XCTAssertEqual(answer?.dirtyFiles, 2)
        XCTAssertEqual(answer?.muted, false)
        XCTAssertEqual(answer?.needsAttention, true)
    }

    func testMutedAlertIsNotAttentionButSaysMuted() {
        let payload = DashboardPayload(
            projects: [
                workspace(name: "muted", hasAlert: true, mutedUntilMs: 2_000)
            ],
            sessions: nil
        )

        let answer = AssistantAnswers.repoAnswer(name: "muted", payload: payload, nowMs: 1_000)

        XCTAssertEqual(answer?.muted, true)
        XCTAssertEqual(answer?.needsAttention, false)
    }

    func testExpiredMuteWindowRestoresTheAlert() {
        let payload = DashboardPayload(
            projects: [
                workspace(name: "was-muted", hasAlert: true, mutedUntilMs: 500)
            ],
            sessions: nil
        )

        let answer = AssistantAnswers.repoAnswer(name: "was-muted", payload: payload, nowMs: 1_000)

        XCTAssertEqual(answer?.muted, false)
        XCTAssertEqual(answer?.needsAttention, true)
    }

    func testUnknownRepositoryAnswersNilNeverAGuess() {
        let payload = DashboardPayload(
            projects: [workspace(name: "braid-core")],
            sessions: nil
        )

        XCTAssertNil(AssistantAnswers.repoAnswer(name: "no-such-repo", payload: payload, nowMs: 1_000))
    }

    func testDeriveAnswersEveryTrackedRepositoryInDashboardOrder() {
        let payload = DashboardPayload(
            projects: [workspace(name: "a"), workspace(name: "b", dirtyFiles: nil)],
            sessions: [session(id: "s1", repo: "a", status: .live)]
        )

        let answers = AssistantAnswers.derive(payload: payload, nowMs: 1_000)

        XCTAssertEqual(answers.map(\.repoName), ["a", "b"])
        XCTAssertEqual(answers[0].liveSessions, 1)
        // The additive fields coalesce to the honest zero for older daemons.
        XCTAssertEqual(answers[1].dirtyFiles, 0)
    }

    func testArchivedAndNonLiveSessionsNeverCountAsLive() {
        let payload = DashboardPayload(
            projects: [workspace(name: "braid-core")],
            sessions: [
                session(id: "s1", repo: "braid-core", status: .archived),
                session(id: "s2", repo: "braid-core", status: .stale),
                session(id: "s3", repo: "braid-core", status: .blind),
                session(id: "s4", repo: "braid-core", status: .live),
            ]
        )

        let answer = AssistantAnswers.repoAnswer(name: "braid-core", payload: payload, nowMs: 1_000)

        XCTAssertEqual(answer?.liveSessions, 1)
    }

    // MARK: - AssistantPrivacyFilter (the T2 privacy filters)

    func testGateOnServesTheReporterTitle() {
        let filter = AssistantPrivacyFilter(spotlightIndexing: true)

        XCTAssertEqual(
            filter.entityDisplayTitle(sessionId: "s1", title: "Refactor the matcher"),
            "Refactor the matcher"
        )
    }

    func testGateOffServesTheIdOnlyPlaceholder() {
        let filter = AssistantPrivacyFilter(spotlightIndexing: false)

        XCTAssertEqual(
            filter.entityDisplayTitle(sessionId: "s1", title: "Refactor the matcher"),
            "session s1"
        )
        XCTAssertEqual(filter.entityIdPlaceholder(sessionId: "s1"), "session s1")
    }

    func testAbsentGateValueReadsAsOffNeverAsPermission() {
        let filter = AssistantPrivacyFilter(spotlightIndexing: nil)

        XCTAssertEqual(
            filter.entityDisplayTitle(sessionId: "s1", title: "Refactor the matcher"),
            "session s1"
        )
        XCTAssertEqual(filter.allowsTitles, false)
    }

    func testEmptyTitleFallsBackToThePlaceholderEvenWhenAllowed() {
        let filter = AssistantPrivacyFilter(spotlightIndexing: true)

        XCTAssertEqual(
            filter.entityDisplayTitle(sessionId: "s1", title: ""),
            "session s1"
        )
        XCTAssertEqual(
            filter.entityDisplayTitle(sessionId: "s1", title: nil),
            "session s1"
        )
    }
}
