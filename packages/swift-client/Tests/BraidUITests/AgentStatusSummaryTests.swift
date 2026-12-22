// `AgentStatusSummaryTests.swift` — the M99 T2 "Get Agent Status"
// derivation (`docs/milestones/M99.md`). The intent reads the folded
// dashboard and answers an honest summary: tracked repositories,
// sessions, how many are live and how many genuinely need attention
// (an alert that is not already muted). Muted alerts never count as
// attention — the menu bar's mute window is the honest state (INV-15).

import BraidClient
import XCTest

@testable import BraidUI

final class AgentStatusSummaryTests: XCTestCase {
    /// One workspace with the fields the summary reads.
    private func workspace(
        name: String,
        hasAlert: Bool = false,
        mutedUntilMs: UInt64? = nil
    ) -> ProjectWorkspace {
        ProjectWorkspace(
            repo_name: name,
            repo_path: "/Users/dev/Repos/\(name)",
            tabs: [],
            has_alert: hasAlert,
            muted_until_ms: mutedUntilMs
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

    func testEmptyDashboardIsAnHonestZeroSummary() {
        let summary = AgentStatusSummary.derive(
            payload: DashboardPayload(projects: [], sessions: nil),
            nowMs: 1_000
        )
        XCTAssertEqual(summary.repoCount, 0)
        XCTAssertEqual(summary.sessionCount, 0)
        XCTAssertEqual(summary.liveCount, 0)
        XCTAssertEqual(summary.attentionCount, 0)
    }

    func testCountsReposAndSessions() {
        let summary = AgentStatusSummary.derive(
            payload: DashboardPayload(
                projects: [
                    workspace(name: "alpha"),
                    workspace(name: "beta"),
                ],
                sessions: [
                    session(id: "web:one", status: .live),
                    session(id: "web:two", status: .stale),
                    session(id: "cli:three", status: .live),
                ]
            ),
            nowMs: 1_000
        )
        XCTAssertEqual(summary.repoCount, 2)
        XCTAssertEqual(summary.sessionCount, 3)
        XCTAssertEqual(summary.liveCount, 2)
        XCTAssertEqual(summary.attentionCount, 0)
    }

    func testAlertingWorkspacesCountAsAttention() {
        let summary = AgentStatusSummary.derive(
            payload: DashboardPayload(
                projects: [
                    workspace(name: "alpha", hasAlert: true),
                    workspace(name: "beta"),
                ],
                sessions: nil
            ),
            nowMs: 1_000
        )
        XCTAssertEqual(summary.attentionCount, 1)
    }

    func testMutedAlertsDoNotCountAsAttention() {
        // Mute window still open (until 5_000 > now 1_000): the alert is
        // silenced — counting it would be dishonest noise (INV-15).
        let summary = AgentStatusSummary.derive(
            payload: DashboardPayload(
                projects: [
                    workspace(name: "alpha", hasAlert: true, mutedUntilMs: 5_000),
                ],
                sessions: nil
            ),
            nowMs: 1_000
        )
        XCTAssertEqual(summary.attentionCount, 0)
        // The window expired (5_000 <= now 6_000): the alert is honest
        // attention again.
        let expired = AgentStatusSummary.derive(
            payload: DashboardPayload(
                projects: [
                    workspace(name: "alpha", hasAlert: true, mutedUntilMs: 5_000),
                ],
                sessions: nil
            ),
            nowMs: 6_000
        )
        XCTAssertEqual(expired.attentionCount, 1)
    }

    func testArchivedSessionsAreNotLive() {
        let summary = AgentStatusSummary.derive(
            payload: DashboardPayload(
                projects: [],
                sessions: [
                    session(id: "web:one", status: .archived),
                    session(id: "web:two", status: .unknown),
                    session(id: "web:three", status: .blind),
                ]
            ),
            nowMs: 1_000
        )
        XCTAssertEqual(summary.sessionCount, 3)
        XCTAssertEqual(summary.liveCount, 0)
    }
}
